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
