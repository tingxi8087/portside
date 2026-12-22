use super::*;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};
static ID: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "portside-live-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p.canonicalize().unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        thread::sleep(Duration::from_millis(30))
    }
}
#[test]
fn live_changes_and_stop() {
    let f = Fixture::new();
    let p = f.0.join("嵌套");
    fs::create_dir(&p).unwrap();
    let a = p.join("a");
    fs::write(&a, vec![1; 64000]).unwrap();
    fs::hard_link(&a, p.join("b")).unwrap();
    std::os::unix::fs::symlink(&p, p.join("link")).unwrap();
    let tree = Arc::new(Mutex::new(Tree::new(f.0.clone())));
    let gate = Arc::new(Gate::default());
    let t = tree.clone();
    let g = gate.clone();
    let task = thread::spawn(move || work(&t, &g));
    until(|| tree.lock().unwrap().phase == "watching");
    let expected = fs::metadata(&a).unwrap().blocks() * 512
        + fs::symlink_metadata(p.join("link")).unwrap().blocks() * 512;
    {
        let t = tree.lock().unwrap();
        assert_eq!(t.bytes(), expected);
        assert_eq!(t.files, 3);
        assert!(t.lookup(&a).is_some())
    }
    fs::remove_file(a).unwrap();
    until(|| tree.lock().unwrap().files == 2);
    assert_eq!(tree.lock().unwrap().bytes(), expected);
    gate.control.lock().unwrap().hidden = true;
    fs::write(p.join("more"), vec![2; 32000]).unwrap();
    thread::sleep(Duration::from_millis(600));
    assert_eq!(tree.lock().unwrap().files, 2);
    gate.control.lock().unwrap().hidden = false;
    gate.wake.notify_all();
    until(|| tree.lock().unwrap().files == 3);
    fs::remove_dir_all(p).unwrap();
    until(|| tree.lock().unwrap().files == 0);
    gate.stop();
    task.join().unwrap().unwrap();
    fs::write(f.0.join("after-stop"), b"test").unwrap();
    assert_eq!(tree.lock().unwrap().bytes(), 0);
}
#[test]
fn stopping_during_scan_retains_browsable_results() {
    let f = Fixture::new();
    for i in 0..64 {
        fs::write(f.0.join(i.to_string()), vec![0; 8192]).unwrap()
    }
    // Process one subtree, then cancel before scanning the queued sibling.
    let pending_dir = f.0.join("pending");
    fs::create_dir(&pending_dir).unwrap();
    fs::write(pending_dir.join("unvisited"), b"pending").unwrap();
    let tree = Mutex::new(Tree::new(f.0.clone()));
    let device = fs::metadata(&f.0).unwrap().dev() as u64;
    let mut queue = VecDeque::new();
    read::entries(&f.0, |items, _| {
        let mut tree = tree.lock().unwrap();
        for item in items {
            let (id, new) = tree.put(0, item);
            if new {
                queue.push_back((id, false))
            }
        }
        true
    })
    .unwrap();
    let gate = Gate::default();
    gate.stop();
    visit(&tree, &gate, device, &mut queue, true).unwrap();
    let t = tree.lock().unwrap();
    assert_eq!(t.files, 64);
    assert!(t.lookup(&pending_dir.join("unvisited")).is_none());
    assert!(t.bytes() > 0);
    assert_eq!(t.view(0, 1).id, 0);
}

#[cfg(target_os = "macos")]
#[test]
fn root_scan_includes_visible_user_directory_once() {
    // Only enumerate the two mount boundaries, never the user's data.
    let root = PathBuf::from("/");
    let dev = fs::metadata(&root).unwrap().dev() as u64;
    let tree = Mutex::new(Tree::new(root));
    let mut system = None;
    read::entries(Path::new("/"), |items, _| {
        let mut t = tree.lock().unwrap();
        for item in items.into_iter().filter(|item| item.dev == dev) {
            let is_system = item.name == "System";
            let (id, _) = t.put(0, item);
            if is_system {
                system = Some(id);
            }
        }
        true
    })
    .unwrap();
    assert!(tree.lock().unwrap().lookup(Path::new("/Users")).is_some());
    let mut saw_mounts = false;
    let t = tree.lock().unwrap();
    let parent = t.path(system.unwrap()).unwrap();
    read::entries(&parent, |items, _| {
        for item in items {
            if item.name == "Volumes" {
                saw_mounts = true;
                assert!(backing_mounts(&t.root, &parent, &item.name));
            }
        }
        true
    })
    .unwrap();
    assert!(saw_mounts);
}

#[test]
fn parallel_directory_batches_count_cross_directory_links_once() {
    let fixture = Fixture::new();
    let original = fixture.0.join("original");
    fs::write(&original, vec![1; 8192]).unwrap();
    let mut expected = fs::metadata(&original).unwrap().blocks() * 512;
    for index in 0..12 {
        let dir = fixture.0.join(index.to_string()).join("nested");
        fs::create_dir_all(&dir).unwrap();
        fs::hard_link(&original, dir.join("alias")).unwrap();
        let path = dir.join("data");
        fs::write(&path, vec![2; 8192]).unwrap();
        expected += fs::metadata(path).unwrap().blocks() * 512;
    }
    let tree = Mutex::new(Tree::new(fixture.0.clone()));
    let gate = Gate::default();
    let device = fs::metadata(&fixture.0).unwrap().dev() as u64;
    pool::scan(&tree, &gate, device, 4).unwrap();
    assert_eq!(tree.lock().unwrap().files, 25);
    assert_eq!(tree.lock().unwrap().bytes(), expected);
    // Shrink a directory after its initial aggregate has reached the root.
    let dir = fixture.0.join("0/nested");
    let path = dir.join("data");
    let allocated = fs::metadata(&path).unwrap().blocks() * 512;
    fs::write(path, b"").unwrap();
    let id = tree.lock().unwrap().lookup(&dir).unwrap();
    visit(
        &tree,
        &gate,
        device,
        &mut VecDeque::from([(id, false)]),
        false,
    )
    .unwrap();
    assert_eq!(tree.lock().unwrap().bytes(), expected - allocated);
}

#[test]
fn delete_confirmation_identifies_the_entry_at_the_displayed_path() {
    let fixture = Fixture::new();
    let path = fixture.0.join("同名 替换.txt");
    fs::write(&path, b"original").unwrap();
    let mut tree = Tree::new(fixture.0.clone());
    read::entries(&fixture.0, |items, _| {
        for item in items {
            tree.put(0, item);
        }
        true
    })
    .unwrap();
    assert!(delete_target(&tree, 0).is_err());
    let id = tree.lookup(&path).unwrap();
    let confirmed = delete_target(&tree, id).unwrap();
    assert_eq!(Path::new(&confirmed.path), path);
    fs::rename(&path, fixture.0.join("original")).unwrap();
    assert!(delete_target(&tree, id).is_err());
    fs::write(&path, b"replacement").unwrap();
    assert!(confirmed != delete_target(&tree, id).unwrap());
}

#[test]
fn permanent_delete_removes_directory_contents_but_preserves_symlink_targets() {
    let fixture = Fixture::new();
    let external = Fixture::new();
    let directory = fixture.0.join("目录");
    fs::create_dir(&directory).unwrap();
    let outside = external.0.join("kept");
    fs::write(&outside, b"keep").unwrap();
    fs::write(directory.join("file"), b"delete").unwrap();
    std::os::unix::fs::symlink(&external.0, directory.join("link")).unwrap();
    let link = fixture.0.join("standalone link");
    std::os::unix::fs::symlink(&external.0, &link).unwrap();
    let mut tree = Tree::new(fixture.0.clone());
    read::entries(&fixture.0, |items, _| {
        for item in items {
            tree.put(0, item);
        }
        true
    })
    .unwrap();
    for path in [&link, &directory] {
        let target = delete_target(&tree, tree.lookup(path).unwrap()).unwrap();
        remove_from_disk(&target).unwrap();
        assert!(fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
    }
    assert_eq!(fs::read(outside).unwrap(), b"keep");
}
