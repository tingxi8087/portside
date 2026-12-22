//! One visible analysis owns its tree, scanner and filesystem subscription.
mod pool;
mod read;
mod tree;
use notify::{Event, RecursiveMode, Watcher};
use serde::Serialize;
use std::{
    collections::{HashSet, VecDeque},
    ffi::CString,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::Duration,
};
use tree::{Tree, View};

#[derive(Default)]
struct Control {
    stop: bool,
    hidden: bool,
    manual: bool,
    dirty: HashSet<PathBuf>,
    resync: bool,
}
#[derive(Default)]
struct Gate {
    focus: AtomicUsize,
    control: Mutex<Control>,
    wake: Condvar,
}
impl Gate {
    fn runnable(&self) -> bool {
        let c = self.control.lock().unwrap();
        let c = self
            .wake
            .wait_while(c, |c| (c.hidden || c.manual) && !c.stop)
            .unwrap();
        !c.stop
    }
    fn stop(&self) {
        self.control.lock().unwrap().stop = true;
        self.wake.notify_all()
    }
}
struct Job {
    id: String,
    tree: Arc<Mutex<Tree>>,
    gate: Arc<Gate>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.gate.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
#[derive(Default)]
pub struct DiskState(Mutex<Option<Job>>);

fn root_path(path: String) -> Result<PathBuf, String> {
    let p = if path == "~" {
        PathBuf::from(std::env::var_os("HOME").ok_or("无法读取主目录")?)
    } else {
        PathBuf::from(path)
    };
    if !p.is_absolute() {
        return Err("请选择本地目录".into());
    }
    Ok(p)
}

fn observe(root: &Path, gate: &Arc<Gate>) -> notify::Result<notify::RecommendedWatcher> {
    let gate = gate.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        let mut c = gate.control.lock().unwrap();
        if c.stop {
            return;
        }
        match event {
            Ok(event) if !event.need_rescan() => {
                if !c.resync {
                    c.dirty.extend(event.paths);
                    if c.dirty.len() > 4096 {
                        c.dirty.clear();
                        c.resync = true
                    }
                }
            }
            _ => {
                c.resync = true;
                c.dirty.clear()
            }
        }
        gate.wake.notify_all();
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

fn backing_mounts(root: &Path, parent: &Path, name: &std::ffi::OsStr) -> bool {
    root == Path::new("/") && parent == Path::new("/System") && name == "Volumes"
}

fn visit(
    tree: &Mutex<Tree>,
    gate: &Gate,
    device: u64,
    queue: &mut VecDeque<(usize, bool)>,
    initial: bool,
) -> Result<(), String> {
    while let Some((id, deep)) = queue.pop_front() {
        if !gate.runnable() {
            break;
        }
        read_directory(tree, gate, device, id, deep, initial, |items| {
            queue.extend(items)
        })?;
    }
    Ok(())
}

fn read_directory(
    tree: &Mutex<Tree>,
    gate: &Gate,
    device: u64,
    id: usize,
    deep: bool,
    initial: bool,
    mut enqueue: impl FnMut(Vec<(usize, bool)>),
) -> Result<(), String> {
    let (path, mut stale) = {
        let mut t = tree.lock().unwrap();
        let Some(path) = t.path(id) else {
            return Ok(());
        };
        t.current = path.clone();
        (path, if initial { None } else { t.child_ids(id) })
    };
    // The merged startup namespace already exposes Data through firmlinks
    // such as /Users. Its backing mount would count the same files twice.
    let result = read::entries(&path, |batch, skipped| {
        if !gate.runnable() {
            return false;
        }
        let mut t = tree.lock().unwrap();
        if !t.is_directory(id) {
            return false;
        }
        let mut discovered = Vec::new();
        t.skipped += skipped;
        t.batch(id, |t| {
            for item in batch {
                if item.dev != device || backing_mounts(&t.root, &path, &item.name) {
                    t.skipped += 1;
                    continue;
                }
                let dir = item.dir;
                let (child, new) = t.put(id, item);
                if let Some(stale) = stale.as_mut() {
                    stale.remove(&child);
                }
                if new || deep && dir {
                    discovered.push((child, deep))
                }
            }
        });
        t.revision += 1;
        drop(t);
        if !discovered.is_empty() {
            enqueue(discovered)
        }
        true
    });
    if !gate.runnable() {
        return Ok(());
    }
    let mut t = tree.lock().unwrap();
    match result {
        Err(e) if id == 0 => return Err(e.to_string()),
        Err(_) => t.skipped += 1,
        Ok(()) => {
            if let Some(stale) = stale {
                for child in stale {
                    if t.path(child).is_some() {
                        t.remove(child);
                    }
                }
                t.revision += 1
            }
        }
    }
    Ok(())
}

fn work(tree: &Mutex<Tree>, gate: &Arc<Gate>) -> Result<(), String> {
    let root = fs::canonicalize(&tree.lock().unwrap().root).map_err(|e| e.to_string())?;
    let device = fs::metadata(&root).map_err(|e| e.to_string())?.dev() as u64;
    tree.lock().unwrap().root = root.clone();
    let watcher = observe(&root, gate);
    pool::scan(tree, gate, device, pool::READERS)?;
    if let Err(e) = &watcher {
        tree.lock().unwrap().warning = format!("自动更新不可用：{e}");
    }
    {
        let mut t = tree.lock().unwrap();
        t.phase = if gate.control.lock().unwrap().stop {
            "scanning"
        } else if watcher.is_err() {
            "complete"
        } else {
            "watching"
        };
    }
    if watcher.is_err() {
        return Ok(());
    }
    loop {
        let c = gate.control.lock().unwrap();
        let mut c = gate
            .wake
            .wait_while(c, |c| {
                !c.stop && (c.hidden || c.manual || (!c.resync && c.dirty.is_empty()))
            })
            .unwrap();
        if c.stop {
            break;
        }
        // Coalesce short bursts; release the lock so cancellation can wake immediately.
        (c, _) = gate
            .wake
            .wait_timeout_while(c, Duration::from_millis(350), |c| {
                !c.stop && !c.hidden && !c.manual
            })
            .unwrap();
        if c.stop {
            break;
        }
        if c.hidden || c.manual {
            continue;
        }
        let deep = std::mem::take(&mut c.resync);
        let dirty = std::mem::take(&mut c.dirty);
        drop(c);
        let mut dirs = HashSet::new();
        {
            let t = tree.lock().unwrap();
            if deep {
                dirs.insert(0);
            } else {
                for p in dirty {
                    // Reconcile the closest known parent to handle creations and renames.
                    for parent in p.parent().into_iter().flat_map(Path::ancestors) {
                        if let Some(id) = t.lookup(parent) {
                            if t.is_directory(id) {
                                dirs.insert(id);
                                break;
                            }
                        }
                    }
                    if let Some(id) = t.lookup(&p) {
                        if t.is_directory(id) {
                            dirs.insert(id);
                        }
                    }
                }
            }
        }
        visit(
            tree,
            gate,
            device,
            &mut dirs.into_iter().map(|id| (id, deep)).collect(),
            false,
        )?;
    }
    drop(watcher);
    Ok(())
}

#[tauri::command]
pub fn disk_scan(state: tauri::State<DiskState>, job: String, path: String) -> Result<(), String> {
    let root = root_path(path)?;
    let mut s = state.0.lock().unwrap();
    if s.is_some() {
        return Err("请先结束当前分析".into());
    }
    let tree = Arc::new(Mutex::new(Tree::new(root)));
    let gate = Arc::new(Gate::default());
    let t = tree.clone();
    let g = gate.clone();
    let worker = thread::spawn(move || {
        let result = work(&t, &g);
        if g.control.lock().unwrap().stop {
            t.lock().unwrap().phase = "partial";
        } else if let Err(e) = result {
            let mut t = t.lock().unwrap();
            t.phase = "error";
            t.warning = e
        }
    });
    *s = Some(Job {
        id: job,
        tree,
        gate,
        worker: Some(worker),
    });
    Ok(())
}

#[derive(Serialize)]
pub struct Snapshot {
    phase: &'static str,
    current: String,
    files: u64,
    bytes: u64,
    skipped: u64,
    warning: String,
    revision: u64,
    view: Option<View>,
}
impl DiskState {
    fn with<T>(&self, id: &str, f: impl FnOnce(&Job) -> T) -> Result<T, String> {
        let s = self.0.lock().unwrap();
        Ok(f(s.as_ref().filter(|j| j.id == id).ok_or("分析已结束")?))
    }
}
#[tauri::command]
pub fn disk_list(
    state: tauri::State<DiskState>,
    job: String,
    id: usize,
    limit: usize,
    revision: Option<u64>,
) -> Result<Snapshot, String> {
    state.with(&job, |j| {
        j.gate.focus.store(id, AtomicOrdering::Relaxed);
        let t = j.tree.lock().unwrap();
        Snapshot {
            phase: t.phase,
            current: t.current.display().to_string(),
            files: t.files,
            bytes: t.bytes(),
            skipped: t.skipped,
            warning: t.warning.clone(),
            revision: t.revision,
            view: (revision != Some(t.revision)).then(|| t.view(id, limit)),
        }
    })
}
#[tauri::command]
pub fn disk_control(
    state: tauri::State<DiskState>,
    job: String,
    hidden: Option<bool>,
    paused: Option<bool>,
    stop: Option<bool>,
) -> Result<(), String> {
    state.with(&job, |j| {
        let mut c = j.gate.control.lock().unwrap();
        if let Some(v) = hidden {
            c.hidden = v
        }
        if let Some(v) = paused {
            c.manual = v
        }
        if stop == Some(true) {
            c.stop = true
        }
        drop(c);
        j.gate.wake.notify_all();
    })
}
#[tauri::command]
pub async fn disk_clear(state: tauri::State<'_, DiskState>, job: String) -> Result<(), String> {
    let old = {
        let mut s = state.0.lock().unwrap();
        if s.as_ref().is_some_and(|j| j.id == job) {
            s.take()
        } else {
            None
        }
    };
    if let Some(job) = old {
        job.gate.stop();
        tauri::async_runtime::spawn_blocking(move || drop(job))
            .await
            .map_err(|e| e.to_string())?
    }
    Ok(())
}
#[derive(Serialize)]
pub struct Volume {
    total: u64,
    used: u64,
    available: u64,
}
#[tauri::command]
pub async fn disk_volume(path: String) -> Result<Volume, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path =
            CString::new(root_path(path)?.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let s = unsafe { stat.assume_init() };
        let block = s.f_bsize as u64;
        Ok(Volume {
            total: s.f_blocks * block,
            used: s.f_blocks.saturating_sub(s.f_bavail) * block,
            available: s.f_bavail * block,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn disk_entry_path(
    state: tauri::State<DiskState>,
    job: String,
    id: usize,
) -> Result<String, String> {
    let path = state
        .with(&job, |j| j.tree.lock().unwrap().path(id))?
        .ok_or("项目已移除")?;
    path.into_os_string()
        .into_string()
        .map_err(|_| "此路径无法准确复制为文本".into())
}

#[derive(Serialize, serde::Deserialize, PartialEq)]
pub struct DeleteTarget {
    path: String,
    identity: String,
    directory: bool,
}

fn delete_target(tree: &Tree, id: usize) -> Result<DeleteTarget, String> {
    if id == 0 {
        return Err("不能删除扫描根目录".into());
    }
    let path = tree.path(id).ok_or("项目已移除")?;
    let parent = path.parent().ok_or("无效路径")?;
    if fs::canonicalize(parent).map_err(|e| e.to_string())? != parent {
        return Err("上级目录已变化，请重新扫描".into());
    }
    let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    Ok(DeleteTarget {
        path: path
            .into_os_string()
            .into_string()
            .map_err(|_| "无法准确显示完整路径")?,
        directory: meta.is_dir(),
        identity: format!("{}:{}", meta.dev(), meta.ino()),
    })
}

#[tauri::command]
pub fn disk_delete_target(
    state: tauri::State<DiskState>,
    job: String,
    id: usize,
) -> Result<DeleteTarget, String> {
    state.with(&job, |j| delete_target(&j.tree.lock().unwrap(), id))?
}

fn remove_from_disk(target: &DeleteTarget) -> std::io::Result<()> {
    if target.directory {
        fs::remove_dir_all(&target.path)
    } else {
        fs::remove_file(&target.path)
    }
}

#[tauri::command]
pub async fn disk_delete(
    state: tauri::State<'_, DiskState>,
    job: String,
    id: usize,
    target: DeleteTarget,
) -> Result<(), String> {
    let tree = state.with(&job, |j| j.tree.clone())?;
    tauri::async_runtime::spawn_blocking(move || {
        if delete_target(&tree.lock().unwrap(), id)? != target {
            return Err("项目已变化，请重新确认删除".into());
        }
        remove_from_disk(&target).map_err(|e| format!("删除失败：{e}"))?;
        let mut t = tree.lock().unwrap();
        if t.path(id).is_some()
            && fs::symlink_metadata(&target.path)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            t.remove(id);
            t.revision += 1;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn disk_reveal(
    state: tauri::State<'_, DiskState>,
    job: String,
    id: usize,
) -> Result<(), String> {
    let path = state
        .with(&job, |j| j.tree.lock().unwrap().path(id))?
        .ok_or("项目已移除")?;
    tauri::async_runtime::spawn_blocking(move || {
        fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("Finder 无法定位项目".into())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests;
