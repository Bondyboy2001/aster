//! The list of documents being turned into markdown, and which of their pages
//! are next.
//!
//! This is only the bookkeeping: who is waiting, who is being worked on, who is
//! done. It does no OCR and touches no files except to save and load itself. A
//! job (one per document, named by its doc id) keeps its pages in the order
//! they should be done; the job at the front is served first, so a page the
//! reader is looking at can jump the line. The list is saved to `jobs.json` so
//! work survives a restart. Pages being worked on when the server stops come
//! back as waiting; what was already finished lives in the page cache, not
//! here.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::files::write_json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub engine: Engine,
    pub at: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// How far one job has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobInfo {
    pub id: u32,
    pub doc_id: String,
    /// Every page this job has ever been asked to do.
    pub total: u32,
    pub done: u32,
    pub failed: u32,
    /// Whether any page is still waiting or being worked on.
    pub running: bool,
}

/// One job's pages by state, as `Queue::pages` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobPages {
    pub doc: String,
    /// Waiting, next one first.
    pub pending: Vec<u32>,
    pub running: Vec<u32>,
    pub done: Vec<u32>,
    pub failed: Vec<u32>,
}

/// One document's pages, sorted by what they are doing.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    preset: Option<Engine>,
    id: u32,
    doc: String,
    /// Waiting, next one first.
    pending: VecDeque<u32>,
    schedule: Option<Schedule>,
    parallel_workers: bool,
    /// Handed out by `take` and not yet finished.
    in_flight: Vec<u32>,
    done: Vec<u32>,
    failed: Vec<u32>,
}

impl Job {
    fn new(id: u32, doc: &str) -> Job {
        Job {
            preset: None,
            id,
            doc: doc.to_string(),
            pending: VecDeque::new(),
            schedule: None,
            parallel_workers: false,
            in_flight: Vec::new(),
            done: Vec::new(),
            failed: Vec::new(),
        }
    }

    fn ready(&self, model: &str, time: u64) -> bool {
        !self.pending.is_empty()
            && self
                .schedule
                .is_none_or(|s| s.at <= time && s.engine.spec().model == model)
    }

    fn has_work(&self) -> bool {
        !self.pending.is_empty() || !self.in_flight.is_empty()
    }

    fn knows(&self, page: u32) -> bool {
        self.pending.contains(&page) || self.in_flight.contains(&page) || self.done.contains(&page)
    }
}

/// All jobs, in the order they are served.
#[derive(Debug, Default)]
pub struct Queue {
    pub model: String,
    jobs: Vec<Job>,
    next_id: u32,
}

impl Queue {
    /// Ask for `pages` (1-based) of `doc` to be done. If the document already
    /// has a job the pages join it, except those already done, waiting or being
    /// worked on. A page that failed before is waiting again. Returns the job's
    /// id.
    pub fn add(&mut self, doc: &str, pages: &[u32]) -> u32 {
        let at = match self.jobs.iter().position(|j| j.doc == doc) {
            Some(at) => at,
            None => {
                let id = self.next_id;
                self.next_id = self.next_id.saturating_add(1);
                self.jobs.push(Job::new(id, doc));
                self.jobs.len() - 1
            }
        };
        let job = &mut self.jobs[at];
        if pages.len() > 16 || job.pending.len() + job.in_flight.len() + job.done.len() > 16 {
            let mut known: HashSet<u32> = job
                .pending
                .iter()
                .chain(job.in_flight.iter())
                .chain(job.done.iter())
                .copied()
                .collect();
            let mut added = Vec::new();
            for &page in pages {
                if page != 0 && known.insert(page) {
                    added.push(page);
                }
            }
            if !job.failed.is_empty() && !added.is_empty() {
                let added_set: HashSet<u32> = added.iter().copied().collect();
                job.failed.retain(|p| !added_set.contains(p));
            }
            job.pending.extend(added);
        } else {
            for &page in pages {
                if page == 0 || job.knows(page) {
                    continue;
                }
                job.failed.retain(|&p| p != page);
                job.pending.push_back(page);
            }
        }
        job.id
    }

    pub fn schedules(&self) -> Vec<(String, Schedule)> {
        self.jobs
            .iter()
            .filter(|j| j.has_work())
            .filter_map(|j| Some((j.doc.clone(), j.schedule?)))
            .collect()
    }

    pub fn schedule(&mut self, doc: &str, pages: &[u32], schedule: Schedule) -> u32 {
        let id = self.add(doc, pages);
        self.jobs.iter_mut().find(|j| j.id == id).unwrap().schedule = Some(schedule);
        id
    }

    pub fn allow_parallel_workers(&mut self, id: u32) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.parallel_workers = true;
        }
    }

    pub fn set_preset(&mut self, id: u32, engine: Option<Engine>) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.preset = engine;
        }
    }

    pub fn preset(&self, doc: &str) -> Option<Engine> {
        self.jobs
            .iter()
            .find(|j| j.doc == doc && j.has_work())?
            .preset
    }

    pub fn has_preset(&self) -> bool {
        self.jobs.iter().any(|j| j.has_work() && j.preset.is_some())
    }

    pub fn next_job(&mut self) -> Option<(u32, Option<Engine>, bool)> {
        self.jobs.retain(Job::has_work);
        let time = now();
        let job = self.jobs.iter().find(|j| j.ready(&self.model, time))?;
        Some((job.id, job.preset, job.parallel_workers))
    }

    /// The reader is looking at `page`: do it next, and this job first. Does
    /// nothing unless that page is waiting.
    pub fn focus(&mut self, job: u32, page: u32) {
        let Some(at) = self.jobs.iter().position(|j| j.id == job) else {
            return;
        };
        let Some(spot) = self.jobs[at].pending.iter().position(|&p| p == page) else {
            return;
        };
        self.jobs[at].pending.remove(spot);
        self.jobs[at].pending.push_front(page);
        let first = self.jobs.remove(at);
        self.jobs.insert(0, first);
    }

    /// Hand out the next page as `(job, doc, page)` and mark it in flight. Jobs
    /// that have nothing left to do are dropped first, so a finished job stays
    /// listed until the next call.
    #[cfg(test)]
    pub fn take(&mut self) -> Option<(u32, String, u32)> {
        let (id, _, _) = self.next_job()?;
        self.take_from(id)
    }

    pub fn take_from(&mut self, id: u32) -> Option<(u32, String, u32)> {
        let job = self.jobs.iter_mut().find(|j| j.id == id)?;
        let page = job.pending.pop_front()?;
        job.in_flight.push(page);
        Some((job.id, job.doc.clone(), page))
    }

    /// The next `n` pages in the order `take` would give them, without taking
    /// them (so their renders can be prepared ahead).
    pub fn peek(&self, n: usize) -> Vec<(String, u32)> {
        self.jobs
            .iter()
            .filter(|j| j.ready(&self.model, now()))
            .flat_map(|j| j.pending.iter().map(|&p| (j.doc.clone(), p)))
            .take(n)
            .collect()
    }

    /// A page that was handed out is finished, well or badly. Ignored if the
    /// page isn't in flight (its job was stopped meanwhile).
    pub fn finish(&mut self, job: u32, page: u32, r: Result<(), String>) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == job) else {
            return;
        };
        let Some(spot) = job.in_flight.iter().position(|&p| p == page) else {
            return;
        };
        job.in_flight.remove(spot);
        match r {
            Ok(()) => job.done.push(page),
            Err(_) => job.failed.push(page),
        }
    }

    /// A page that was handed out wasn't done (cancelled, or the server is
    /// stopping): it goes back to the front of its job.
    pub fn requeue(&mut self, job: u32, page: u32) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == job) else {
            return;
        };
        let Some(spot) = job.in_flight.iter().position(|&p| p == page) else {
            return;
        };
        job.in_flight.remove(spot);
        job.pending.push_front(page);
    }

    /// Drop the job. Returns the pages that were in flight, so the caller can
    /// cancel them.
    pub fn stop(&mut self, job: u32) -> Vec<u32> {
        match self.jobs.iter().position(|j| j.id == job) {
            Some(at) => self.jobs.remove(at).in_flight,
            None => Vec::new(),
        }
    }

    /// The document is gone: drop its job.
    pub fn remove_doc(&mut self, doc: &str) {
        self.jobs.retain(|j| j.doc != doc);
    }

    /// One job's pages, sorted by what they are doing.
    pub fn pages(&self, job: u32) -> Option<JobPages> {
        let j = self.jobs.iter().find(|j| j.id == job)?;
        Some(JobPages {
            doc: j.doc.clone(),
            pending: j.pending.iter().copied().collect(),
            running: j.in_flight.clone(),
            done: j.done.clone(),
            failed: j.failed.clone(),
        })
    }

    /// Every waiting page of the job fails (its PDF can't be read). Returns
    /// those pages; pages in flight are left to finish.
    pub fn fail_pending(&mut self, job: u32) -> Vec<u32> {
        let Some(j) = self.jobs.iter_mut().find(|j| j.id == job) else {
            return Vec::new();
        };
        let pages: Vec<u32> = j.pending.drain(..).collect();
        j.failed.extend(&pages);
        pages
    }

    pub fn job_for(&self, doc: &str) -> Option<u32> {
        self.jobs.iter().find(|j| j.doc == doc).map(|j| j.id)
    }

    /// Every job, in the order they are served.
    pub fn info(&self) -> Vec<JobInfo> {
        self.jobs
            .iter()
            .map(|j| JobInfo {
                id: j.id,
                doc_id: j.doc.clone(),
                total: count(j.pending.len() + j.in_flight.len() + j.done.len() + j.failed.len()),
                done: count(j.done.len()),
                failed: count(j.failed.len()),
                running: j.has_work(),
            })
            .collect()
    }

    /// A serializable snapshot of the queue, so disk I/O can happen outside the
    /// state lock and off the async runtime.
    pub fn snapshot(&self) -> SavedQueue {
        SavedQueue {
            next_id: self.next_id,
            jobs: self
                .jobs
                .iter()
                .map(|j| SavedJob {
                    id: j.id,
                    preset: j.preset,
                    parallel_workers: j.parallel_workers,
                    schedule: j.schedule,
                    doc: j.doc.clone(),
                    pages: j.in_flight.iter().chain(&j.pending).copied().collect(),
                })
                .filter(|j| !j.pages.is_empty())
                .collect(),
        }
    }

    /// Failed pages are not kept: a page that always fails must not be retried
    /// (and billed) on every launch; the reader can press Run again.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.snapshot().write(path)
    }

    /// Read a queue saved by `save`. A missing or unreadable file gives an empty
    /// queue; losing the list is better than refusing to start.
    pub fn load(path: &Path) -> Queue {
        let Some(file) = fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<SavedQueue>(&b).ok())
        else {
            return Queue::default();
        };
        let mut queue = Queue::default();
        for saved in file.jobs {
            let taken = queue
                .jobs
                .iter()
                .any(|j| j.id == saved.id || j.doc == saved.doc);
            if taken || saved.doc.is_empty() {
                continue;
            }
            let mut job = Job::new(saved.id, &saved.doc);
            job.preset = saved.preset;
            job.parallel_workers = saved.parallel_workers;
            job.schedule = saved.schedule;
            let mut seen = HashSet::with_capacity(saved.pages.len());
            for page in saved.pages {
                if page != 0 && seen.insert(page) {
                    job.pending.push_back(page);
                }
            }
            queue.next_id = queue.next_id.max(job.id.saturating_add(1));
            queue.jobs.push(job);
        }
        queue.next_id = queue.next_id.max(file.next_id);
        queue
    }
}

/// A page count as `u32` (a PDF never has billions of pages).
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The shape of `jobs.json`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedQueue {
    next_id: u32,
    jobs: Vec<SavedJob>,
}

impl SavedQueue {
    pub fn write(&self, path: &Path) -> io::Result<()> {
        write_json(path, self)
    }
}

#[derive(Serialize, Deserialize)]
struct SavedJob {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<Engine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule: Option<Schedule>,
    #[serde(default, alias = "second_worker")]
    parallel_workers: bool,
    id: u32,
    doc: String,
    pages: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(dir: &tempfile::TempDir) -> std::path::PathBuf {
        dir.path().join("ocr").join("jobs.json")
    }

    fn at(doc: &str, page: u32) -> (String, u32) {
        (doc.to_string(), page)
    }

    #[test]
    fn preset_survives_restart_and_is_cleared_when_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut q = Queue::default();
        let id = q.add("book", &[3, 1, 2]);
        q.set_preset(id, Some(Engine::Surya));
        assert_eq!(q.take().unwrap().2, 3);
        q.save(&path(&dir)).unwrap();
        let mut restored = Queue::load(&path(&dir));
        assert_eq!(restored.next_job(), Some((id, Some(Engine::Surya), false)));
        assert_eq!(restored.take().unwrap().2, 3);
        restored.stop(id);
        assert!(!restored.has_preset());
    }

    #[test]
    fn scheduled_jobs_survive_restart_and_wait_for_their_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut q = Queue::default();
        q.schedule(
            "later",
            &[1],
            Schedule {
                at: u64::MAX,
                engine: Engine::Chandra,
            },
        );
        q.schedule(
            "ready",
            &[2],
            Schedule {
                at: 0,
                engine: Engine::Chandra,
            },
        );
        q.save(&path(&dir)).unwrap();
        let mut q = Queue::load(&path(&dir));
        assert!(q.take().is_none());
        q.model = Engine::Chandra.spec().model.into();
        assert_eq!(q.peek(3), vec![at("ready", 2)]);
        assert_eq!(q.take().unwrap().1, "ready");
        assert!(q.take().is_none());
    }

    #[test]
    fn add_merges_same_doc() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2, 3]);
        let b = q.add("b", &[1]);
        assert_ne!(a, b);
        let again = q.add("a", &[3, 4, 4]);
        assert_eq!(again, a);
        assert_eq!(q.job_for("a"), Some(a));
        let info = q.info();
        assert_eq!(info.len(), 2);
        assert_eq!(info[0].total, 4);
        assert_eq!(info[0].doc_id, "a");
        assert!(info[0].running);
    }

    #[test]
    fn focus_moves_page_and_job_first() {
        let mut q = Queue::default();
        q.add("a", &[1, 2, 3]);
        let b = q.add("b", &[1, 2, 3]);
        q.focus(b, 3);
        assert_eq!(q.peek(3), vec![at("b", 3), at("b", 1), at("b", 2)]);
        assert_eq!(q.take(), Some((b, "b".to_string(), 3)));
        // A page that isn't pending changes nothing.
        let a = q.job_for("a").unwrap();
        q.focus(a, 99);
        assert_eq!(q.info()[0].id, b);
    }

    #[test]
    fn take_marks_in_flight_and_skips_them_on_add() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2]);
        assert_eq!(q.take(), Some((a, "a".to_string(), 1)));
        q.add("a", &[1, 2, 3]);
        assert_eq!(q.info()[0].total, 3);
        assert_eq!(q.peek(10), vec![at("a", 2), at("a", 3)]);
        q.finish(a, 1, Ok(()));
        q.add("a", &[1]);
        assert_eq!(q.info()[0].total, 3);
        assert_eq!(q.info()[0].done, 1);
    }

    #[test]
    fn finish_counts_failures_and_complete_jobs_go_on_next_take() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2]);
        q.take();
        q.take();
        q.finish(a, 1, Ok(()));
        q.finish(a, 2, Err("boom".to_string()));
        let info = q.info();
        assert_eq!(
            (info[0].done, info[0].failed, info[0].running),
            (1, 1, false)
        );
        assert_eq!(q.take(), None);
        assert!(q.info().is_empty());
    }

    #[test]
    fn a_failed_page_can_be_added_again() {
        let mut q = Queue::default();
        let a = q.add("a", &[1]);
        q.take();
        q.finish(a, 1, Err("boom".to_string()));
        q.add("a", &[1]);
        let info = q.info();
        assert_eq!(
            (info[0].total, info[0].failed, info[0].running),
            (1, 0, true)
        );
    }

    #[test]
    fn requeue_puts_the_page_back_first() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2]);
        q.take();
        q.requeue(a, 1);
        assert_eq!(q.take(), Some((a, "a".to_string(), 1)));
    }

    #[test]
    fn stop_returns_in_flight() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2, 3]);
        q.take();
        q.take();
        assert_eq!(q.stop(a), vec![1, 2]);
        assert!(q.info().is_empty());
        assert_eq!(q.job_for("a"), None);
        assert_eq!(q.stop(a), Vec::<u32>::new());
    }

    #[test]
    fn remove_doc_drops_its_job_only() {
        let mut q = Queue::default();
        q.add("a", &[1]);
        let b = q.add("b", &[1]);
        q.remove_doc("a");
        assert_eq!(q.job_for("a"), None);
        assert_eq!(q.job_for("b"), Some(b));
        assert_eq!(q.info().len(), 1);
    }

    #[test]
    fn jobs_survive_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let p = path(&dir);
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2, 3, 4]);
        let b = q.add("b", &[5]);
        q.take();
        q.take();
        q.finish(a, 1, Ok(()));
        q.save(&p).unwrap();
        // No temp file is left behind.
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["jobs.json"]);

        let mut loaded = Queue::load(&p);
        assert_eq!(loaded.job_for("a"), Some(a));
        assert_eq!(loaded.job_for("b"), Some(b));
        // Page 1 was done; page 2 was in flight and is pending again, ahead of 3 and 4.
        assert_eq!(
            loaded.peek(10),
            vec![at("a", 2), at("a", 3), at("a", 4), at("b", 5)]
        );
        assert!(loaded.info().iter().all(|j| j.done == 0));
        // Numbering continues above the highest id.
        assert!(loaded.add("c", &[1]) > b);
    }

    #[test]
    fn failed_pages_are_not_resumed_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let p = path(&dir);
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2]);
        q.take();
        q.take();
        q.finish(a, 1, Err("boom".to_string()));
        q.save(&p).unwrap();
        let loaded = Queue::load(&p);
        // Page 2 was in flight and comes back; page 1 failed and does not.
        assert_eq!(loaded.peek(10), vec![at("a", 2)]);
        assert_eq!(loaded.info()[0].failed, 0);

        // A job whose only pages failed is not saved at all.
        let mut q = Queue::default();
        let b = q.add("b", &[1]);
        q.take();
        q.finish(b, 1, Err("boom".to_string()));
        q.save(&p).unwrap();
        assert!(Queue::load(&p).info().is_empty());
    }

    #[test]
    fn ids_continue_after_a_job_that_was_complete() {
        let dir = tempfile::tempdir().unwrap();
        let p = path(&dir);
        let mut q = Queue::default();
        q.add("a", &[1]);
        let b = q.add("b", &[1]);
        q.take();
        q.take();
        q.finish(b, 1, Ok(()));
        q.save(&p).unwrap();
        let mut loaded = Queue::load(&p);
        assert!(loaded.add("c", &[1]) > b);
    }

    #[test]
    fn corrupt_file_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let p = path(&dir);
        assert!(Queue::load(&p).info().is_empty());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{ not json").unwrap();
        assert!(Queue::load(&p).info().is_empty());
    }

    #[test]
    fn pages_lists_one_jobs_pages_by_state() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2, 3, 4]);
        q.take();
        q.take();
        q.finish(a, 1, Ok(()));
        q.take();
        q.finish(a, 3, Err("bad".into()));
        let p = q.pages(a).unwrap();
        assert_eq!(p.doc, "a");
        assert_eq!(p.done, [1]);
        assert_eq!(p.running, [2]);
        assert_eq!(p.pending, [4]);
        assert_eq!(p.failed, [3]);
        assert_eq!(q.pages(a + 1), None);
    }

    #[test]
    fn fail_pending_fails_every_waiting_page() {
        let mut q = Queue::default();
        let a = q.add("a", &[1, 2, 3]);
        let b = q.add("b", &[1]);
        q.take();
        assert_eq!(q.fail_pending(a), [2, 3]);
        let p = q.pages(a).unwrap();
        assert_eq!(p.failed, [2, 3]);
        assert_eq!(p.running, [1]);
        assert!(p.pending.is_empty());
        assert_eq!(q.pages(b).unwrap().pending, [1]);
        assert!(q.fail_pending(99).is_empty());
    }
}
