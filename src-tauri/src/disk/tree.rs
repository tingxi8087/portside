use super::read::Item;
use serde::Serialize;
use std::{
    collections::{BTreeSet, HashMap},
    ffi::OsString,
    path::{Path, PathBuf},
};

struct Node {
    name: OsString,
    parent: usize,
    size: u64,
    link: Option<u64>,
    children: Option<HashMap<OsString, usize>>,
}
#[derive(Serialize)]
pub struct Entry {
    id: usize,
    name: String,
    size: u64,
    directory: bool,
}
#[derive(Serialize)]
pub struct View {
    pub id: usize,
    path: String,
    size: u64,
    count: usize,
    entries: Vec<Entry>,
}
pub(super) struct Tree {
    pub root: PathBuf,
    nodes: HashMap<usize, Node>,
    next: usize,
    batch_parent: Option<usize>,
    links: HashMap<u64, BTreeSet<usize>>,
    pub files: u64,
    pub skipped: u64,
    pub phase: &'static str,
    pub current: PathBuf,
    pub warning: String,
    pub revision: u64,
}
impl Tree {
    pub fn new(root: PathBuf) -> Self {
        let mut nodes = HashMap::new();
        nodes.insert(
            0,
            Node {
                name: OsString::new(),
                parent: 0,
                size: 0,
                link: None,
                children: Some(HashMap::new()),
            },
        );
        Self {
            root,
            nodes,
            next: 1,
            batch_parent: None,
            links: HashMap::new(),
            files: 0,
            skipped: 0,
            phase: "scanning",
            current: PathBuf::new(),
            warning: String::new(),
            revision: 0,
        }
    }
    pub fn is_directory(&self, id: usize) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.children.is_some())
    }
    pub fn bytes(&self) -> u64 {
        self.nodes[&0].size
    }
    pub fn path(&self, mut id: usize) -> Option<PathBuf> {
        let mut parts = Vec::new();
        while id != 0 {
            let n = self.nodes.get(&id)?;
            parts.push(&n.name);
            id = n.parent
        }
        let mut path = self.root.clone();
        path.extend(parts.into_iter().rev());
        Some(path)
    }
    pub fn lookup(&self, path: &Path) -> Option<usize> {
        let mut id = 0;
        for name in path.strip_prefix(&self.root).ok()?.iter() {
            id = *self.nodes.get(&id)?.children.as_ref()?.get(name)?
        }
        Some(id)
    }
    pub fn view(&self, id: usize, limit: usize) -> View {
        let id = if self.nodes.get(&id).is_some_and(|n| n.children.is_some()) {
            id
        } else {
            0
        };
        let node = &self.nodes[&id];
        let children = node.children.as_ref().unwrap();
        let mut ids: Vec<_> = children.values().copied().collect();
        let compare = |a: &usize, b: &usize| {
            self.nodes[b]
                .size
                .cmp(&self.nodes[a].size)
                .then_with(|| self.nodes[a].name.cmp(&self.nodes[b].name))
        };
        if ids.len() > limit {
            ids.select_nth_unstable_by(limit, compare);
            ids.truncate(limit)
        }
        ids.sort_unstable_by(compare);
        View {
            id,
            path: self.path(id).unwrap().display().to_string(),
            size: node.size,
            count: children.len(),
            entries: ids
                .into_iter()
                .map(|id| {
                    let n = &self.nodes[&id];
                    Entry {
                        id,
                        name: n.name.to_string_lossy().into_owned(),
                        size: n.size,
                        directory: n.children.is_some(),
                    }
                })
                .collect(),
        }
    }
    pub fn in_subtree(&self, mut id: usize, root: usize) -> bool {
        while id != root {
            if id == 0 {
                return false;
            }
            let Some(node) = self.nodes.get(&id) else {
                return false;
            };
            id = node.parent;
        }
        true
    }

    // Child and hard-link sizes stay current within the batch. Propagate this
    // directory's net change to its ancestors once, before releasing the tree.
    pub fn batch(&mut self, parent: usize, apply: impl FnOnce(&mut Self)) {
        let old = self.nodes[&parent].size;
        self.batch_parent = Some(parent);
        apply(self);
        self.batch_parent = None;
        if parent != 0 {
            let node = self.nodes.get_mut(&parent).unwrap();
            let updated = std::mem::replace(&mut node.size, old);
            self.size(parent, updated);
        }
    }
    fn size(&mut self, mut id: usize, value: u64) {
        let old = self.nodes[&id].size;
        if old == value {
            return;
        }
        loop {
            let node = self.nodes.get_mut(&id).unwrap();
            node.size = node.size - old + value;
            if id == 0 || Some(id) == self.batch_parent {
                break;
            }
            id = node.parent;
        }
    }
    fn unlink(&mut self, id: usize) {
        let node = &self.nodes[&id];
        let bytes = node.size;
        let link = node.link;
        self.size(id, 0);
        if let Some(key) = link {
            let group = self.links.get_mut(&key).unwrap();
            let owner = group.first() == Some(&id);
            group.remove(&id);
            if let Some(&next) = group.first() {
                if owner {
                    self.size(next, bytes)
                }
            } else {
                self.links.remove(&key);
            }
        }
    }
    pub fn remove(&mut self, id: usize) {
        let node = &self.nodes[&id];
        let parent = node.parent;
        let name = node.name.clone();
        self.nodes
            .get_mut(&parent)
            .unwrap()
            .children
            .as_mut()
            .unwrap()
            .remove(&name);
        self.remove_contents(id);
    }
    fn remove_contents(&mut self, id: usize) {
        if let Some(children) = self.nodes.get_mut(&id).unwrap().children.take() {
            for child in children.into_values() {
                self.remove_contents(child)
            }
        } else {
            self.unlink(id);
            self.files -= 1
        }
        self.nodes.remove(&id);
    }
    pub fn child_ids(&self, id: usize) -> Option<BTreeSet<usize>> {
        Some(
            self.nodes
                .get(&id)?
                .children
                .as_ref()?
                .values()
                .copied()
                .collect(),
        )
    }
    // Returns the stable entry id and whether a new subtree needs traversal.
    pub fn put(&mut self, parent: usize, item: Item) -> (usize, bool) {
        let existing = self.nodes[&parent]
            .children
            .as_ref()
            .unwrap()
            .get(&item.name)
            .copied();
        let id = match existing {
            Some(id) if self.nodes[&id].children.is_some() == item.dir => id,
            other => {
                if let Some(id) = other {
                    self.remove(id)
                }
                let id = self.next;
                self.next += 1;
                self.nodes
                    .get_mut(&parent)
                    .unwrap()
                    .children
                    .as_mut()
                    .unwrap()
                    .insert(item.name.clone(), id);
                self.nodes.insert(
                    id,
                    Node {
                        name: item.name,
                        parent,
                        size: 0,
                        children: item.dir.then(HashMap::new),
                        link: None,
                    },
                );
                if item.dir {
                    return (id, true);
                }
                self.files += 1;
                id
            }
        };
        if !item.dir {
            if self.nodes[&id].link != item.link {
                self.unlink(id);
                self.nodes.get_mut(&id).unwrap().link = item.link;
                if let Some(k) = item.link {
                    let group = self.links.entry(k).or_default();
                    let before = group.first().copied();
                    group.insert(id);
                    if let Some(old) = before {
                        if id < old {
                            self.size(old, 0);
                        }
                    }
                }
            }
            let owner = item
                .link
                .map(|k| *self.links[&k].first().unwrap())
                .unwrap_or(id);
            self.size(owner, item.bytes);
        }
        (id, false)
    }
}
