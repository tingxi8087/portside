//! Local, metadata-only directory snapshots. Keep the tree native and page its children to the view.
use serde::Serialize;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::ipc::Channel;

#[derive(Default)]
pub struct DiskState(Mutex<State>);
#[derive(Default)]
struct State {
    job: Option<(String, Arc<AtomicBool>)>,
    snapshot: Option<(String, Tree)>,
}
struct Node {
    name: OsString,
    size: u64,
    directory: bool,
    children: Vec<usize>,
    parent: usize,
}
struct Tree {
    root: PathBuf,
    nodes: Vec<Node>,
}
#[derive(Clone, Default, Serialize)]
pub struct Progress {
    files: u64,
    bytes: u64,
    skipped: u64,
}
#[derive(Serialize)]
pub struct Entry {
    id: usize,
    name: String,
    size: u64,
    directory: bool,
}
#[derive(Serialize)]
pub struct Listing {
    path: String,
    size: u64,
    count: usize,
    entries: Vec<Entry>,
}

impl Tree {
    fn path(&self, mut id: usize) -> Result<PathBuf, String> {
        let mut names = Vec::new();
        while id != 0 {
            let node = self.nodes.get(id).ok_or("项目不存在")?;
            names.push(&node.name);
            id = node.parent;
        }
        let mut path = self.root.clone();
        path.extend(names.into_iter().rev());
        Ok(path)
    }
    fn listing(&self, id: usize, offset: usize) -> Result<Listing, String> {
        let path = self.path(id)?;
        let node = &self.nodes[id];
        let entries = node
            .children
            .iter()
            .skip(offset)
            .take(200)
            .map(|&id| {
                let n = &self.nodes[id];
                Entry {
                    id,
                    name: n.name.to_string_lossy().into_owned(),
                    size: n.size,
                    directory: n.directory,
                }
            })
            .collect();
        Ok(Listing {
            path: path.display().to_string(),
            size: node.size,
            count: node.children.len(),
            entries,
        })
    }
}

fn scan(
    root: PathBuf,
    stop: &AtomicBool,
    mut report: impl FnMut(&Progress),
) -> Result<(Tree, Progress), String> {
    let metadata = fs::metadata(&root).map_err(|e| e.to_string())?;
    let device = metadata.dev();
    let mut tree = Tree {
        root: root.clone(),
        nodes: vec![Node {
            name: OsString::new(),
            size: 0,
            directory: true,
            children: vec![],
            parent: 0,
        }],
    };
    let mut pending = vec![(0, root)];
    let mut linked = HashSet::new();
    let mut progress = Progress::default();
    let mut last = Instant::now();
    while let Some((parent, path)) = pending.pop() {
        if stop.load(Ordering::Relaxed) {
            return Err("已停止扫描".into());
        }
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(e) if parent == 0 => return Err(e.to_string()),
            Err(_) => {
                progress.skipped += 1;
                continue;
            }
        };
        for item in entries {
            if stop.load(Ordering::Relaxed) {
                return Err("已停止扫描".into());
            }
            if last.elapsed() >= Duration::from_millis(200) {
                report(&progress);
                last = Instant::now();
            }
            let Ok(item) = item else {
                progress.skipped += 1;
                continue;
            };
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                progress.skipped += 1;
                continue;
            };
            if meta.dev() != device {
                progress.skipped += 1;
                continue;
            }
            let directory = meta.is_dir();
            let id = tree.nodes.len();
            let mut size = 0;
            if directory {
                pending.push((id, path))
            } else {
                progress.files += 1;
                if meta.nlink() <= 1 || linked.insert(meta.ino()) {
                    size = meta.blocks() * 512
                }
                progress.bytes += size;
            }
            tree.nodes.push(Node {
                name: item.file_name(),
                size,
                directory,
                children: vec![],
                parent,
            });
            tree.nodes[parent].children.push(id);
        }
    }
    // Parents always precede children. Aggregate and sort each directory once.
    for id in (0..tree.nodes.len()).rev() {
        if stop.load(Ordering::Relaxed) {
            return Err("已停止扫描".into());
        }
        let mut children = std::mem::take(&mut tree.nodes[id].children);
        children.sort_unstable_by(|&a, &b| {
            tree.nodes[b]
                .size
                .cmp(&tree.nodes[a].size)
                .then_with(|| tree.nodes[a].name.cmp(&tree.nodes[b].name))
        });
        tree.nodes[id].children = children;
        if id != 0 {
            let parent = tree.nodes[id].parent;
            tree.nodes[parent].size += tree.nodes[id].size;
        }
    }
    Ok((tree, progress))
}

#[tauri::command]
pub async fn disk_scan(
    state: tauri::State<'_, DiskState>,
    job: String,
    path: String,
    progress: Channel<Progress>,
) -> Result<Progress, String> {
    let root = if path == "~" {
        PathBuf::from(std::env::var_os("HOME").ok_or("无法读取主目录")?)
    } else {
        PathBuf::from(path)
    };
    if !root.is_absolute() {
        return Err("请选择本地目录".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut state = state.0.lock().map_err(|e| e.to_string())?;
        if state.job.is_some() {
            return Err("已有扫描正在进行".into());
        }
        state.job = Some((job.clone(), stop.clone()));
    }
    let worker_stop = stop.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        scan(root, &worker_stop, |p| {
            let _ = progress.send(p.clone());
        })
    })
    .await;
    let mut state = state.0.lock().map_err(|e| e.to_string())?;
    state.job = None;
    if stop.load(Ordering::Relaxed) {
        return Err("已停止扫描".into());
    }
    let (tree, summary) = result.map_err(|e| e.to_string())??;
    state.snapshot = Some((job, tree));
    Ok(summary)
}
#[tauri::command]
pub fn disk_stop(state: tauri::State<DiskState>, job: String) {
    if let Ok(state) = state.0.lock() {
        if let Some((id, stop)) = &state.job {
            if id == &job {
                stop.store(true, Ordering::Relaxed)
            }
        }
    }
}
impl State {
    fn tree(&self, job: &str) -> Result<&Tree, String> {
        self.snapshot
            .as_ref()
            .filter(|(id, _)| id == job)
            .map(|(_, tree)| tree)
            .ok_or_else(|| "扫描结果已更新".into())
    }
}
#[tauri::command]
pub fn disk_list(
    state: tauri::State<DiskState>,
    job: String,
    id: usize,
    offset: usize,
) -> Result<Listing, String> {
    state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .tree(&job)?
        .listing(id, offset)
}
#[tauri::command]
pub async fn disk_reveal(
    state: tauri::State<'_, DiskState>,
    job: String,
    id: usize,
) -> Result<(), String> {
    let path = state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .tree(&job)?
        .path(id)?;
    tauri::async_runtime::spawn_blocking(move || {
        fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        let status = std::process::Command::new(Path::new("/usr/bin/open"))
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
mod tests {
    use super::*;
    #[test]
    fn scan_and_browse_cached_tree() {
        let root = std::env::temp_dir().join(format!("portside-disk-test-{}", std::process::id()));
        fs::create_dir_all(root.join("folder")).unwrap();
        let file = root.join("folder").join("测试 document");
        fs::write(&file, vec![1; 8192]).unwrap();
        fs::hard_link(&file, root.join("folder/alias")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let expected = fs::metadata(&file).unwrap().blocks() * 512
            + fs::symlink_metadata(root.join("loop")).unwrap().blocks() * 512;
        let (tree, summary) = scan(root.clone(), &AtomicBool::new(false), |_| {}).unwrap();
        let top = tree.listing(0, 0).unwrap();
        assert_eq!(summary.bytes, expected);
        assert_eq!(summary.files, 3);
        assert_eq!(top.size, expected);
        assert_eq!(top.entries[0].name, "folder");
        let folder = tree.listing(top.entries[0].id, 0).unwrap();
        assert_eq!(folder.count, 2);
        assert_eq!(
            tree.path(
                folder
                    .entries
                    .iter()
                    .find(|n| n.name == "测试 document")
                    .unwrap()
                    .id
            )
            .unwrap(),
            file
        );
        assert_eq!(tree.listing(0, 1).unwrap().entries.len(), 1);
        assert!(scan(root.clone(), &AtomicBool::new(true), |_| {}).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
