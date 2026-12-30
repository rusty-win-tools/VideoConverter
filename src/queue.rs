use crate::engine::{Export, Plan, Preview, Progress, convert, inspect};
use anyhow::{Result, anyhow};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    thread::{self, JoinHandle},
};

pub const LIMIT: usize = 128;

pub enum State {
    Ready,
    Queued,
    Converting,
    Saved(Export),
    Failed(String),
    Canceled,
}

pub struct Entry {
    pub id: u64,
    pub path: PathBuf,
    pub preview: Option<Preview>,
    pub state: State,
    checked: bool,
}

impl Entry {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

enum Done {
    Preview(Preview),
    Saved(Export),
}

struct Worker {
    id: u64,
    progress: Arc<Progress>,
    handle: JoinHandle<Result<Done>>,
}

struct Batch {
    plan: Plan,
    total: usize,
    stopping: bool,
}

#[derive(Default)]
pub struct Queue {
    pub items: Vec<Entry>,
    pub selected: usize,
    pub history: VecDeque<Export>,
    next: u64,
    worker: Option<Worker>,
    batch: Option<Batch>,
}

impl Queue {
    pub fn active(&self) -> bool {
        self.worker.is_some() || self.busy()
    }

    pub fn busy(&self) -> bool {
        self.batch.is_some()
    }

    pub fn stopping(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| b.stopping)
    }

    pub fn current(&self) -> Option<&Entry> {
        self.items.get(self.selected)
    }

    pub fn add(&mut self, paths: Vec<PathBuf>) -> usize {
        if self.busy() {
            return paths.len();
        }
        let before = self.items.len();
        let total = paths.len();
        for path in paths {
            if self.items.len() >= LIMIT {
                break;
            }
            if self.items.iter().any(|entry| {
                entry
                    .path
                    .as_os_str()
                    .eq_ignore_ascii_case(path.as_os_str())
            }) {
                continue;
            }
            self.next += 1;
            self.items.push(Entry {
                id: self.next,
                path,
                state: State::Ready,
                preview: None,
                checked: false,
            });
        }
        let added = self.items.len() - before;
        if added > 0 {
            self.selected = before;
        }
        total - added
    }

    pub fn remove(&mut self) {
        if !self.busy()
            && let Some(item) = self.current()
        {
            if let Some(worker) = &self.worker
                && worker.id == item.id
            {
                worker.progress.cancel();
            }
            self.items.remove(self.selected);
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
        }
    }

    pub fn clear(&mut self) {
        if !self.busy() {
            self.cancel();
            self.items.clear();
            self.selected = 0;
        }
    }

    pub fn outstanding(&self) -> usize {
        self.items
            .iter()
            .filter(|item| !matches!(item.state, State::Saved(_)))
            .count()
    }

    pub fn start(&mut self, plan: &Plan) {
        if self.busy() || self.items.is_empty() {
            return;
        }
        let repeat = self.outstanding() == 0;
        let mut total = 0;
        for item in &mut self.items {
            if repeat || !matches!(item.state, State::Saved(_)) {
                total += 1;
                item.state = State::Queued;
            }
        }
        self.batch = Some(Batch {
            plan: plan.clone(),
            total,
            stopping: false,
        });
    }

    pub fn cancel(&mut self) {
        if let Some(worker) = &self.worker {
            worker.progress.cancel();
        }
        if let Some(batch) = &mut self.batch {
            batch.stopping = true;
            for item in &mut self.items {
                if matches!(item.state, State::Queued) {
                    item.state = State::Canceled;
                }
            }
        }
    }

    pub fn step(&self, id: u64) -> Option<(&'static str, u8)> {
        self.worker
            .as_ref()
            .filter(|w| w.id == id)
            .map(|w| w.progress.status())
    }

    pub fn progress(&self) -> Option<(String, f32)> {
        let batch = self.batch.as_ref()?;
        let left = self
            .items
            .iter()
            .filter(|e| matches!(e.state, State::Queued | State::Converting))
            .count();
        let done = batch.total - left;
        let Some(item) = self
            .items
            .iter()
            .find(|e| matches!(e.state, State::Converting))
        else {
            return Some(("Preparing queue…".into(), done as f32 / batch.total as f32));
        };
        let (stage, pct) = self.step(item.id).unwrap_or_default();
        let label = format!(
            "{} of {} · {stage} {pct}% · {}",
            done + 1,
            batch.total,
            item.name()
        );
        Some((
            label,
            (done as f32 + f32::from(pct) / 100.) / batch.total as f32,
        ))
    }

    fn finish(&mut self, id: u64, canceled: bool, result: Result<Done>) {
        let Some(item) = self.items.iter_mut().find(|e| e.id == id) else {
            return;
        };
        match result {
            Ok(Done::Saved(export)) => {
                self.history.push_front(export.clone());
                self.history.truncate(512);
                item.state = State::Saved(export);
                item.checked = item.preview.is_some();
            }
            Ok(Done::Preview(preview)) => {
                item.checked = true;
                item.preview = Some(preview);
            }
            Err(_) if canceled => {
                if matches!(item.state, State::Converting) {
                    item.state = State::Canceled;
                }
            }
            Err(error) => {
                if !matches!(item.state, State::Converting) {
                    item.checked = true;
                }
                if !matches!(
                    item.state,
                    State::Saved(_) | State::Failed(_) | State::Canceled
                ) {
                    item.state = State::Failed(format!("{error:#}"));
                }
            }
        }
    }

    // A single worker bounds full-size buffers. Conversions take precedence over idle previews.
    pub fn tick(&mut self, closing: bool) {
        if self
            .worker
            .as_ref()
            .is_some_and(|w| !w.handle.is_finished())
        {
            return;
        }
        if let Some(worker) = self.worker.take() {
            let result = worker.handle.join().unwrap_or_else(|_| {
                Err(anyhow!("The codec stopped unexpectedly. Try another file"))
            });
            self.finish(worker.id, worker.progress.canceled(), result);
        }
        if closing {
            self.batch = None;
            return;
        }
        let (index, plan) = if let Some(batch) = &self.batch {
            let Some(index) = self
                .items
                .iter()
                .position(|e| matches!(e.state, State::Queued))
            else {
                self.batch = None;
                return;
            };
            self.items[index].state = State::Converting;
            (index, Some(batch.plan.clone()))
        } else {
            let next = self
                .current()
                .filter(|item| !item.checked && !matches!(item.state, State::Canceled))
                .map(|_| self.selected)
                .or_else(|| {
                    self.items.iter().position(|e| {
                        !e.checked && matches!(e.state, State::Ready | State::Saved(_))
                    })
                });
            let Some(index) = next else { return };
            (index, None)
        };
        let item = &self.items[index];
        let id = item.id;
        let path = item.path.clone();
        let progress = Arc::new(Progress::default());
        let task = progress.clone();
        let handle = thread::Builder::new()
            .name("Converter".into())
            .spawn(move || match plan {
                Some(plan) => convert(&path, &plan, &task).map(Done::Saved),
                None => inspect(&path, &task).map(Done::Preview),
            });
        match handle {
            Ok(handle) => {
                self.worker = Some(Worker {
                    id,
                    progress,
                    handle,
                })
            }
            Err(error) => self.finish(id, false, Err(error.into())),
        }
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.progress.cancel();
            let _ = worker.handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    #[test]
    fn a_removed_probe_cannot_change_the_new_queue_and_cancel_stops_pending_rows() -> Result<()> {
        let root = tempfile::Builder::new()
            .prefix(".fixture-")
            .tempdir_in(std::path::absolute("src")?)?;
        let first = root.path().join("a.mp4");
        fs::write(&first, b"unreadable")?;
        let second = root.path().join("b.txt");
        fs::write(&second, b"not a supported extension")?;
        let mut queue = Queue::default();
        queue.add(vec![first.clone()]);
        queue.tick(false);
        queue.clear();
        assert_eq!(queue.add(vec![second.clone(), second, first]), 1);
        queue.start(&Plan::default());
        let start = Instant::now();
        while queue.busy() {
            assert!(start.elapsed() < Duration::from_secs(30));
            queue.tick(false);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            matches!(&queue.items[0].state, State::Failed(e) if e.contains("Unsupported input"))
        );
        assert!(matches!(queue.items[1].state, State::Failed(_)));
        queue.start(&Plan::default());
        queue.cancel();
        queue.tick(false);
        assert!(!queue.active());
        assert!(
            queue
                .items
                .iter()
                .all(|e| matches!(e.state, State::Canceled))
        );
        assert!(queue.history.is_empty());
        assert_eq!(fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }
}
