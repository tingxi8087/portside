// Only the initial traversal is parallel. Change reconciliation retains its
// ordered removal/update semantics. Workers share one bounded-size read buffer each.
use super::*;

pub(super) const READERS: usize = 4;

#[derive(Default)]
struct Queue {
    normal: VecDeque<(usize, bool)>,
    preferred: VecDeque<(usize, bool)>,
    focus: usize,
    active: usize,
    closed: bool,
}
impl Queue {
    fn prioritize(&mut self, focus: usize, tree: &Tree) {
        self.normal.append(&mut self.preferred);
        if focus != 0 {
            let (preferred, normal) = self
                .normal
                .drain(..)
                .partition(|&(id, _)| tree.in_subtree(id, focus));
            self.normal = normal;
            self.preferred = preferred;
        }
        self.focus = focus;
    }
    fn pop(&mut self) -> Option<(usize, bool)> {
        self.preferred
            .pop_front()
            .or_else(|| self.normal.pop_front())
    }
}

pub(super) fn scan(
    tree: &Mutex<Tree>,
    gate: &Gate,
    device: u64,
    readers: usize,
) -> Result<(), String> {
    let queue = Mutex::new(Queue {
        normal: VecDeque::from([(0, false)]),
        ..Default::default()
    });
    let ready = Condvar::new();
    let run = || -> Result<(), String> {
        loop {
            let mut q = queue.lock().unwrap();
            let id = loop {
                if q.closed {
                    return Ok(());
                }
                let focus = gate.focus.load(AtomicOrdering::Relaxed);
                if q.focus != focus {
                    q.prioritize(focus, &tree.lock().unwrap())
                }
                if let Some((id, _)) = q.pop() {
                    q.active += 1;
                    break id;
                }
                if q.active == 0 {
                    return Ok(());
                }
                q = ready.wait(q).unwrap();
            };
            drop(q);
            let result = if gate.runnable() {
                read_directory(tree, gate, device, id, false, true, |children| {
                    let mut q = queue.lock().unwrap();
                    if q.focus == 0 {
                        q.normal.extend(children)
                    } else {
                        let t = tree.lock().unwrap();
                        for item in children {
                            if t.in_subtree(item.0, q.focus) {
                                q.preferred.push_back(item)
                            } else {
                                q.normal.push_back(item)
                            }
                        }
                    }
                    ready.notify_all();
                })
            } else {
                Ok(())
            };
            let mut q = queue.lock().unwrap();
            q.active -= 1;
            if result.is_err() || gate.control.lock().unwrap().stop {
                q.closed = true
            }
            ready.notify_all();
            result?;
        }
    };
    thread::scope(|scope| {
        let workers: Vec<_> = (1..readers).map(|_| scope.spawn(&run)).collect();
        let result = run();
        for worker in workers {
            worker.join().map_err(|_| "目录读取线程异常")??
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn directory(tree: &mut Tree, parent: usize, name: &str) -> usize {
        tree.put(
            parent,
            read::Item {
                name: name.into(),
                dir: true,
                bytes: 0,
                link: None,
                dev: 1,
            },
        )
        .0
    }
    #[test]
    fn focus_selects_queued_descendants_before_unrelated_work() {
        let mut tree = Tree::new("/".into());
        let a = directory(&mut tree, 0, "A");
        let b = directory(&mut tree, 0, "B");
        let aa = directory(&mut tree, a, "nested");
        let bb = directory(&mut tree, b, "nested");
        let mut q = Queue {
            normal: VecDeque::from([(aa, false), (b, false), (bb, false)]),
            ..Default::default()
        };
        q.prioritize(b, &tree);
        assert_eq!(q.pop(), Some((b, false)));
        q.prioritize(a, &tree);
        assert_eq!(q.pop(), Some((aa, false)));
        assert_eq!(q.pop(), Some((bb, false)));
        assert!(q.pop().is_none());
    }
}
