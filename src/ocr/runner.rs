//! The OCR jobs, run in the background and owned by the server (not a tab).
//!
//! A runner task takes pages off the queue, at most the engine's pages in
//! flight at a time, and for each one: looks up the page's key; serves it from
//! the cache if it was done before (no network); otherwise renders it (renders
//! of the next few pages are prepared ahead), waits for the server to be warm,
//! streams the model's answer to the document's subscribers, post-processes
//! it, caches it and saves `jobs.json`. Browser tabs attach to a document
//! and detach again without affecting its job; a subscriber that has gone
//! away (its stream closed) is simply dropped.
//!
//! The server scales to zero, and Modal stops a starting container whose
//! request is dropped. A shared `GET /health` stays alive across page stops.
//! Only the initial Modal Chandra page can overlap it. A page lost to
//! the network waits again behind a fresh warm-up (up to `TRIES` times), so a
//! dropped connection or a Mac asleep doesn't fail the rest of the job. A
//! refused key or a wrong address pauses every job until the next connect or
//! Run; other failures fail only their page.
//!
//! A page Chandra read that has display equations is then read by Xiaomi too,
//! if that is connected, and takes its equations (see `maths`). The page is
//! shown before that, and stays as it is if the second reading fails.
//!
//! Jobs are kept by doc id; `Docs` says where each one's PDF is.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use parking_lot::Mutex;
use tokio::runtime::Handle;
use tokio::sync::{Notify, OnceCell, Semaphore, watch};
use tokio_util::sync::CancellationToken;

use super::cache::{Cache, CachedPage, Fixes, Meta};
use super::client::{Client, ClientError};
use super::config::Connection;
use super::indent::Layout;
use super::misread::{self, Evidence};
use super::pdf::{KeysIndex, Pdf, png};
use super::queue::{JobInfo, Queue};
use super::{
    AGAIN_TEMPERATURE, FIGURES, MAX_SIDE, OcrEvent, OcrPage, OcrStatus, datalab, maths, post,
    settings_hash, unlimited, xiaomi,
};
use crate::docs::{Docs, valid_id};
use crate::engine::Engine;
use crate::error::{ApiError, ApiResult, blocking};
use crate::files::in_lanes;

/// Tokens are sent to a subscriber at most this often.
const TOKEN_BATCH: Duration = Duration::from_millis(30);
/// Pages from which a Chandra run is spread over several GPUs: about three
/// minutes on one, at the 12 dense pages a minute it reads.
pub(crate) const CHANDRA_PARALLEL_THRESHOLD: usize = 40;
pub(crate) const CHANDRA_WORKERS: usize = 4;
/// Pages in flight for each GPU (`target_inputs` in cloud/modal_chandra.py).
const CHANDRA_PER_WORKER: usize = 16;
/// Pages ahead whose renders are prepared.
const PREFETCH: usize = 8;
/// After this long without hearing from the server (asleep included), it is
/// warmed again before pages are sent. Kept under Modal's idle stop
/// (`scaledown_window` in cloud/modal_*.py).
const STAYS_WARM: Duration = Duration::from_secs(20);
/// How often an idle runner looks again unprompted.
const POLL: Duration = Duration::from_secs(1);
/// Tries a page gets, in one session, when the network keeps losing it.
const TRIES: u32 = 3;
/// Pages of the cache each thread reads, at least, when a document's are listed.
const CACHE_READS_PER_LANE: usize = 32;
/// Pages of a PDF looked at, at most, to tell how it sets code.
const LAYOUT_PAGES: usize = 80;
/// How long pages wait for the server that reads equations to start...
const EQUATIONS_START: Duration = Duration::from_secs(300);
/// ...and for it to read one page.
const EQUATIONS_READ: Duration = Duration::from_secs(180);
/// How long pages do without it after it couldn't be reached.
const EQUATIONS_REST: Duration = Duration::from_secs(300);

/// Where the OCR files live.
pub struct OcrPaths {
    /// The saved queue, `<data>/jobs.json`.
    pub jobs: PathBuf,
    pub connections: PathBuf,
    /// The connection file of the model that reads equations a second time;
    /// None: they stay as the page's own model read them.
    pub equations: Option<PathBuf>,
    /// The page cache, `<cache>/pages`.
    pub pages: PathBuf,
    /// The page-keys index, `<cache>/keys`.
    pub keys: PathBuf,
    pub pdfium: PathBuf,
}

type MakeClient = dyn Fn(Connection) -> Client + Send + Sync;
type Sender = Box<dyn Fn(OcrEvent) -> bool + Send + Sync>;
/// One page's render, shared by whoever needs it first.
type Render = Arc<OnceCell<Arc<Vec<u8>>>>;
/// A warm-up's result, once it has one.
type Warmed = watch::Receiver<Option<Result<(), ClientError>>>;

/// A document's cached pages: page number, key and cached page.
pub type CachedPages = Vec<(u32, Arc<str>, Arc<CachedPage>)>;

/// A document's events, from `Ocr::subscribe`; detaches when dropped.
pub struct Subscription {
    events: tokio::sync::mpsc::UnboundedReceiver<OcrEvent>,
    sub: u32,
    inner: Arc<Inner>,
}

impl Subscription {
    /// The next event, or None once the server has dropped the subscriber.
    pub async fn next(&mut self) -> Option<OcrEvent> {
        self.events.recv().await
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.inner.detach(self.sub);
    }
}

/// The server's OCR: jobs, the connection and the subscribers.
pub struct Ocr {
    inner: Arc<Inner>,
}

/// What is known of a document's code.
struct Code {
    layout: Layout,
    /// Which characters its pages have shown can be trusted.
    seen: Mutex<Evidence>,
}

struct Inner {
    paths: OcrPaths,
    docs: Arc<Docs>,
    rt: Handle,
    make_client: Box<MakeClient>,
    cache: Cache,
    keys: KeysIndex,
    pdf: OnceLock<Result<Arc<Pdf>, String>>,
    state: Mutex<State>,
    /// Lock order: `state` before `subs`, never the other way round.
    subs: Mutex<Subs>,
    flush_queued: AtomicBool,
    /// Numbers the subscribers.
    next_sub: AtomicU32,
    renders: Mutex<VecDeque<(String, Render)>>,
    /// Serialize cache misses for identical pages, including across documents.
    reads: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    equations: tokio::sync::Mutex<Option<EquationsServer>>,
    /// Second readings under way at most.
    equation_reads: Semaphore,
    /// How recent documents set their code (a document's PDF never changes).
    layouts: Mutex<VecDeque<(String, Arc<Code>)>>,
    /// The pages read back from the cache, per document (see `PagesCache`).
    page_cache: Mutex<PagesCache>,
    /// When the server last answered, by the wall clock (which, unlike
    /// `Instant`, keeps counting while the Mac sleeps).
    heard: Mutex<Option<SystemTime>>,
    first_warm_ms: OnceLock<u64>,
    wake: Notify,
    /// Wakes the single background prefetch worker.
    prefetch_wake: Notify,
    /// Wakes the debounced `jobs.json` saver.
    save_wake: Notify,
    /// Cancelled when the server stops (or `Ocr` is dropped): stops everything.
    alive: CancellationToken,
    /// Pages in flight at most: the engine's.
    limit: AtomicUsize,
}

/// Why no pages are being sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pause {
    /// The key was refused or the address is wrong: only a connect or a Run
    /// clears it (a key-less health check can't tell).
    Config,
    /// The server couldn't be reached: a warm-up that succeeds clears it too.
    Server,
}

/// Give a reader waiting for text a bounded head start over bulk uploads.
/// Late arrivals share the original upload time and never restart the clock.
struct BookStart {
    first: (u32, u32),
    deadline: OnceLock<tokio::time::Instant>,
    uploading: CancellationToken,
    began: OnceLock<tokio::time::Instant>,
    released: CancellationToken,
}

impl BookStart {
    fn new(first: (u32, u32)) -> Self {
        Self {
            first,
            deadline: OnceLock::new(),
            uploading: CancellationToken::new(),
            began: OnceLock::new(),
            released: CancellationToken::new(),
        }
    }

    async fn before_upload(&self, page: u32) {
        if page == self.first.1 {
            self.began.get_or_init(tokio::time::Instant::now);
            self.uploading.cancel();
            return;
        }
        let fallback = *self
            .deadline
            .get_or_init(|| tokio::time::Instant::now() + Duration::from_secs(4));
        tokio::select! {
            () = self.released.cancelled() => {}
            () = tokio::time::sleep_until(fallback) => {}
            () = async {
                self.uploading.cancelled().await;
                if let Some(began) = self.began.get() {
                    tokio::time::sleep_until(*began + Duration::from_millis(600)).await;
                }
            } => {}
        }
    }
}

/// The server that reads equations a second time.
struct EquationsServer {
    conn: Connection,
    client: Client,
    /// When it last answered.
    heard: Option<SystemTime>,
    /// When it last couldn't be reached.
    failed: Option<SystemTime>,
}

struct PresetClient {
    client: Client,
    warm: OnceCell<Result<(), ClientError>>,
}

struct State {
    presets: HashMap<u32, Arc<PresetClient>>,
    book_start: Option<Arc<BookStart>>,
    queue: Queue,
    /// The model pages are read and cached with: the engine's.
    model: String,
    conn: Option<(Connection, Client)>,
    /// Bumped on every connect, so work for the old server is ignored.
    epoch: u64,
    /// Each page being worked on, and how to cancel it.
    in_flight: HashMap<(u32, u32), CancellationToken>,
    /// Those of them that are read, and having their equations checked: they
    /// leave the page's own model free.
    checking: HashSet<(u32, u32)>,
    /// Why each failed page failed.
    failures: HashMap<(u32, u32), String>,
    /// Network losses of each page this session.
    tries: HashMap<(u32, u32), u32>,
    /// Pages (document and number) to read again: not served from the cache,
    /// read with some sampling, and cached over the earlier reading.
    again: HashSet<(String, u32)>,
    pause: Option<Pause>,
    /// What went wrong with the server, shown as `Unreachable`.
    problem: Option<String>,
    /// The warm-up running, and how to stop it.
    warming: Option<(Warmed, CancellationToken)>,
    shut: bool,
}

impl State {
    // Modal queues the first upload while the GPU wakes. Keep the shared
    // health request alive for followers, even if the first page is stopped.
    fn can_overlap_warmup(&self, task: &Task) -> bool {
        let key = (task.job, task.page);
        task.model == datalab::CHANDRA_MODEL
            && self
                .book_start
                .as_ref()
                .is_some_and(|start| start.first == key)
            && !self.tries.contains_key(&key)
            && task.client.is_modal()
    }

    fn status(&self) -> OcrStatus {
        if self.conn.is_none() {
            OcrStatus::NotConnected
        } else if self.warming.is_some() {
            OcrStatus::Warming
        } else if let Some(message) = &self.problem {
            OcrStatus::Unreachable {
                message: message.clone(),
                refused: self.pause == Some(Pause::Config),
            }
        } else {
            OcrStatus::Connected
        }
    }

    /// Read through `conn` from now on: work for the old connection (a
    /// warm-up, pages in flight) is cancelled and waits again.
    fn replace(&mut self, conn: Option<(Connection, Client)>) {
        self.conn = conn;
        self.epoch += 1;
        if let Some((_, cancel)) = self.warming.take() {
            cancel.cancel();
        }
        for cancel in self.in_flight.values() {
            cancel.cancel();
        }
        self.tries.clear();
        self.unpause();
    }

    fn pause(&mut self, why: Pause, message: String) {
        // A config problem outranks a server one.
        if self.pause != Some(Pause::Config) {
            self.pause = Some(why);
        }
        self.problem = Some(message);
    }

    fn unpause(&mut self) {
        self.pause = None;
        self.problem = None;
    }
}

#[derive(Default)]
struct Subs {
    list: HashMap<u32, Sub>,
    /// The text so far of each running page, for a tab that attaches late.
    partial: HashMap<(u32, u32), String>,
}

struct Sub {
    doc: String,
    send: Sender,
    /// Tokens not sent yet, by page.
    buf: Vec<(u32, String)>,
}

impl Sub {
    /// Send the buffered tokens. False if the subscriber has gone.
    fn flush(&mut self) -> bool {
        for (page, text) in std::mem::take(&mut self.buf) {
            if !(self.send)(OcrEvent::Tokens { page, text }) {
                return false;
            }
        }
        true
    }

    fn push(&mut self, page: u32, text: &str) {
        match self.buf.last_mut() {
            Some((p, t)) if *p == page => t.push_str(text),
            _ => self.buf.push((page, text.to_string())),
        }
    }
}

/// How many documents' cached pages (not only their numbers) are kept in
/// memory at most.
const CACHED_DOCS: usize = 4;

/// What is cached of each document, read from disk on the first look and
/// kept current as pages finish. Opening a book means reading two small files
/// per page; doing that again on every open, tab reload and save is avoidable
/// work that grows with the book.
#[derive(Default)]
struct PagesCache {
    docs: HashMap<String, DocIndex>,
}

impl PagesCache {
    /// `doc`'s entry, if it was read under `settings` (another model has its
    /// own pages, so a mismatch means the entry is stale).
    fn get(&self, doc: &str, settings: &str) -> Option<&DocIndex> {
        self.docs.get(doc).filter(|d| d.settings == settings)
    }

    fn get_mut(&mut self, doc: &str, settings: &str) -> Option<&mut DocIndex> {
        self.docs.get_mut(doc).filter(|d| d.settings == settings)
    }

    /// `doc`'s entry under `settings`, made empty if there is none (or only
    /// a stale one).
    fn entry(&mut self, doc: &str, settings: &str) -> &mut DocIndex {
        let fresh = || DocIndex {
            settings: settings.to_string(),
            done: BTreeSet::new(),
            flags: BTreeMap::new(),
            pages: None,
        };
        let entry = self.docs.entry(doc.to_string()).or_insert_with(fresh);
        if entry.settings != settings {
            *entry = fresh();
        }
        entry
    }
}

type CachedPageMap = BTreeMap<u32, (Arc<str>, Arc<CachedPage>)>;

/// One document's cached pages under one settings hash.
#[derive(Default)]
struct DocIndex {
    settings: String,
    /// The numbers of its cached pages.
    done: BTreeSet<u32>,
    /// Truncation flags read on demand, retained when page bodies are evicted.
    flags: BTreeMap<u32, bool>,
    /// The cached pages themselves, once read (for `CACHED_DOCS` documents
    /// at most).
    pages: Option<CachedPageMap>,
}

/// A page handed to a worker.
struct Task {
    preset: Option<Arc<PresetClient>>,
    job: u32,
    doc: String,
    page: u32,
    model: String,
    client: Client,
    /// The connection it was taken under.
    epoch: u64,
    cancel: CancellationToken,
    /// Read again: past the cache, and over it.
    again: bool,
}

/// How a page went.
enum Outcome {
    Done(OcrPage),
    /// This page failed; the rest of the job carries on.
    Failed(String),
    /// The network lost it: it waits again, behind a warm-up.
    Lost(String),
    /// Not done, nothing wrong with it: it waits again.
    Cancelled,
    /// The document's PDF is gone.
    Missing,
    /// The PDF can't be read: the whole job fails.
    BadPdf(String),
    /// Every job pauses: the key was refused or the address is wrong
    /// (`Config`), or the server can't be reached (`Server`).
    Refused(Pause, String),
}

impl Ocr {
    /// Nothing is read until an engine is chosen (`use_connection`). Builds the page cache, which
    /// clears its staging folder, so make only one per process. Must be
    /// called inside a tokio runtime, which its background work then runs on.
    pub fn new(
        paths: OcrPaths,
        docs: Arc<Docs>,
        make_client: impl Fn(Connection) -> Client + Send + Sync + 'static,
    ) -> Ocr {
        let mut queue = Queue::load(&paths.jobs);
        // A job saved under something that isn't a doc id can't be placed.
        for job in queue.info() {
            if !valid_id(&job.doc_id) {
                queue.remove_doc(&job.doc_id);
            }
        }
        let rt = Handle::current();
        let inner = Arc::new(Inner {
            cache: Cache::new(paths.pages.clone()),
            keys: KeysIndex::new(paths.keys.clone()),
            state: Mutex::new(State {
                book_start: None,
                presets: HashMap::new(),
                queue,
                model: String::new(),
                conn: None,
                epoch: 0,
                in_flight: HashMap::new(),
                checking: HashSet::new(),
                failures: HashMap::new(),
                again: HashSet::new(),
                tries: HashMap::new(),
                pause: None,
                problem: None,
                warming: None,
                shut: false,
            }),
            paths,
            docs,
            rt: rt.clone(),
            make_client: Box::new(make_client),
            pdf: OnceLock::new(),
            subs: Mutex::new(Subs::default()),
            flush_queued: AtomicBool::new(false),
            next_sub: AtomicU32::new(1),
            renders: Mutex::new(VecDeque::new()),
            reads: Mutex::default(),
            equations: tokio::sync::Mutex::default(),
            equation_reads: Semaphore::new(Engine::Xiaomi.spec().in_flight),
            layouts: Mutex::default(),
            page_cache: Mutex::new(PagesCache::default()),
            heard: Mutex::new(None),
            first_warm_ms: OnceLock::new(),
            wake: Notify::new(),
            prefetch_wake: Notify::new(),
            save_wake: Notify::new(),
            alive: CancellationToken::new(),
            limit: AtomicUsize::new(1),
        });
        rt.spawn(run(inner.clone()));
        rt.spawn(prefetch_loop(inner.clone()));
        rt.spawn(save_loop(inner.clone()));
        Ocr { inner }
    }

    #[cfg(test)]
    pub(crate) fn set_limit(&self, n: usize) {
        self.inner.limit.store(n, Ordering::SeqCst);
        self.inner.wake.notify_one();
    }

    pub fn benchmark_stats(&self) -> (u64, u32) {
        let st = self.inner.state.lock();
        (
            *self.inner.first_warm_ms.get().unwrap_or(&0),
            st.conn.as_ref().map_or(0, |(_, client)| client.retries()),
        )
    }

    pub fn status(&self) -> OcrStatus {
        self.inner.state.lock().status()
    }

    /// The settings hash pages are cached under now (it depends on the model).
    pub fn settings(&self) -> String {
        settings_hash(&self.inner.state.lock().model)
    }

    /// Check the server of `conn` takes its key (its model list), then read
    /// `model`'s pages through it, `in_flight` at a time. On a cold server
    /// this can take minutes. Work for the old connection is cancelled; the
    /// pages wait again.
    pub async fn connect(&self, model: &str, conn: Connection, in_flight: usize) -> ApiResult<()> {
        let inner = &self.inner;
        let client = (inner.make_client)(conn.clone());
        // Not `health`: that keeps trying for minutes, where a mistyped
        // address should fail at once. A cold server's 303s are followed.
        client.check().await.map_err(|e| match e {
            ClientError::Unauthorized => ApiError::Unauthorized,
            e => ApiError::Unreachable(e.to_string()),
        })?;
        inner.limit.store(in_flight, Ordering::SeqCst);
        {
            let mut st = inner.state.lock();
            model.clone_into(&mut st.model);
            model.clone_into(&mut st.queue.model);
            st.replace(Some((conn, client)));
        }
        // It just answered.
        inner.heard();
        inner.wake.notify_one();
        Ok(())
    }

    /// Read `model`'s pages through `conn` from now on (none: not connected),
    /// `in_flight` at a time, without checking it; it is warmed up before
    /// pages are sent. Nothing changes but the limit when it is in use
    /// already.
    pub fn use_connection(&self, model: String, conn: Option<Connection>, in_flight: usize) {
        let inner = &self.inner;
        inner.limit.store(in_flight, Ordering::SeqCst);
        {
            let mut st = inner.state.lock();
            if st.model != model || st.conn.as_ref().map(|(c, _)| c) != conn.as_ref() {
                st.queue.model = model.clone();
                st.model = model;
                st.replace(conn.map(|c| (c.clone(), (inner.make_client)(c))));
                *inner.heard.lock() = None;
            }
        }
        inner.wake.notify_one();
    }

    pub(crate) fn converting(&self) -> bool {
        self.inner.state.lock().queue.has_preset()
    }

    pub fn schedules(&self) -> Vec<(String, super::queue::Schedule)> {
        self.inner.state.lock().queue.schedules()
    }

    pub fn batch(
        &self,
        work: Vec<(String, Vec<u32>)>,
        schedule: super::queue::Schedule,
    ) -> ApiResult<usize> {
        let mut st = self.inner.state.lock();
        if st.model != schedule.engine.spec().model || st.conn.is_none() {
            return Err(ApiError::Invalid(
                "Select and connect the batch model first".into(),
            ));
        }
        if work
            .iter()
            .any(|(id, _)| st.queue.info().iter().any(|j| j.doc_id == *id && j.running))
        {
            return Err(ApiError::Invalid(
                "A selected document is already queued".into(),
            ));
        }
        let mut count = 0;
        for (doc, pages) in work {
            if pages.is_empty() {
                continue;
            }
            count += pages.len();
            let id = st.queue.schedule(&doc, &pages, schedule);
            if pages.len() >= CHANDRA_PARALLEL_THRESHOLD {
                st.queue.allow_parallel_workers(id);
            }
        }
        if count > 0 {
            st.unpause();
            self.inner.save(&st);
            self.inner.wake.notify_one();
        }
        Ok(count)
    }

    /// Ask for `pages` (1-based) of the document `doc`. Returns the job's id.
    /// A page that failed before is tried again, and a paused queue goes
    /// again. With `again`, each of `pages` that is cached is read again:
    /// sampled at `AGAIN_TEMPERATURE`, so it can come out differently, and
    /// the new reading replaces the cached one, which stays until then.
    pub fn start(&self, doc: &str, pages: &[u32], again: bool) -> ApiResult<u32> {
        self.enqueue(doc, pages, again, None)
    }

    pub(crate) fn start_preset(
        &self,
        doc: &str,
        pages: &[u32],
        engine: Engine,
        conn: Connection,
    ) -> ApiResult<u32> {
        self.enqueue(doc, pages, false, Some((engine, conn)))
    }

    fn enqueue(
        &self,
        doc: &str,
        pages: &[u32],
        again: bool,
        preset: Option<(Engine, Connection)>,
    ) -> ApiResult<u32> {
        self.inner.docs.file(doc)?;
        // Before taking the lock: this can read the PDF.
        let large = pages.len() >= CHANDRA_PARALLEL_THRESHOLD
            && preset.as_ref().map_or_else(
                || self.inner.state.lock().model == datalab::CHANDRA_MODEL,
                |(e, _)| *e == Engine::Chandra,
            );
        let cached = if let Some((engine, _)) = &preset {
            if large {
                self.with_index(doc, &settings_hash(engine.spec().model), |entry| {
                    entry.done.clone()
                })
            } else {
                BTreeSet::new()
            }
        } else if again || large {
            self.cached_pages(doc)
        } else {
            BTreeSet::new()
        };
        let mut st = self.inner.state.lock();
        if st.conn.is_none() {
            return Err(ApiError::NotConnected);
        }
        if st.queue.preset(doc).is_some() || st.queue.schedules().iter().any(|(id, _)| id == doc) {
            return Err(ApiError::Invalid(
                "Stop this document’s batch before starting another run".into(),
            ));
        }
        let read_again = pages.iter().filter(|p| again && cached.contains(p));
        st.again.extend(read_again.map(|&p| (doc.to_string(), p)));
        let id = st.queue.add(doc, pages);
        st.queue.set_preset(id, preset.as_ref().map(|p| p.0));
        if let Some((engine, conn)) = preset
            && engine.spec().model != st.model
        {
            st.presets.insert(
                id,
                Arc::new(PresetClient {
                    client: (self.inner.make_client)(conn),
                    warm: OnceCell::new(),
                }),
            );
        }
        let page_set: std::collections::HashSet<u32> = pages.iter().copied().collect();
        if large
            && (again && page_set.len() >= CHANDRA_PARALLEL_THRESHOLD
                || page_set.iter().filter(|p| !cached.contains(p)).count()
                    >= CHANDRA_PARALLEL_THRESHOLD)
        {
            st.queue.allow_parallel_workers(id);
        }
        let retried = |&(job, page): &(u32, u32)| job != id || !page_set.contains(&page);
        st.failures.retain(|k, _| retried(k));
        st.tries.retain(|k, _| retried(k));
        st.unpause();
        self.inner.save(&st);
        drop(st);
        self.inner.wake.notify_one();
        Ok(id)
    }

    /// `doc`'s events, until the subscription is dropped: first where every
    /// page stands, then what happens, across later runs too.
    pub fn subscribe(&self, doc: &str) -> Subscription {
        let (tx, events) = tokio::sync::mpsc::unbounded_channel();
        let sub = self.inner.next_sub.fetch_add(1, Ordering::Relaxed);
        self.attach(doc, sub, move |e| tx.send(e).is_ok());
        Subscription {
            events,
            sub,
            inner: self.inner.clone(),
        }
    }

    /// Send `doc`'s events to `send` (which says false once the subscriber
    /// has gone): first where every page stands (`State`: `done` is every
    /// page in the cache or finished by the job, the rest is the job's), then
    /// what happens, across later runs too. With no job running nothing more
    /// comes until the next Run. `sub` is what `detach` takes.
    fn attach(&self, doc: &str, sub: u32, send: impl Fn(OcrEvent) -> bool + Send + Sync + 'static) {
        // Before taking the locks: this can read the PDF.
        let mut done = self.cached_pages(doc);
        let st = self.inner.state.lock();
        let mut subs = self.inner.subs.lock();
        let pages = st
            .queue
            .job_for(doc)
            .and_then(|j| Some((j, st.queue.pages(j)?)));
        let (job, pending, running, failed) = match &pages {
            Some((job, p)) => {
                done.extend(&p.done);
                let failed = p
                    .failed
                    .iter()
                    .filter(|f| !done.contains(f))
                    .map(|&f| {
                        let why = st.failures.get(&(*job, f)).cloned();
                        (f, why.unwrap_or_else(|| "failed".into()))
                    })
                    .collect();
                (Some(*job), &p.pending[..], &p.running[..], failed)
            }
            None => (None, &[][..], &[][..], Vec::new()),
        };
        let done: Vec<u32> = if pending.is_empty() && running.is_empty() {
            done.into_iter().collect()
        } else {
            let active: std::collections::HashSet<u32> =
                pending.iter().chain(running.iter()).copied().collect();
            done.into_iter().filter(|p| !active.contains(p)).collect()
        };
        let total = done.len() + pending.len() + running.len() + failed.len();
        if !send(state_event(total, &done, pending, running, failed)) {
            return;
        }
        let keep = |subs: &mut Subs, send| {
            subs.list.insert(
                sub,
                Sub {
                    doc: doc.to_string(),
                    send: Box::new(send),
                    buf: Vec::new(),
                },
            );
        };
        let Some(job) = job.filter(|_| !pending.is_empty() || !running.is_empty()) else {
            // Nothing is happening: no job, or one with nothing left to do.
            keep(&mut subs, send);
            return;
        };
        if st.warming.is_some() && !send(OcrEvent::Warming) {
            return;
        }
        for &page in running {
            if let Some(text) = subs.partial.get(&(job, page)).filter(|t| !t.is_empty())
                && !send(OcrEvent::Tokens {
                    page,
                    text: text.clone(),
                })
            {
                return;
            }
        }
        keep(&mut subs, send);
    }

    pub fn job(&self, doc: &str) -> Option<JobInfo> {
        let st = self.inner.state.lock();
        let id = st.queue.job_for(doc)?;
        st.queue.info().into_iter().find(|j| j.id == id)
    }

    /// The reader is looking at `page` of `doc`: do it next.
    pub fn focus(&self, doc: &str, page: u32, preview: bool) {
        let mut st = self.inner.state.lock();
        if let Some(job) = st.queue.job_for(doc) {
            if let Some(start) = &st.book_start
                && start.first.0 == job
                && (preview || start.first.1 != page)
            {
                start.released.cancel();
            }
            st.queue.focus(job, page);
            drop(st);
            self.inner.wake.notify_one();
        }
    }

    /// Drop the job, cancelling its pages in flight (unless already
    /// answered: those are kept, as they are paid for).
    fn stop(&self, job: u32) {
        let doc = {
            let mut st = self.inner.state.lock();
            let doc = st.queue.pages(job).map(|p| p.doc);
            if let Some(doc) = &doc {
                st.again.retain(|(d, _)| d != doc);
            }
            st.presets.remove(&job);
            for page in st.queue.stop(job) {
                if let Some(cancel) = st.in_flight.get(&(job, page)) {
                    cancel.cancel();
                }
            }
            st.failures.retain(|&(j, _), _| j != job);
            st.tries.retain(|&(j, _), _| j != job);
            self.inner.save(&st);
            doc
        };
        if let Some(doc) = doc {
            self.inner.emit(&doc, &OcrEvent::Finished);
        }
    }

    pub fn stop_doc(&self, doc: &str) {
        let job = self.inner.state.lock().queue.job_for(doc);
        if let Some(job) = job {
            self.stop(job);
        }
    }

    /// The pages of `doc` already in the cache. Never touches the network.
    pub fn pages(&self, doc: &str) -> ApiResult<Vec<OcrPage>> {
        let settings = self.settings();
        let keys = self.keys(doc)?;
        Ok(self
            .inner
            .cached(doc, &keys, &settings)
            .into_iter()
            .map(|(page, key, hit)| page_of(page, &key, &settings, (*hit).clone()))
            .collect())
    }

    pub fn pages_in(&self, doc: &str, from: u32, to: u32) -> ApiResult<Vec<OcrPage>> {
        let settings = self.settings();
        Ok(self
            .cached_range(doc, from, to, &settings)?
            .into_iter()
            .map(|(n, key, hit)| page_of(n, &key, &settings, Arc::unwrap_or_clone(hit)))
            .collect())
    }

    /// Page `page` of `doc`, if it is in the cache. Never touches the network.
    pub fn page(&self, doc: &str, page: u32) -> ApiResult<Option<OcrPage>> {
        let keys = self.keys(doc)?;
        let Some(key) = page
            .checked_sub(1)
            .and_then(|i| keys.get(usize::try_from(i).ok()?))
        else {
            return Ok(None);
        };
        let settings = self.settings();
        Ok(self
            .inner
            .cache
            .get(key, &settings)
            .map(|hit| page_of(page, key, &settings, self.inner.measured(doc, page, hit))))
    }

    pub(crate) fn for_export(
        &self,
        doc: &str,
        from: u32,
        to: u32,
        choices: &BTreeMap<u32, crate::engine::Engine>,
    ) -> ApiResult<CachedPages> {
        if choices.range(from..=to).next().is_some() {
            return self.selected(doc, from, to, choices);
        }
        let settings = self.settings();
        let keys = self.keys(doc)?;
        let slice = keys
            .get((from - 1) as usize..to as usize)
            .ok_or_else(|| ApiError::Invalid("Invalid range".into()))?;
        let verified = {
            let index = self.inner.page_cache.lock();
            let entry = index.get(doc, &settings);
            if let Some(pages) = entry.and_then(|d| d.pages.as_ref()) {
                return Ok(pages
                    .range(from..=to)
                    .map(|(&n, (key, hit))| (n, key.clone(), hit.clone()))
                    .collect());
            }
            entry.is_some_and(|d| d.flags.range(from..=to).count() == slice.len())
        };
        Ok(in_lanes(slice, 16, |i, key| {
            let hit = if verified {
                self.inner.cache.export(key, &settings)
            } else {
                self.inner.cache.get(key, &settings)
            }?;
            let page = from + i as u32;
            let hit = self.inner.measured(doc, page, hit);
            Some((page, Arc::from(key.as_str()), Arc::new(hit)))
        }))
    }

    pub fn cached_range(
        &self,
        doc: &str,
        from: u32,
        to: u32,
        settings: &str,
    ) -> ApiResult<CachedPages> {
        let keys = self.keys(doc)?;
        let start = from.saturating_sub(1) as usize;
        let Some(slice) = keys
            .get(start..to as usize)
            .filter(|_| from > 0 && from <= to)
        else {
            return Err(ApiError::Invalid("invalid page range".into()));
        };
        if let Some(pages) = self
            .inner
            .page_cache
            .lock()
            .get(doc, settings)
            .and_then(|d| d.pages.as_ref())
        {
            return Ok(pages
                .range(from..=to)
                .map(|(&n, (key, hit))| (n, key.clone(), hit.clone()))
                .collect());
        }
        Ok(in_lanes(slice, CACHE_READS_PER_LANE, |i, key| {
            let page = from + u32::try_from(i).ok()?;
            let hit = self.inner.cache.get(key, settings)?;
            let hit = self.inner.measured(doc, page, hit);
            Some((page, Arc::from(key.as_str()), Arc::new(hit)))
        }))
    }

    pub(crate) async fn alternative(
        &self,
        doc: &str,
        page: u32,
        engine: crate::engine::Engine,
        connection: Option<Connection>,
        region: Option<[u32; 4]>,
    ) -> ApiResult<OcrPage> {
        let inner = self.inner.clone();
        let file = inner.docs.file(doc)?;
        let key = inner
            .key(&file, page)
            .await?
            .ok_or_else(|| ApiError::Invalid("Invalid page".into()))?;
        let model = engine.spec().model;
        let settings = match region {
            Some([x, y, r, b]) if x < r && y < b && r <= 1000 && b <= 1000 => {
                settings_hash(&format!("{model}/crop/{x}/{y}/{r}/{b}"))
            }
            Some(_) => return Err(ApiError::Invalid("Invalid selection".into())),
            None => settings_hash(model),
        };
        let lock = {
            let mut reads = inner.reads.lock();
            reads.retain(|_, lock| Arc::strong_count(lock) > 1);
            reads.entry(key.clone()).or_default().clone()
        };
        let _guard = lock.lock_owned().await;
        if let Some(mut hit) = inner.cache.get(&key, &settings) {
            if region.is_none() {
                let (inner, doc) = (inner.clone(), doc.to_string());
                hit = blocking(move || Ok(inner.measured(&doc, page, hit))).await?;
            }
            return Ok(page_of(page, &key, &settings, hit));
        }
        let client = (inner.make_client)(connection.ok_or(ApiError::NotConnected)?);
        let mut input = inner.render(&key, &file, page).await?;
        if let Some([x, y, r, b]) = region {
            input = blocking(move || {
                let img = image::load_from_memory(&input)
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
                let (w, h) = (img.width(), img.height());
                let (left, top) = (x * w / 1000, y * h / 1000);
                let crop = img.crop_imm(
                    left,
                    top,
                    (r * w).div_ceil(1000) - left,
                    (b * h).div_ceil(1000) - top,
                );
                Ok(Arc::new(png(&crop.into_rgb8())))
            })
            .await?;
        }
        let cancel = inner.alive.child_token();
        client
            .health(&cancel)
            .await
            .map_err(|e| ApiError::Unreachable(e.to_string()))?;
        let mut raw = String::new();
        let finish = client
            .ocr_into(&input, model, &mut raw, &mut |_| {}, &cancel)
            .await
            .map_err(|e| ApiError::Unreachable(e.to_string()))?;
        let doc = doc.to_string();
        blocking(move || {
            let (p, meta) = process_output(model, raw, &input, finish)?;
            let mut hit = inner.cache.put(&key, &settings, &p.md, &meta, &p.figures)?;
            if region.is_none() {
                hit = inner.measured(&doc, page, hit);
                inner.page_added(&doc, &settings, page, &key, &hit);
            }
            Ok(page_of(page, &key, &settings, hit))
        })
        .await
    }

    pub(crate) fn selected(
        &self,
        doc: &str,
        from: u32,
        to: u32,
        choices: &BTreeMap<u32, crate::engine::Engine>,
    ) -> ApiResult<CachedPages> {
        let keys = self.keys(doc)?;
        if from == 0 || to < from || to as usize > keys.len() {
            return Err(ApiError::Invalid("invalid page range".into()));
        }
        let base = self.settings();
        Ok(in_lanes(
            &keys[from as usize - 1..to as usize],
            CACHE_READS_PER_LANE,
            |i, key| {
                let page = from + u32::try_from(i).ok()?;
                let model = choices.get(&page).map(|e| settings_hash(e.spec().model));
                let hit = self
                    .inner
                    .cache
                    .get(key, model.as_deref().unwrap_or(&base))?;
                let hit = self.inner.measured(doc, page, hit);
                Some((page, Arc::from(key.as_str()), Arc::new(hit)))
            },
        ))
    }

    pub(crate) fn chosen_flags(
        &self,
        doc: &str,
        choices: &BTreeMap<u32, crate::engine::Engine>,
    ) -> ApiResult<Vec<(u32, bool)>> {
        let keys = self.keys(doc)?;
        let selected: Vec<_> = choices.iter().collect();
        Ok(in_lanes(
            &selected,
            CACHE_READS_PER_LANE,
            |_, &(&n, engine)| {
                let key = keys.get(n.checked_sub(1)? as usize)?;
                Some((
                    n,
                    self.inner
                        .cache
                        .truncated(key, &settings_hash(engine.spec().model))?,
                ))
            },
        ))
    }

    pub fn page_flags(&self, doc: &str) -> ApiResult<Vec<(u32, bool)>> {
        let settings = self.settings();
        let keys = self.keys(doc)?;
        let missing: Vec<_> = self.with_index(doc, &settings, |entry| {
            entry
                .done
                .iter()
                .copied()
                .filter(|n| !entry.flags.contains_key(n))
                .collect()
        });
        let flags = in_lanes(&missing, CACHE_READS_PER_LANE, |_, &n| {
            let key = keys.get(n.checked_sub(1)? as usize)?;
            Some((n, self.inner.cache.truncated(key, &settings)?))
        });
        let mut index = self.inner.page_cache.lock();
        let Some(entry) = index.get_mut(doc, &settings) else {
            return Err(ApiError::Invalid(
                "engine changed while reading pages".into(),
            ));
        };
        for (n, flag) in flags {
            entry.flags.entry(n).or_insert(flag);
        }
        Ok(entry.flags.iter().map(|(&n, &flag)| (n, flag)).collect())
    }

    /// `doc`'s page keys, in page order.
    pub(crate) fn keys(&self, doc: &str) -> ApiResult<Arc<Vec<String>>> {
        let file = self.inner.docs.file(doc)?;
        self.inner.keys.get_or_compute(&file)
    }

    pub(crate) fn storage(
        &self,
        live: &HashSet<String>,
        clear: bool,
    ) -> ApiResult<super::cache::Storage> {
        let storage = self.inner.cache.storage(live, clear)?;
        if clear {
            self.inner.page_cache.lock().docs.clear();
            self.inner.renders.lock().clear();
        }
        Ok(storage)
    }

    /// How many of `doc`'s pages are cached (0 if its PDF can't be read).
    pub fn done(&self, doc: &str) -> u32 {
        u32::try_from(self.with_index(doc, &self.settings(), |entry| entry.done.len()))
            .unwrap_or(u32::MAX)
    }

    /// How many of `doc`'s pages are saved under `engine`.
    pub fn done_for(&self, doc: &str, engine: crate::engine::Engine) -> u32 {
        let settings = settings_hash(engine.spec().model);
        u32::try_from(self.with_index(doc, &settings, |entry| entry.done.len())).unwrap_or(u32::MAX)
    }

    /// The numbers of `doc`'s pages that are cached (none if its PDF can't
    /// be read). Memory answers if it can; otherwise the disk is read once
    /// outside the lock and `page_added` keeps the memoized set current.
    fn cached_pages(&self, doc: &str) -> BTreeSet<u32> {
        self.with_index(doc, &self.settings(), |entry| entry.done.clone())
    }

    fn with_index<T>(&self, doc: &str, settings: &str, read: impl FnOnce(&DocIndex) -> T) -> T {
        if let Some(entry) = self.inner.page_cache.lock().get(doc, settings) {
            return read(entry);
        }
        let Ok(keys) = self.keys(doc) else {
            return read(&DocIndex::default());
        };
        let done: BTreeSet<u32> = in_lanes(&keys, CACHE_READS_PER_LANE, |i, key| {
            u32::try_from(i + 1)
                .ok()
                .filter(|_| self.inner.cache.has(key, settings))
        })
        .into_iter()
        .collect();
        let mut index = self.inner.page_cache.lock();
        let entry = index.entry(doc, settings);
        entry.done.extend(done);
        read(entry)
    }

    /// Start the server warming, so a cold start runs while the reader looks
    /// over a new document instead of after Run (at once if it answered lately).
    pub fn prewarm(&self) {
        let _ = self.inner.begin_warm();
    }

    /// The page count of the PDF `file`, which also works out (and keeps)
    /// its page keys. `bytes` are the upload's own, so the file isn't read
    /// back. An error if it isn't a PDF that can be read.
    pub fn page_count(&self, file: &Path, bytes: &[u8]) -> ApiResult<u32> {
        let keys = self.inner.keys.get_or_compute_bytes(file, bytes)?;
        Ok(u32::try_from(keys.len()).unwrap_or(u32::MAX))
    }

    pub fn figure(&self, key: &str, settings: &str, name: &str) -> Option<PathBuf> {
        self.inner.cache.figure_path(key, settings, name)
    }

    /// The server is stopping: cancel the pages in flight (they wait again)
    /// and save `jobs.json`.
    pub fn shutdown(&self) {
        let mut st = self.inner.state.lock();
        st.shut = true;
        let mut in_flight: Vec<_> = st.in_flight.drain().collect();
        // Each goes back to the front, so the last page first: they come
        // back in page order.
        in_flight.sort_unstable_by_key(|&((job, page), _)| std::cmp::Reverse((job, page)));
        for ((job, page), cancel) in in_flight {
            cancel.cancel();
            st.queue.requeue(job, page);
        }
        if let Err(e) = st.queue.save(&self.inner.paths.jobs) {
            crate::log!("can't save the OCR jobs: {e}");
        }
        drop(st);
        self.inner.alive.cancel();
    }
}

impl Drop for Ocr {
    fn drop(&mut self) {
        self.inner.alive.cancel();
    }
}

/// Take pages and start them while there is room, until the server stops.
async fn run(inner: Arc<Inner>) {
    loop {
        if inner.alive.is_cancelled() {
            return;
        }
        if let Some(task) = inner.try_take() {
            let worker = inner.clone();
            inner.rt.spawn(async move { worker.page(task).await });
            continue;
        }
        tokio::select! {
            () = inner.alive.cancelled() => return,
            () = inner.wake.notified() => {}
            () = tokio::time::sleep(POLL) => {}
        }
    }
}

impl Inner {
    fn detach(&self, sub: u32) {
        let st = self.state.lock();
        let mut subs = self.subs.lock();
        if let Some(removed) = subs.list.remove(&sub)
            && let Some(start) = &st.book_start
            && st.queue.job_for(&removed.doc) == Some(start.first.0)
            && !subs.list.values().any(|s| s.doc == removed.doc)
        {
            start.released.cancel();
        }
    }

    /// The next page, if one may start now.
    fn try_take(self: &Arc<Self>) -> Option<Task> {
        let mut st = self.state.lock();
        let (next, engine, parallel) = st.queue.next_job()?;
        let model = engine.map_or_else(|| st.model.clone(), |e| e.spec().model.to_owned());
        let mut limit = engine.map_or_else(
            || self.limit.load(Ordering::SeqCst),
            |e| e.spec().dispatch_limit(),
        );
        if model == datalab::CHANDRA_MODEL {
            limit = limit.min(CHANDRA_PER_WORKER) * if parallel { CHANDRA_WORKERS } else { 1 };
        }
        let reading = st.in_flight.len().saturating_sub(st.checking.len());
        if st.shut || st.pause.is_some() || reading >= limit {
            return None;
        }
        let (_, client) = st.conn.clone()?;
        let (job, doc, page) = st.queue.take_from(next)?;
        let preset = if let Some(engine) = engine
            && model != st.model
        {
            if let std::collections::hash_map::Entry::Vacant(entry) = st.presets.entry(job) {
                // Restored jobs persist only the model name, never credentials.
                let Some(conn) =
                    super::config::load(&self.paths.connections.join(engine.spec().file))
                else {
                    st.queue.requeue(job, page);
                    st.pause(Pause::Config, "Reconnect the conversion model".into());
                    return None;
                };
                entry.insert(Arc::new(PresetClient {
                    client: (self.make_client)(conn),
                    warm: OnceCell::new(),
                }));
            }
            st.presets.get(&job).cloned()
        } else {
            None
        };
        let client = preset.as_ref().map_or(client, |p| p.client.clone());
        if reading == 0 && (limit > 16 || model == datalab::CHANDRA_MODEL) {
            let start = BookStart::new((job, page));
            if !self.subs.lock().list.values().any(|s| s.doc == doc) {
                start.released.cancel();
            }
            st.book_start = Some(Arc::new(start));
        }
        let cancel = self.alive.child_token();
        st.in_flight.insert((job, page), cancel.clone());
        let epoch = st.epoch;
        let again = st.again.contains(&(doc.clone(), page));
        drop(st);
        self.prefetch_wake.notify_one();
        Some(Task {
            preset,
            job,
            doc,
            page,
            model,
            client: if again {
                client.with_temperature(AGAIN_TEMPERATURE)
            } else {
                client
            },
            epoch,
            cancel,
            again,
        })
    }

    async fn page(self: Arc<Self>, task: Task) {
        let outcome = self.work(&task).await;
        self.settle(&task, outcome);
    }

    /// Do one page. Cancelling stops it only until the model has answered:
    /// an answer is paid for, so it is always kept.
    async fn work(self: &Arc<Self>, t: &Task) -> Outcome {
        let file = match self.docs.file(&t.doc) {
            Ok(file) => file,
            Err(_) => return Outcome::Missing,
        };
        let key = match until(&t.cancel, self.key(&file, t.page)).await {
            None => return Outcome::Cancelled,
            Some(Ok(Some(key))) => key,
            Some(Ok(None)) => return Outcome::Failed(format!("the PDF has no page {}", t.page)),
            Some(Err(ApiError::NotFound(_))) => return Outcome::Missing,
            Some(Err(e)) => return Outcome::BadPdf(e.to_string()),
        };
        let settings = settings_hash(&t.model);
        // Keep the guard through the cache write. If the owner fails or is
        // cancelled, the next waiter can perform the read itself.
        let _read = if t.again {
            None
        } else {
            let lock = {
                let mut reads = self.reads.lock();
                reads.retain(|_, lock| Arc::strong_count(lock) > 1);
                reads.entry(key.clone()).or_default().clone()
            };
            let Some(guard) = until(&t.cancel, lock.lock_owned()).await else {
                return Outcome::Cancelled;
            };
            if let Some(hit) = self.cache.get(&key, &settings) {
                let (inner, doc, page) = (self.clone(), t.doc.clone(), t.page);
                let hit = match blocking(move || Ok(inner.measured(&doc, page, hit))).await {
                    Ok(hit) => hit,
                    Err(e) => return Outcome::Failed(e.to_string()),
                };
                if self
                    .page_cache
                    .lock()
                    .get(&t.doc, &settings)
                    .is_some_and(|entry| !entry.done.contains(&t.page))
                {
                    self.page_added(&t.doc, &settings, t.page, &key, &hit);
                }
                if let Some(engine) = crate::engine::Engine::from_settings(&settings) {
                    self.docs.record_model(&t.doc, engine);
                }
                return self.with_equations(t, &file, &key, &settings, hit).await;
            }
            Some(guard)
        };
        // Only now: a page served from the cache would flash empty.
        self.emit(&t.doc, &OcrEvent::Started { page: t.page });
        // Overlap the first render with a shared cold start, only on a cache miss.
        let warming = if t.preset.is_none() {
            self.begin_warm()
        } else {
            None
        };
        let render = self.render(&key, &file, t.page);
        let warm = async {
            if let Some(p) = &t.preset {
                p.warm
                    .get_or_init(|| p.client.health(&self.alive))
                    .await
                    .clone()
            } else {
                Self::ensure_warm(warming.filter(|_| !self.state.lock().can_overlap_warmup(t)))
                    .await
            }
        };
        let Some((rendered, warmed)) = until(&t.cancel, async { tokio::join!(render, warm) }).await
        else {
            return Outcome::Cancelled;
        };
        let png = match rendered {
            Ok(png) => png,
            Err(ApiError::NotFound(_)) => return Outcome::Missing,
            Err(e) => return Outcome::Failed(e.to_string()),
        };
        match warmed {
            Ok(()) => {}
            Err(ClientError::Cancelled) => return Outcome::Cancelled,
            Err(e) if t.preset.is_some() => return Outcome::Failed(e.to_string()),
            Err(e) if e.is_refusal() => {
                return Outcome::Refused(Pause::Config, e.to_string());
            }
            Err(e) => return Outcome::Refused(Pause::Server, e.to_string()),
        }

        let opening = self.state.lock().book_start.clone();
        if let Some(start) = &opening
            && start.first.0 == t.job
            && until(&t.cancel, start.before_upload(t.page))
                .await
                .is_none()
        {
            return Outcome::Cancelled;
        }

        let mut leader = opening
            .filter(|start| start.first == (t.job, t.page) && !start.released.is_cancelled());
        if t.model != datalab::CHANDRA_MODEL
            && let Some(start) = leader.take()
        {
            start.released.cancel();
        }
        let mut opening_bytes = if leader.is_some() { 512usize } else { 0 };
        let mut raw = String::new();
        let mut on_token = |text: &str| {
            if let Some(start) = &leader {
                start.released.cancel();
                leader = None;
            }
            if t.preset.is_none() {
                self.heard();
            }
            self.tokens(t.job, &t.doc, t.page, text, opening_bytes > 0);
            opening_bytes = opening_bytes.saturating_sub(text.len());
        };
        let finish = match t
            .client
            .ocr_into(&png, &t.model, &mut raw, &mut on_token, &t.cancel)
            .await
        {
            Ok(finish) => finish,
            Err(ClientError::Cancelled) => return Outcome::Cancelled,
            Err(e) if t.preset.is_some() => return Outcome::Failed(e.to_string()),
            Err(e) if e.is_refusal() => return Outcome::Refused(Pause::Config, e.to_string()),
            Err(e) if e.is_loss() => return Outcome::Lost(e.to_string()),
            Err(e) => return Outcome::Failed(e.to_string()),
        };
        if t.preset.is_none() {
            self.heard();
        }

        // From here on the page is kept even if its job is stopped: the
        // cache has it, so it is never sent (and paid for) again.
        let inner = self.clone();
        let (k, s) = (key.clone(), settings.clone());
        let model = t.model.clone();
        let over = t.again;
        let (doc, page) = (t.doc.clone(), t.page);
        let stored = blocking(move || {
            let (p, meta) = process_output(&model, raw, &png, finish)?;
            let put = if over { Cache::put_over } else { Cache::put };
            put(&inner.cache, &k, &s, &p.md, &meta, &p.figures)
                .map(|hit| inner.measured(&doc, page, hit))
                .map_err(|e| ApiError::Io(format!("can't cache the page: {e}")))
        })
        .await;
        match stored {
            Ok(cached) => {
                self.page_added(&t.doc, &settings, t.page, &key, &cached);
                if let Some(engine) = crate::engine::Engine::from_settings(&settings) {
                    self.docs.record_model(&t.doc, engine);
                }
                self.with_equations(t, &file, &key, &settings, cached).await
            }
            Err(e) => Outcome::Failed(e.to_string()),
        }
    }

    /// `hit`, the page just read, once its equations are checked against a
    /// second reading. That never fails the page: at worst it is done as it
    /// is. Cancelled, the page waits again if its job goes on, and is then
    /// served from the cache and checked.
    async fn with_equations(
        self: &Arc<Self>,
        t: &Task,
        file: &Path,
        key: &str,
        settings: &str,
        hit: CachedPage,
    ) -> Outcome {
        let done = |hit| Outcome::Done(page_of(t.page, key, settings, hit));
        let conn = self
            .paths
            .equations
            .as_deref()
            .filter(|_| t.model == datalab::CHANDRA_MODEL && maths::has_equations(&hit.md))
            .filter(|_| !self.cache.equations_checked(key, settings))
            .and_then(super::config::load);
        let Some(conn) = conn else {
            return done(hit);
        };
        {
            let mut st = self.state.lock();
            st.again.remove(&(t.doc.clone(), t.page));
            // Not if the server is stopping, which has let go of the page.
            if st.in_flight.contains_key(&(t.job, t.page)) {
                st.checking.insert((t.job, t.page));
            }
        }
        self.wake.notify_one();
        let page = page_of(t.page, key, settings, hit.clone());
        self.emit(&t.doc, &OcrEvent::PageDone { page });
        let other = match until(&t.cancel, self.second_reading(conn, t, file, key)).await {
            None => return Outcome::Cancelled,
            Some(Ok(md)) => md,
            Some(Err(e)) => {
                crate::log!("page {}: its equations weren't checked: {e}", t.page);
                return done(hit);
            }
        };
        let inner = self.clone();
        let (k, s) = (key.to_string(), settings.to_string());
        let (doc, page, md) = (t.doc.clone(), t.page, hit.md.clone());
        let taken = blocking(move || {
            let lines = maths::swaps(&md, &other);
            let hit = inner.cache.take_equations(&k, &s, lines)?;
            Ok(inner.measured(&doc, page, hit))
        })
        .await;
        match taken {
            Ok(hit) => {
                self.page_added(&t.doc, settings, t.page, key, &hit);
                done(hit)
            }
            Err(e) => {
                crate::log!("page {}: can't keep its equations: {e}", t.page);
                done(hit)
            }
        }
    }

    /// The page as Xiaomi reads it, from the cache if it has before.
    async fn second_reading(
        self: &Arc<Self>,
        conn: Connection,
        t: &Task,
        file: &Path,
        key: &str,
    ) -> ApiResult<String> {
        let settings = settings_hash(xiaomi::MODEL);
        if let Some(hit) = self.cache.get(key, &settings) {
            return Ok(hit.md);
        }
        let _turn = self
            .equation_reads
            .acquire()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let unreachable = |e: String| ApiError::Unreachable(e);
        let mut tries = 0;
        let (raw, png, finish) = loop {
            tries += 1;
            let client = self.equations_client(&conn).await?;
            let png = self.render(key, file, t.page).await?;
            let mut raw = String::new();
            let read = tokio::time::timeout(
                EQUATIONS_READ,
                client.ocr_into(&png, xiaomi::MODEL, &mut raw, &mut |_| {}, &t.cancel),
            )
            .await;
            let why = match read {
                // A page with equations has text: a server that says
                // otherwise is still loading its model.
                Ok(Ok(finish)) if !raw.trim().is_empty() => break (raw, png, finish),
                Ok(Ok(_)) => "the answer was empty".to_string(),
                Ok(Err(e)) => e.to_string(),
                Err(_) => "it took too long".to_string(),
            };
            if let Some(server) = self.equations.lock().await.as_mut() {
                server.heard = None;
            }
            if tries == 2 {
                return Err(unreachable(why));
            }
        };
        if let Some(server) = self.equations.lock().await.as_mut() {
            server.heard = Some(SystemTime::now());
        }
        let inner = self.clone();
        let (key, doc, page) = (key.to_string(), t.doc.clone(), t.page);
        blocking(move || {
            let (p, meta) = process_output(xiaomi::MODEL, raw, &png, finish)?;
            let hit = inner.cache.put(&key, &settings, &p.md, &meta, &p.figures)?;
            let hit = inner.measured(&doc, page, hit);
            inner.page_added(&doc, &settings, page, &key, &hit);
            Ok(hit.md)
        })
        .await
    }

    /// The client of the server that reads equations, once that is up. Pages
    /// wait here together while it starts, and all do without it for a while
    /// if it doesn't.
    async fn equations_client(&self, conn: &Connection) -> ApiResult<Client> {
        let lately = |at: Option<SystemTime>, within| {
            at.and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|ago| ago < within)
        };
        let mut server = self.equations.lock().await;
        if server.as_ref().is_some_and(|s| s.conn != *conn) {
            *server = None;
        }
        let server = server.get_or_insert_with(|| EquationsServer {
            conn: conn.clone(),
            client: (self.make_client)(conn.clone()),
            heard: None,
            failed: None,
        });
        if lately(server.failed, EQUATIONS_REST) {
            return Err(ApiError::Unreachable("its server can't be reached".into()));
        }
        if !lately(server.heard, STAYS_WARM) {
            // One page being stopped doesn't end the wait for the others.
            let up = tokio::time::timeout(EQUATIONS_START, server.client.health(&self.alive)).await;
            let why = match up {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(_) => Some("its server didn't start in time".to_string()),
            };
            if let Some(why) = why {
                server.failed = Some(SystemTime::now());
                return Err(ApiError::Unreachable(why));
            }
            server.heard = Some(SystemTime::now());
            server.failed = None;
        }
        Ok(server.client.clone())
    }

    /// Record how a page went, tell its subscribers and save the queue.
    fn settle(&self, t: &Task, outcome: Outcome) {
        let (job, page) = (t.job, t.page);
        let mut events = Vec::new();
        let mut save = true;
        {
            let mut st = self.state.lock();
            st.in_flight.remove(&(job, page));
            st.checking.remove(&(job, page));
            if let Some(start) = st.book_start.take_if(|s| s.first == (job, page)) {
                start.released.cancel();
            }
            // Trouble from a connection since replaced says nothing now: the
            // page simply waits again.
            let outcome = match outcome {
                Outcome::Done(_) => outcome,
                _ if t.epoch != st.epoch => Outcome::Cancelled,
                Outcome::Lost(message) => {
                    // The server may have gone cold, or the network away:
                    // the next pages wait for a warm-up, which waits for both.
                    *self.heard.lock() = None;
                    let tries = st.tries.entry((job, page)).or_insert(0);
                    *tries += 1;
                    let attempts = *tries;
                    if attempts < TRIES
                        && let Some((_, client)) = &st.conn
                    {
                        client.record_retry();
                    }
                    if attempts >= TRIES {
                        Outcome::Failed(message)
                    } else {
                        Outcome::Cancelled
                    }
                }
                other => other,
            };
            match outcome {
                Outcome::Done(p) => {
                    st.queue.finish(job, page, Ok(()));
                    st.tries.remove(&(job, page));
                    st.again.remove(&(t.doc.clone(), page));
                    events.push(OcrEvent::PageDone { page: p });
                }
                Outcome::Failed(message) => {
                    st.queue.finish(job, page, Err(message.clone()));
                    st.tries.remove(&(job, page));
                    st.again.remove(&(t.doc.clone(), page));
                    st.failures.insert((job, page), message.clone());
                    events.push(OcrEvent::PageFailed { page, message });
                }
                Outcome::Cancelled | Outcome::Lost(_) => {
                    st.queue.requeue(job, page);
                    save = false;
                }
                Outcome::Missing => {
                    // Unless the job was stopped meanwhile.
                    if st.queue.pages(job).is_some() {
                        for (_, cancel) in st.in_flight.iter().filter(|((j, _), _)| *j == job) {
                            cancel.cancel();
                        }
                        st.queue.remove_doc(&t.doc);
                        st.failures.retain(|&(j, _), _| j != job);
                        events.push(OcrEvent::Finished);
                    }
                }
                Outcome::BadPdf(message) => {
                    st.queue.finish(job, page, Err(message.clone()));
                    let rest = st.queue.fail_pending(job);
                    for p in std::iter::once(page).chain(rest) {
                        st.failures.insert((job, p), message.clone());
                        events.push(OcrEvent::PageFailed {
                            page: p,
                            message: message.clone(),
                        });
                    }
                }
                Outcome::Refused(why, message) => {
                    // The page isn't at fault: it waits again, and so does
                    // everything else until the server is fixed.
                    st.queue.requeue(job, page);
                    st.pause(why, message.clone());
                    for cancel in st.in_flight.values() {
                        cancel.cancel();
                    }
                    events.push(OcrEvent::PageFailed { page, message });
                }
            }
            let idle = st
                .queue
                .pages(job)
                .is_some_and(|p| p.pending.is_empty() && p.running.is_empty());
            if idle {
                st.presets.remove(&job);
                events.push(OcrEvent::Finished);
            }
            if save {
                self.save(&st);
            }
        }
        self.subs.lock().partial.remove(&(job, page));
        for event in &events {
            self.emit(&t.doc, event);
        }
        self.wake.notify_one();
    }

    // ---- the server ----

    /// Wait until the server is warm (at once if it answered lately).
    async fn ensure_warm(warming: Option<Warmed>) -> Result<(), ClientError> {
        let Some(mut warmed) = warming else {
            return Ok(());
        };
        let result = warmed.wait_for(Option::is_some).await;
        match result {
            Ok(r) => r.clone().unwrap_or(Ok(())),
            Err(_) => Err(ClientError::Cancelled),
        }
    }

    /// Start a warm-up unless one is running or the server answered lately.
    /// Gives the warm-up to wait for, or None if there is nothing to wait for.
    fn begin_warm(self: &Arc<Self>) -> Option<Warmed> {
        let mut st = self.state.lock();
        let (_, client) = st.conn.as_ref()?;
        if let Some((warmed, _)) = &st.warming {
            return Some(warmed.clone());
        }
        if self.heard_lately() {
            return None;
        }
        let client = client.clone();
        let epoch = st.epoch;
        let cancel = self.alive.child_token();
        let (tx, rx) = watch::channel(None);
        st.warming = Some((rx.clone(), cancel.clone()));
        drop(st);
        self.broadcast(&OcrEvent::Warming);
        let inner = self.clone();
        self.rt.spawn(async move {
            let started = std::time::Instant::now();
            let r = client.health(&cancel).await;
            if r.is_ok() {
                inner
                    .first_warm_ms
                    .get_or_init(|| started.elapsed().as_millis() as u64);
            }
            if r.is_ok() && std::env::var_os("ASTER_BENCH_TRACE").is_some() {
                crate::log!("benchmark warm {}", started.elapsed().as_millis());
            }
            inner.warmed(epoch, &r);
            let _ = tx.send(Some(r));
        });
        Some(rx)
    }

    /// A warm-up of the connection `epoch` ended.
    fn warmed(&self, epoch: u64, r: &Result<(), ClientError>) {
        {
            let mut st = self.state.lock();
            if st.epoch != epoch {
                return;
            }
            st.warming = None;
            match r {
                Ok(()) => {
                    if st.pause == Some(Pause::Server) {
                        st.unpause();
                    }
                }
                Err(ClientError::Cancelled) => {}
                Err(e) if e.is_refusal() => st.pause(Pause::Config, e.to_string()),
                Err(e) => st.pause(Pause::Server, e.to_string()),
            }
        }
        if r.is_ok() {
            self.heard();
        }
        self.wake.notify_one();
    }

    fn heard(&self) {
        *self.heard.lock() = Some(SystemTime::now());
    }

    fn heard_lately(&self) -> bool {
        self.heard
            .lock()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|ago| ago < STAYS_WARM)
    }

    // ---- pages and renders ----

    /// The key of `page` of `file` (None if it has no such page).
    async fn key(self: &Arc<Self>, file: &Path, page: u32) -> ApiResult<Option<String>> {
        let inner = self.clone();
        let file = file.to_path_buf();
        // Memoised: a `stat`, unless the file changed since.
        let keys = blocking(move || inner.keys.get_or_compute(&file)).await?;
        let at = page.checked_sub(1).and_then(|i| usize::try_from(i).ok());
        Ok(at.and_then(|i| keys.get(i).cloned()))
    }

    /// The PNG of `page` of `file`, whose key is `key`: ready if it was
    /// prefetched, else rendered now.
    async fn render(
        self: &Arc<Self>,
        key: &str,
        file: &Path,
        page: u32,
    ) -> ApiResult<Arc<Vec<u8>>> {
        let cell = self.render_cell(key);
        let inner = self.clone();
        let file = file.to_path_buf();
        let png = cell
            .get_or_try_init(|| async move {
                blocking(move || {
                    let image = inner.pdfium()?.render(&file, page, MAX_SIDE)?;
                    Ok(Arc::new(png(&image)))
                })
                .await
            })
            .await?;
        Ok(png.clone())
    }

    /// The render slot for `key`, made if needed; the oldest is dropped when
    /// there are too many.
    fn render_cell(&self, key: &str) -> Render {
        let mut renders = self.renders.lock();
        if let Some(at) = renders.iter().position(|(k, _)| k == key) {
            let entry = renders.remove(at).expect("position is in range");
            let cell = entry.1.clone();
            renders.push_back(entry);
            return cell;
        }
        let cell = Render::default();
        renders.push_back((key.to_string(), cell.clone()));
        // Those in flight and those prepared (PNGs of about 800 KB each), so
        // a prepared one isn't dropped before its turn.
        while renders.len() > self.limit.load(Ordering::SeqCst) + PREFETCH {
            renders.pop_front();
        }
        cell
    }

    /// Check whether `key` already has a render slot (in progress or ready).
    fn has_render(&self, key: &str) -> bool {
        self.renders.lock().iter().any(|(k, _)| k == key)
    }

    fn pdfium(&self) -> ApiResult<Arc<Pdf>> {
        self.pdf
            .get_or_init(|| {
                Pdf::bind(&self.paths.pdfium)
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })
            .clone()
            .map_err(ApiError::Internal)
    }

    /// `hit`, page `page` of `doc`, with its code indented and spelt as the PDF
    /// has it (see `indent` and `misread`). Measured once and kept beside the page; without pdfium
    /// or the PDF the page is as the model wrote it.
    fn measured(&self, doc: &str, page: u32, mut hit: CachedPage) -> CachedPage {
        if hit.unmeasured
            && let Ok(fixes) = self.fixes(doc, page, &hit.md)
        {
            self.cache.measured(&mut hit, fixes);
        }
        hit
    }

    fn fixes(&self, doc: &str, page: u32, md: &str) -> ApiResult<Fixes> {
        let file = self.docs.file(doc)?;
        let code = {
            let mut layouts = self.layouts.lock();
            match layouts.iter().find(|(id, _)| id == doc) {
                Some((_, code)) => code.clone(),
                None => {
                    let code = Arc::new(Code {
                        layout: self.pdfium()?.layout(&file, LAYOUT_PAGES)?,
                        seen: Mutex::default(),
                    });
                    if layouts.len() >= CACHED_DOCS {
                        layouts.pop_front();
                    }
                    layouts.push_back((doc.to_string(), code.clone()));
                    code
                }
            }
        };
        let layout = &code.layout;
        if !layout.has_code() {
            return Ok(Fixes::default());
        }
        // The page, then the two ahead of it.
        let pages: Vec<u32> = (page.saturating_sub(2).max(1)..=page).rev().collect();
        let text = self.pdfium()?.text(&file, &pages)?;
        Ok(match text.split_first() {
            Some((page, before)) => Fixes {
                lines: layout.corrections(md, page, before),
                text: misread::corrections(md, &layout.code_lines(page), &mut code.seen.lock()),
            },
            None => Fixes::default(),
        })
    }

    /// `doc`'s cached pages under `settings`: read from disk on the first
    /// call (outside `page_cache.lock()` so other documents aren't blocked)
    /// and then served from memory. Any pages added concurrently by
    /// `page_added` are preserved when merging.
    fn cached(&self, doc: &str, keys: &[String], settings: &str) -> CachedPages {
        if let Some(pages) = self
            .page_cache
            .lock()
            .get(doc, settings)
            .and_then(|d| d.pages.as_ref())
        {
            return pages
                .iter()
                .map(|(page, (key, hit))| (*page, key.clone(), hit.clone()))
                .collect();
        }
        // A book is hundreds of small files: read them on a few threads
        // without holding the page_cache mutex.
        let disk_pages: CachedPages = in_lanes(keys, CACHE_READS_PER_LANE, |i, key| {
            let page = u32::try_from(i + 1).ok()?;
            let hit = self.measured(doc, page, self.cache.get(key, settings)?);
            Some((page, Arc::<str>::from(key.as_str()), Arc::new(hit)))
        });
        let mut index = self.page_cache.lock();
        if let Some(pages) = index.get(doc, settings).and_then(|d| d.pages.as_ref()) {
            return pages
                .iter()
                .map(|(page, (key, hit))| (*page, Arc::clone(key), Arc::clone(hit)))
                .collect();
        }
        let held = index.docs.values().filter(|d| d.pages.is_some()).count();
        if held >= CACHED_DOCS {
            // Arbitrary eviction: this is a cache, not data. Page numbers
            // are small, so only the pages go.
            if let Some(old) = index.docs.values_mut().find(|d| d.pages.is_some()) {
                old.pages = None;
            }
        }
        let entry = index.entry(doc, settings);
        let mut map: BTreeMap<u32, (Arc<str>, Arc<CachedPage>)> = disk_pages
            .into_iter()
            .map(|(page, key, hit)| (page, (key, hit)))
            .collect();
        // If `page_added` ran while we were reading disk, re-check any page
        // present in `entry.done` that wasn't on disk yet.
        for &p in &entry.done {
            if !map.contains_key(&p)
                && let Some(key) = p.checked_sub(1).and_then(|i| keys.get(i as usize))
                && let Some(hit) = self.cache.get(key, settings)
            {
                let hit = self.measured(doc, p, hit);
                map.insert(p, (Arc::<str>::from(key.as_str()), Arc::new(hit)));
            }
        }
        entry.done.extend(map.keys().copied());
        entry
            .flags
            .extend(map.iter().map(|(&n, (_, hit))| (n, hit.meta.truncated)));
        let out: CachedPages = map
            .iter()
            .map(|(page, (key, hit))| (*page, Arc::clone(key), Arc::clone(hit)))
            .collect();
        entry.pages = Some(map);
        out
    }

    /// Add the page(s) just written to the cache to the in-memory index, if
    /// that document's pages are indexed already. Every page that shares
    /// `key` is cached by the write — identical pages share a key — so they
    /// are all added, not only the page that ran.
    fn page_added(&self, doc: &str, settings: &str, page: u32, key: &str, hit: &CachedPage) {
        if self.page_cache.lock().get(doc, settings).is_none() {
            return;
        }
        let sharing: Vec<u32> = self
            .docs
            .file(doc)
            .and_then(|file| self.keys.get_or_compute(&file))
            .map(|keys| {
                (1u32..)
                    .zip(keys.iter())
                    .filter(|(_, k)| *k == key)
                    .map(|(p, _)| p)
                    .collect()
            })
            .unwrap_or_else(|_| vec![page]);
        let mut index = self.page_cache.lock();
        let Some(entry) = index.get_mut(doc, settings) else {
            return;
        };
        if let Some(pages) = &mut entry.pages {
            let key_arc: Arc<str> = Arc::from(key);
            let hit_arc = Arc::new(hit.clone());
            for page in &sharing {
                pages.insert(*page, (Arc::clone(&key_arc), Arc::clone(&hit_arc)));
            }
        }
        entry
            .flags
            .extend(sharing.iter().map(|&n| (n, hit.meta.truncated)));
        entry.done.extend(sharing);
    }

    /// Queue an async debounced write of `jobs.json` (so page completions never
    /// block the state mutex or the async runtime).
    fn save(&self, st: &State) {
        if !st.shut {
            self.save_wake.notify_one();
        }
    }

    // ---- subscribers ----

    /// Stream the start of the visible Chandra page immediately. Keep
    /// all other pages batched, including when their tokens interleave.
    fn tokens(self: &Arc<Self>, job: u32, doc: &str, page: u32, text: &str, immediate: bool) {
        let mut subs = self.subs.lock();
        subs.partial.entry((job, page)).or_default().push_str(text);
        if immediate {
            let event = OcrEvent::Tokens {
                page,
                text: text.to_owned(),
            };
            subs.list
                .retain(|_, sub| sub.doc != doc || (sub.send)(event.clone()));
            return;
        }
        let mut any = false;
        for sub in subs.list.values_mut().filter(|s| s.doc == doc) {
            sub.push(page, text);
            any = true;
        }
        drop(subs);
        if any && !self.flush_queued.swap(true, Ordering::SeqCst) {
            let inner = self.clone();
            self.rt.spawn(async move {
                tokio::time::sleep(TOKEN_BATCH).await;
                inner.flush();
            });
        }
    }

    fn flush(&self) {
        self.flush_queued.store(false, Ordering::SeqCst);
        self.subs.lock().list.retain(|_, sub| sub.flush());
    }

    /// Send `event` to `doc`'s subscribers, after the tokens they are owed.
    fn emit(&self, doc: &str, event: &OcrEvent) {
        self.subs
            .lock()
            .list
            .retain(|_, sub| sub.doc != doc || (sub.flush() && (sub.send)(event.clone())));
    }

    fn broadcast(&self, event: &OcrEvent) {
        self.subs
            .lock()
            .list
            .retain(|_, sub| sub.flush() && (sub.send)(event.clone()));
    }
}

/// Single background prefetch worker: prepares renders for the next `PREFETCH`
/// queued pages without spawning overlapping tasks on every `try_take`.
async fn prefetch_loop(inner: Arc<Inner>) {
    loop {
        tokio::select! {
            biased;
            () = inner.alive.cancelled() => return,
            () = inner.prefetch_wake.notified() => {}
        }
        let (ahead, model) = {
            let st = inner.state.lock();
            if st.shut {
                return;
            }
            (st.queue.peek(PREFETCH), st.model.clone())
        };
        if ahead.is_empty() || model.is_empty() {
            continue;
        }
        let settings = settings_hash(&model);
        for (doc, page) in ahead {
            if inner.alive.is_cancelled() {
                return;
            }
            let Ok(file) = inner.docs.file(&doc) else {
                continue;
            };
            let Ok(Some(key)) = inner.key(&file, page).await else {
                continue;
            };
            if inner.has_render(&key) || inner.cache.has(&key, &settings) {
                continue;
            }
            let _ = inner.render(&key, &file, page).await;
        }
    }
}

/// Debounced background writer for `jobs.json`, running disk I/O off the async
/// runtime and outside `state.lock()`.
async fn save_loop(inner: Arc<Inner>) {
    const DEBOUNCE: Duration = Duration::from_millis(150);
    loop {
        tokio::select! {
            biased;
            () = inner.alive.cancelled() => return,
            () = inner.save_wake.notified() => {}
        }
        tokio::select! {
            biased;
            () = inner.alive.cancelled() => return,
            () = tokio::time::sleep(DEBOUNCE) => {}
        }
        let snapshot = {
            let st = inner.state.lock();
            if st.shut {
                return;
            }
            st.queue.snapshot()
        };
        let path = inner.paths.jobs.clone();
        if let Err(e) = blocking(move || {
            snapshot
                .write(&path)
                .map_err(|e| ApiError::Io(e.to_string()))
        })
        .await
        {
            crate::log!("can't save the OCR jobs: {e}");
        }
    }
}

/// `fut`'s result, or None if `cancel` fires first.
async fn until<T>(cancel: &CancellationToken, fut: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        r = fut => Some(r),
    }
}

fn process_output(
    model: &str,
    raw: String,
    png: &[u8],
    finish: super::client::Finish,
) -> ApiResult<(post::Processed, Meta)> {
    let is_datalab = datalab::is_datalab(model);
    let is_xiaomi = model == xiaomi::MODEL;
    let is_unlimited = model == unlimited::MODEL;
    let raw = if is_datalab {
        datalab::grounded(&raw)
    } else if is_xiaomi {
        xiaomi::convert_tables(raw.trim())
    } else if is_unlimited {
        unlimited::grounded(&raw)
    } else {
        raw
    };
    // Decoding the PNG is only needed to crop figures out of it: most
    // pages are text and skip a 10 MB decode.
    let image = if post::needs_image(&raw) {
        Some(
            image::load_from_memory(png)
                .map_err(|e| ApiError::Internal(format!("can't read the page image: {e}")))?
                .into_rgb8(),
        )
    } else {
        None
    };
    let p = post::process(&raw, image.as_ref(), finish.hit_max_tokens);
    let meta = Meta {
        ms: finish.ms,
        tokens: finish.tokens,
        truncated: p.truncated,
        boxes: p.boxes.clone(),
        model: Some(model.to_string()),
    };

    Ok((p, meta))
}

pub(crate) fn page_of(page: u32, key: &str, settings: &str, c: CachedPage) -> OcrPage {
    OcrPage {
        page,
        md: c.md,
        fig_base: format!("{FIGURES}/{key}/{settings}/"),
        ms: c.meta.ms,
        tokens: c.meta.tokens,
        truncated: c.meta.truncated,
        boxes: c.meta.boxes,
        edited: false,
        engine: crate::engine::Engine::from_settings(settings),
    }
}

fn state_event(
    total: usize,
    done: &[u32],
    pending: &[u32],
    running: &[u32],
    failed: Vec<(u32, String)>,
) -> OcrEvent {
    OcrEvent::State {
        total: u32::try_from(total).unwrap_or(u32::MAX),
        done: done.to_vec(),
        pending: pending.to_vec(),
        running: running.to_vec(),
        failed,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ocr::cache::{Cache, Meta};
    use crate::ocr::client::Timeouts;
    use crate::ocr::fake::{Fake, delta, finish, sse_head, status};
    use crate::ocr::pdf::page_keys;
    use std::io::Write;
    use std::net::TcpStream;
    use std::sync::Condvar;
    use std::sync::atomic::AtomicUsize;

    const MODEL: &str = "lightonai/LightOnOCR-3-4B";
    /// Pages in flight in these tests.
    const IN_FLIGHT: usize = 32;
    /// What the fake model answers for every page.
    pub(crate) const PAGE: &str = "![text](0,0,1000,100) Hello from the page\n";

    /// The runtime the tests' `Ocr`s run their background work on.
    pub(crate) fn rt() -> &'static tokio::runtime::Runtime {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap()
        })
    }

    fn manifest() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    pub(crate) fn fixture() -> PathBuf {
        manifest().join("cloud/fixtures/maths-3p.pdf")
    }

    /// Where the tests keep the PDFs, each `<id>.pdf`.
    pub(crate) fn docs(dir: &Path) -> PathBuf {
        dir.join("data/docs")
    }

    pub(crate) fn paths(dir: &Path) -> OcrPaths {
        OcrPaths {
            jobs: dir.join("data/jobs.json"),
            connections: dir.to_owned(),
            equations: Some(dir.join("xiaomi.json")),
            pages: dir.join("cache/pages"),
            keys: dir.join("cache/keys"),
            pdfium: manifest().join("resources/pdfium/libpdfium.dylib"),
        }
    }

    pub(crate) fn quick_client(c: Connection) -> Client {
        let t = Timeouts {
            connect: Duration::from_secs(5),
            first_token: Duration::from_secs(10),
            idle: Duration::from_secs(5),
        };
        Client::new(c, t)
    }

    /// The doc id made of one hex digit (`'a'` gives `aaaa…`, 16 of them).
    fn id(c: char) -> String {
        c.to_string().repeat(16)
    }

    /// A temp folder whose docs folder holds a copy of the fixture under the
    /// doc id of each letter.
    fn home(letters: &[char]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let folder = docs(dir.path());
        std::fs::create_dir_all(&folder).unwrap();
        for &c in letters {
            std::fs::copy(fixture(), folder.join(format!("{}.pdf", id(c)))).unwrap();
        }
        dir
    }

    fn make_with(dir: &Path, client: fn(Connection) -> Client) -> Ocr {
        let _in = rt().enter();
        let ocr = Ocr::new(paths(dir), Arc::new(Docs::new(docs(dir))), client);
        ocr.use_connection(MODEL.into(), None, IN_FLIGHT);
        ocr
    }

    /// `Ocr` over `dir`, not connected.
    pub(crate) fn make(dir: &Path) -> Ocr {
        make_with(dir, quick_client)
    }

    pub(crate) fn conn(url: &str) -> Connection {
        Connection {
            url: url.into(),
            key: "sk-test-key".into(),
        }
    }

    /// `Ocr` over `dir`, connected to `url`.
    fn open(dir: &Path, url: &str) -> Ocr {
        let ocr = make(dir);
        ocr.use_connection(MODEL.into(), Some(conn(url)), IN_FLIGHT);
        ocr
    }

    /// Holds requests until opened.
    #[derive(Clone, Default)]
    pub(crate) struct Gate(Arc<(std::sync::Mutex<bool>, Condvar)>);

    impl Gate {
        pub(crate) fn open(&self) {
            *self.0.0.lock().unwrap() = true;
            self.0.1.notify_all();
        }

        pub(crate) fn wait(&self) {
            let mut open = self.0.0.lock().unwrap();
            while !*open {
                open = self.0.1.wait(open).unwrap();
            }
        }
    }

    /// Stream `text` as a page's answer, a few characters per event, with
    /// `gap` between events.
    pub(crate) fn answer(s: &mut TcpStream, text: &str, piece: usize, gap: Duration) {
        sse_head(s);
        let chars: Vec<char> = text.chars().collect();
        for chunk in chars.chunks(piece) {
            let t: String = chunk.iter().collect();
            if s.write_all(delta(&t).as_bytes()).is_err() {
                return;
            }
            let _ = s.flush();
            std::thread::sleep(gap);
        }
        let _ = s.write_all(finish("stop").as_bytes());
        let _ = s.write_all(b"data: [DONE]\n\n");
    }

    /// A server that is up: GETs (health, models) answer 200, and page
    /// requests are handed to `page` with their number (from 0).
    pub(crate) fn server(page: impl Fn(usize, &mut TcpStream) + Send + Sync + 'static) -> Fake {
        let n = AtomicUsize::new(0);
        Fake::routed(move |_, seen, s| {
            if seen.head.starts_with("GET ") {
                status(s, "200 OK", "{\"data\":[]}");
            } else {
                page(n.fetch_add(1, Ordering::SeqCst), s);
            }
        })
    }

    /// A server answering every page with `PAGE` once `gate` opens.
    pub(crate) fn gated(gate: &Gate) -> Fake {
        let gate = gate.clone();
        server(move |_, s| {
            gate.wait();
            answer(s, PAGE, 4, Duration::ZERO);
        })
    }

    pub(crate) fn chats(fake: &Fake) -> usize {
        fake.requests()
            .iter()
            .filter(|r| r.head.starts_with("POST "))
            .count()
    }

    type Log = Arc<std::sync::Mutex<Vec<OcrEvent>>>;

    fn listen(ocr: &Ocr, doc: &str, sub: u32) -> Log {
        let log: Log = Arc::default();
        let into = log.clone();
        ocr.attach(doc, sub, move |e| {
            into.lock().unwrap().push(e);
            true
        });
        log
    }

    fn events(log: &Log) -> Vec<OcrEvent> {
        log.lock().unwrap().clone()
    }

    fn finished(log: &Log) -> bool {
        events(log).contains(&OcrEvent::Finished)
    }

    fn done_pages(log: &Log) -> Vec<u32> {
        events(log)
            .iter()
            .filter_map(|e| match e {
                OcrEvent::PageDone { page } => Some(page.page),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn wait(what: &str, cond: impl Fn() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(30);
        while !cond() {
            assert!(std::time::Instant::now() < end, "timed out waiting: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn cached(ocr: &Ocr, doc: &str) -> usize {
        ocr.pages(doc).map(|p| p.len()).unwrap_or(0)
    }

    /// Put `md` in the cache as page `page` of the fixture, read with `MODEL`.
    /// Gives the page's key and the settings hash.
    fn seed(dir: &Path, page: usize, md: &str, truncated: bool) -> (String, String) {
        let key = page_keys(&fixture()).unwrap()[page - 1].clone();
        let settings = settings_hash(MODEL);
        let meta = Meta {
            ms: 5,
            tokens: 1,
            truncated,
            boxes: Vec::new(),
            model: Some(MODEL.to_string()),
        };
        Cache::new(paths(dir).pages)
            .put(&key, &settings, md, &meta, &[])
            .unwrap();
        (key, settings)
    }

    #[test]
    fn cached_pages_are_kept_current_as_pages_finish() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        seed(dir.path(), 1, "cached page", false);
        let ocr = open(dir.path(), &fake.url);
        // The first read fills the in-memory index...
        assert_eq!(cached(&ocr, &id('a')), 1);
        ocr.start(&id('a'), &[2], false).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none());
        // ...and a page finished afterwards is added to it, not hidden until a
        // restart.
        let pages = ocr.pages(&id('a')).unwrap();
        assert_eq!(pages.len(), 2, "{pages:?}");
    }

    /// A two-page PDF whose code starts on page 1 and carries on, one level
    /// in, at the top of page 2.
    fn code_over_two_pages(file: &Path) {
        use lopdf::{Document, Object, Stream, dictionary};
        let prose = "Prose set in Times, long enough to show where the margin is.";
        let pages: [&[(&str, u32, &str)]; 2] = [
            &[
                ("P", 72, prose),
                ("C", 80, "def process(word, order, prefix):"),
                ("C", 104, "if len(prefix) < order:"),
            ],
            &[
                ("C", 104, "return prefix + (word,)"),
                ("C", 80, "def shift(prefix, word):"),
                ("C", 104, "return prefix[1:] + (word,)"),
                ("P", 72, prose),
            ],
        ];
        let mut doc = Document::with_version("1.5");
        let tree = doc.new_object_id();
        let mut font = |name: &str| {
            doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name,
            })
        };
        let (code, text) = (font("Courier"), font("Times-Roman"));
        let kids: Vec<Object> = pages
            .iter()
            .map(|lines| {
                let mut y = 700;
                let mut ops = String::new();
                for (font, x, line) in *lines {
                    let line = line.replace('(', "\\(").replace(')', "\\)");
                    ops += &format!("BT /{font} 10 Tf {x} {y} Td ({line}) Tj ET\n");
                    y -= 12;
                }
                let content = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
                doc.add_object(dictionary! {
                    "Type" => "Page", "Parent" => tree, "Contents" => content,
                    "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                    "Resources" => dictionary! {
                        "Font" => dictionary! { "C" => code, "P" => text },
                    },
                })
                .into()
            })
            .collect();
        doc.set_object(
            tree,
            dictionary! { "Type" => "Pages", "Count" => 2, "Kids" => kids },
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", root);
        doc.save(file).unwrap();
    }

    #[test]
    fn code_takes_its_indents_from_the_pdf() {
        const READ: &str = "```python\nreturn prefix + (word,)\ndef shift(prefix, word):\nreturn prefix[1:] + (word,)\n```";
        const WANT: &str = "```python\n    return prefix + (word,)\ndef shift(prefix, word):\n    return prefix[1:] + (word,)\n```";
        let dir = home(&[]);
        let file = docs(dir.path()).join(format!("{}.pdf", id('a')));
        code_over_two_pages(&file);
        let settings = settings_hash(MODEL);
        let key = page_keys(&file).unwrap()[1].clone();
        let saved = Cache::new(paths(dir.path()).pages);
        let meta = Meta {
            model: Some(MODEL.to_string()),
            ..Meta::default()
        };

        // A page saved before is corrected as it is read.
        saved.put(&key, &settings, READ, &meta, &[]).unwrap();
        let fake = server(|_, s| answer(s, READ, 4, Duration::ZERO));
        let ocr = open(dir.path(), &fake.url);
        assert_eq!(ocr.pages(&id('a')).unwrap()[0].md, WANT);
        assert_eq!(ocr.page(&id('a'), 2).unwrap().unwrap().md, WANT);

        // So is one read now.
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[2], true).unwrap();
        wait("page read again", || done_pages(&log) == [2]);
        assert_eq!(chats(&fake), 1);
        assert_eq!(ocr.page(&id('a'), 2).unwrap().unwrap().md, WANT);
        let page = saved.get(&key, &settings).unwrap();
        assert_eq!(
            std::fs::read_to_string(page.dir.join("page.md")).unwrap(),
            READ,
            "the model's text is kept as it was"
        );
    }

    const READ: &str = "Some text\n\n$$a + b = c + d + e + 1$$\n\nMore text";
    const SECOND: &str = "Other text\n\n$$a + b = c + d + e + 7$$\n\nMore";

    /// `Ocr` whose pages Chandra reads at `url`, with `second` reading their
    /// equations.
    fn open_chandra(dir: &Path, url: &str, second: Option<&str>) -> Ocr {
        if let Some(second) = second {
            let json = serde_json::json!({"url": second, "key": "k"}).to_string();
            std::fs::write(dir.join("xiaomi.json"), json).unwrap();
        }
        let ocr = make(dir);
        ocr.use_connection(datalab::CHANDRA_MODEL.into(), Some(conn(url)), IN_FLIGHT);
        ocr
    }

    fn chandra() -> Fake {
        server(|_, s| {
            let html = "<div data-label=\"Text\" data-bbox=\"0 0 1000 100\"><p>Some text</p></div>\
                <div data-label=\"Equation-Block\" data-bbox=\"0 100 1000 200\">\
                <math display=\"block\">a + b = c + d + e + 1</math></div>\
                <div data-label=\"Text\" data-bbox=\"0 200 1000 300\"><p>More text</p></div>";
            answer(s, html, 40, Duration::ZERO);
        })
    }

    fn done_texts(log: &Log) -> Vec<String> {
        events(log)
            .into_iter()
            .filter_map(|e| match e {
                OcrEvent::PageDone { page } => Some(page.md),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_chandra_page_takes_its_equations_from_a_second_reading() {
        let gate = Gate::default();
        let first = chandra();
        let second = {
            let gate = gate.clone();
            server(move |n, s| {
                gate.wait();
                // A server still loading its model answers nothing.
                answer(s, if n == 0 { "" } else { SECOND }, 4, Duration::ZERO);
            })
        };
        let dir = home(&['a']);
        let ocr = open_chandra(dir.path(), &first.url, Some(&second.url));
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[1], false).unwrap();
        // The page is there before its equations are checked.
        wait("Chandra's page", || done_texts(&log).len() == 1);
        assert_eq!(done_texts(&log), [READ]);
        assert!(!finished(&log));
        gate.open();
        wait("job done", || finished(&log));
        let want = "Some text\n\n$$a+b=c+d+e+7$$\n\nMore text";
        assert_eq!(done_texts(&log), [READ, want]);
        assert_eq!(ocr.pages(&id('a')).unwrap()[0].md, want);
        assert_eq!(ocr.page(&id('a'), 1).unwrap().unwrap().md, want);
        assert_eq!((chats(&first), chats(&second)), (1, 2));

        // Read again, only by Chandra: the second reading is kept.
        ocr.start(&id('a'), &[1], true).unwrap();
        wait("read again", || ocr.job(&id('a')).is_none());
        assert_eq!(ocr.page(&id('a'), 1).unwrap().unwrap().md, want);
        assert_eq!((chats(&first), chats(&second)), (2, 2));
    }

    #[test]
    fn a_failed_second_reading_leaves_the_page_as_it_is() {
        let first = chandra();
        let second = server(|_, s| status(s, "500 Internal Server Error", "no"));
        let dir = home(&['a']);
        let ocr = open_chandra(dir.path(), &first.url, Some(&second.url));
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[1, 2], false).unwrap();
        wait("job done", || finished(&log));
        assert_eq!(page_failures(&log), 0);
        let pages = ocr.pages(&id('a')).unwrap();
        assert_eq!(pages.len(), 2);
        assert!(pages.iter().all(|p| p.md == READ));
    }

    #[test]
    fn without_a_second_model_the_page_is_done_at_once() {
        let first = chandra();
        let dir = home(&['a']);
        let ocr = open_chandra(dir.path(), &first.url, None);
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("job done", || finished(&log));
        assert_eq!(done_texts(&log), [READ]);
    }

    #[test]
    fn stopping_while_equations_are_checked_keeps_the_page() {
        let gate = Gate::default();
        let (first, second) = (chandra(), gated(&gate));
        let dir = home(&['a']);
        let ocr = open_chandra(dir.path(), &first.url, Some(&second.url));
        // More pages than Chandra takes at once aren't held up by the check.
        ocr.set_limit(1);
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        wait("every page", || done_pages(&log).len() == 3);
        ocr.stop_doc(&id('a'));
        wait("stopped", || {
            ocr.inner.state.lock().in_flight.is_empty() && ocr.job(&id('a')).is_none()
        });
        assert!(ocr.inner.state.lock().checking.is_empty());
        let pages = ocr.pages(&id('a')).unwrap();
        assert_eq!(pages.len(), 3);
        assert!(pages.iter().all(|p| p.md == READ));
        gate.open();
    }

    #[test]
    fn a_check_cut_short_by_a_restart_is_done_after_it() {
        let gate = Gate::default();
        let (first, second) = (chandra(), gated(&gate));
        let dir = home(&['a']);
        let ocr = open_chandra(dir.path(), &first.url, Some(&second.url));
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("Chandra's page", || done_pages(&log).len() == 1);
        ocr.shutdown();
        drop(ocr);
        gate.open();

        let second = server(|_, s| answer(s, SECOND, 4, Duration::ZERO));
        let ocr = open_chandra(dir.path(), &first.url, Some(&second.url));
        wait("job done", || ocr.job(&id('a')).is_none());
        let page = ocr.page(&id('a'), 1).unwrap().unwrap();
        assert!(page.md.contains("+7$$"), "{}", page.md);
        assert_eq!(chats(&first), 1, "Chandra isn't asked twice");
    }

    /// The fixture with page 1 repeated as a fourth page: pages 1 and 4 are
    /// identical, so they share a key.
    fn doubled_first_page(dir: &Path) -> PathBuf {
        use lopdf::{Document, Object};
        let mut doc = Document::load(fixture()).unwrap();
        let source = doc.get_pages()[&1];
        let parent = doc
            .get_dictionary(source)
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        let mut kids = doc
            .get_dictionary(parent)
            .unwrap()
            .get(b"Kids")
            .unwrap()
            .as_array()
            .unwrap()
            .clone();
        let mut page = doc.get_dictionary(source).unwrap().clone();
        let streams: Vec<Object> = doc
            .get_page_contents(source)
            .into_iter()
            .map(|id| {
                let copy = doc.get_object(id).unwrap().clone();
                Object::Reference(doc.add_object(copy))
            })
            .collect();
        page.set("Contents", streams);
        kids.push(Object::Reference(doc.add_object(page)));
        let node = doc.get_object_mut(parent).unwrap().as_dict_mut().unwrap();
        node.set("Count", kids.len() as i64);
        node.set("Kids", kids);
        let out = dir.join("doubled.pdf");
        doc.save(&out).unwrap();
        out
    }

    #[test]
    fn concurrent_identical_pages_need_one_model_request() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        let file = docs(dir.path()).join(format!("{}.pdf", id('a')));
        std::fs::rename(doubled_first_page(dir.path()), file).unwrap();
        let ocr = open(dir.path(), &fake.url);
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[1, 4], false).unwrap();
        wait("both pages", || finished(&log));
        let mut done = done_pages(&log);
        done.sort();
        assert_eq!(done, [1, 4]);
        assert_eq!(chats(&fake), 1);
    }

    #[test]
    fn pages_sharing_a_key_are_all_cached() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = tempfile::tempdir().unwrap();
        let pdf = doubled_first_page(dir.path());
        let file = docs(dir.path()).join(format!("{}.pdf", id('a')));
        std::fs::create_dir_all(docs(dir.path())).unwrap();
        std::fs::rename(&pdf, &file).unwrap();
        let keys = page_keys(&file).unwrap();
        assert_eq!(keys[0], keys[3], "pages 1 and 4 are identical");
        let ocr = open(dir.path(), &fake.url);
        // The in-memory indexes are built empty...
        assert_eq!(cached(&ocr, &id('a')), 0);
        assert_eq!(ocr.done(&id('a')), 0);
        // ...then page 1 runs. Page 4 is identical: it is cached with it.
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none());
        let have: Vec<u32> = ocr
            .pages(&id('a'))
            .unwrap()
            .iter()
            .map(|p| p.page)
            .collect();
        assert_eq!(have, [1, 4], "{have:?}");
        assert_eq!(ocr.done(&id('a')), 2);
        assert_eq!(chats(&fake), 1, "only the page that ran was sent");
    }

    #[test]
    fn cached_page_served_without_network() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        let (key, settings) = seed(dir.path(), 1, "cached page", false);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none());
        let pages = ocr.pages(&id('a')).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].md, "cached page");
        assert_eq!(pages[0].ms, 5);
        assert_eq!(pages[0].fig_base, format!("{FIGURES}/{key}/{settings}/"));
        // Not even a health check.
        assert!(fake.requests().is_empty());
    }

    #[test]
    fn a_page_read_again_goes_to_the_model_and_replaces_the_cached_one() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        seed(dir.path(), 1, "cached page", true);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1], true).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none());
        let pages = ocr.pages(&id('a')).unwrap();
        assert_eq!(pages.len(), 1);
        assert!(
            pages[0].md.contains("Hello from the page"),
            "{}",
            pages[0].md
        );
        assert!(!pages[0].truncated);
        let chat = fake
            .requests()
            .into_iter()
            .find(|r| r.head.starts_with("POST "))
            .expect("the page was sent");
        let body: serde_json::Value = serde_json::from_str(&chat.body).unwrap();
        assert!(body["temperature"].as_f64().unwrap() > 0.0);

        // Run as usual afterwards: from the cache again.
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none());
        assert_eq!(chats(&fake), 1);
    }

    #[test]
    fn a_page_not_cached_yet_is_read_as_usual_when_asked_to_read_it_again() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1], true).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none());
        let chat = fake
            .requests()
            .into_iter()
            .find(|r| r.head.starts_with("POST "))
            .expect("the page was sent");
        let body: serde_json::Value = serde_json::from_str(&chat.body).unwrap();
        assert_eq!(body["temperature"].as_f64(), Some(0.0));
    }

    #[test]
    fn only_a_page_not_in_the_cache_is_started() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        seed(dir.path(), 1, "cached page", false);
        let ocr = open(dir.path(), &fake.url);
        // Nothing is taken until the tab is listening.
        ocr.set_limit(0);
        ocr.start(&id('a'), &[1, 2], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        ocr.set_limit(1);
        wait("job finished", || finished(&log));
        let started: Vec<u32> = events(&log)
            .iter()
            .filter_map(|e| match e {
                OcrEvent::Started { page } => Some(*page),
                _ => None,
            })
            .collect();
        // Page 1 came from the cache: done, never shown as running.
        assert_eq!(started, [2]);
        assert_eq!(done_pages(&log), [1, 2]);
    }

    #[test]
    fn attaching_with_no_job_gives_the_cached_state_and_keeps_listening() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        let state = |done: Vec<u32>| OcrEvent::State {
            total: u32::try_from(done.len()).unwrap(),
            done,
            pending: vec![],
            running: vec![],
            failed: vec![],
        };
        let log = listen(&ocr, &id('a'), 1);
        assert_eq!(events(&log), [state(vec![])]);
        // A run started later reaches the tab that was already listening.
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("job done", || ocr.job(&id('a')).is_none() && finished(&log));
        assert_eq!(done_pages(&log), [1]);
        // Attaching after the job has gone: page 1 is done, from the cache.
        assert_eq!(events(&listen(&ocr, &id('a'), 2)), [state(vec![1])]);
        // A subscriber that detaches hears nothing more.
        let gone = listen(&ocr, &id('a'), 3);
        ocr.inner.detach(3);
        ocr.start(&id('a'), &[2], false).unwrap();
        wait("page 2 reaches the tab still listening", || {
            done_pages(&log).contains(&2)
        });
        assert_eq!(events(&gone), [state(vec![1])]);
    }

    #[test]
    fn state_counts_cached_pages_as_done_alongside_the_job() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a']);
        seed(dir.path(), 3, "cached page 3", false);
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(1);
        ocr.start(&id('a'), &[1, 2], false).unwrap();
        wait("page 1 sent", || chats(&fake) == 1);
        let log = listen(&ocr, &id('a'), 1);
        assert_eq!(
            events(&log)[0],
            OcrEvent::State {
                total: 3,
                done: vec![3],
                pending: vec![2],
                running: vec![1],
                failed: vec![],
            }
        );
        gate.open();
        wait("finished", || finished(&log));
    }

    #[tokio::test(start_paused = true)]
    async fn book_start_bounds_upload_head_start_and_releases_on_first_chunk() {
        let start = BookStart::new((1, 1));
        let began = tokio::time::Instant::now();
        start.before_upload(2).await;
        start.before_upload(3).await;
        assert_eq!(began.elapsed(), Duration::from_secs(4));

        let start = BookStart::new((1, 1));
        let began = tokio::time::Instant::now();
        start.before_upload(1).await;
        for n in 2..=4 {
            start.before_upload(n).await;
            assert_eq!(began.elapsed(), Duration::from_millis(600));
        }
        start.before_upload(5).await;
        assert_eq!(began.elapsed(), Duration::from_millis(600));

        let early = BookStart::new((1, 1));
        let began = tokio::time::Instant::now();
        tokio::join!(early.before_upload(2), async {
            early.before_upload(1).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            early.released.cancel();
        });
        early.before_upload(3).await;
        early.before_upload(4).await;
        assert_eq!(began.elapsed(), Duration::from_millis(100));
        early.before_upload(5).await;
        assert_eq!(began.elapsed(), Duration::from_millis(100));
    }

    #[tokio::test(start_paused = true)]
    async fn priority_only_while_waiting_for_visible_text() {
        let dir = home(&['a']);
        let doc = id('a');
        let ocr = Ocr::new(
            paths(dir.path()),
            Arc::new(Docs::new(docs(dir.path()))),
            quick_client,
        );
        ocr.use_connection(
            datalab::CHANDRA_MODEL.into(),
            Some(conn("http://localhost")),
            32,
        );
        let start = || {
            ocr.start(&doc, &[1, 2], false).unwrap();
            let task = ocr.inner.try_take().unwrap();
            let gate = ocr.inner.state.lock().book_start.clone().unwrap();
            (task, gate)
        };
        let stop = |task| {
            ocr.stop_doc(&doc);
            ocr.inner.settle(&task, Outcome::Cancelled);
        };
        let (task, gate) = start();
        assert!(gate.released.is_cancelled());
        stop(task);
        let first = ocr.subscribe(&doc);
        let other = ocr.subscribe(&doc);
        let (task, gate) = start();
        ocr.focus(&doc, 1, false);
        drop(first);
        assert!(!gate.released.is_cancelled());
        drop(other);
        assert!(gate.released.is_cancelled());
        stop(task);
        let _viewer = ocr.subscribe(&doc);
        let (_task, gate) = start();
        assert!(!gate.released.is_cancelled());
        ocr.focus(&doc, 1, true);
        assert!(gate.released.is_cancelled());
    }

    #[tokio::test(start_paused = true)]
    async fn only_initial_modal_chandra_upload_may_overlap_health() {
        let dir = home(&['a']);
        let ocr = Ocr::new(
            paths(dir.path()),
            Arc::new(Docs::new(docs(dir.path()))),
            quick_client,
        );
        ocr.use_connection(
            datalab::CHANDRA_MODEL.into(),
            Some(conn("https://reader.modal.run/v1")),
            32,
        );
        ocr.start(&id('a'), &[3, 1], false).unwrap();
        let mut first = ocr.inner.try_take().unwrap();
        let next = ocr.inner.try_take().unwrap();
        let mut st = ocr.inner.state.lock();
        assert!(st.can_overlap_warmup(&first));
        assert!(!st.can_overlap_warmup(&next));
        st.tries.insert((first.job, first.page), 1);
        assert!(!st.can_overlap_warmup(&first));
        st.tries.clear();
        for host in [
            "http://localhost",
            "http://reader.modal.run",
            "https://reader.modal.run.example.org",
        ] {
            first.client = quick_client(conn(host));
            assert!(!st.can_overlap_warmup(&first));
        }
    }

    #[test]
    fn only_longer_chandra_runs_can_fill_four_workers() {
        // Drive dispatch manually so no HTTP requests leave this test.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _enter = runtime.enter();
        for (model, count, cached, expected) in [
            (datalab::CHANDRA_MODEL, 39, false, 16),
            (datalab::CHANDRA_MODEL, 40, true, 16),
            (datalab::CHANDRA_MODEL, 80, false, 64),
            (MODEL, 160, false, 16),
        ] {
            let dir = home(&['a']);
            let ocr = Ocr::new(
                paths(dir.path()),
                Arc::new(Docs::new(docs(dir.path()))),
                quick_client,
            );
            let limit = if model == datalab::CHANDRA_MODEL {
                crate::engine::Engine::Chandra.spec().in_flight
            } else {
                16
            };
            ocr.use_connection(model.into(), Some(conn("http://localhost")), limit);
            let doc = id('a');
            if cached {
                ocr.inner
                    .page_cache
                    .lock()
                    .entry(&doc, &ocr.settings())
                    .done
                    .insert(1);
            }
            ocr.start(&doc, &(1..=count).collect::<Vec<_>>(), false)
                .unwrap();
            let taken = std::iter::from_fn(|| ocr.inner.try_take()).count();
            assert_eq!(taken, expected);
            let start = ocr.inner.state.lock().book_start.clone();
            assert_eq!(
                start.map(|s| s.first.1),
                (model == datalab::CHANDRA_MODEL).then_some(1)
            );
            ocr.shutdown();
            let mut queue = Queue::load(&paths(dir.path()).jobs);
            assert_eq!(queue.next_job().unwrap().2, expected == 64);
        }
    }

    #[test]
    fn at_most_n_in_flight() {
        const LIMIT: usize = 4;
        let gate = Gate::default();
        let now = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let fake = {
            let (gate, now, most) = (gate.clone(), now.clone(), most.clone());
            server(move |_, s| {
                let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(n, Ordering::SeqCst);
                gate.wait();
                answer(s, PAGE, 4, Duration::ZERO);
                now.fetch_sub(1, Ordering::SeqCst);
            })
        };
        // Two three-page copies (6 pages) exceed LIMIT (4) without rendering 36 pages via pdfium.
        let docs: Vec<char> = ['a', 'b'].to_vec();
        let dir = home(&docs);
        // Give each copy distinct page content so they cannot share OCR.
        for &c in &docs {
            let file = self::docs(dir.path()).join(format!("{}.pdf", id(c)));
            let mut pdf = lopdf::Document::load(&file).unwrap();
            for page in pdf.get_pages().into_values() {
                pdf.add_page_contents(page, format!("0 0 {} 10 re f", c as u32).into_bytes())
                    .unwrap();
            }
            pdf.save(file).unwrap();
        }
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(LIMIT);
        for &c in &docs {
            ocr.start(&id(c), &[1, 2, 3], false).unwrap();
        }
        wait("a full batch", || now.load(Ordering::SeqCst) == LIMIT);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(now.load(Ordering::SeqCst), LIMIT);
        gate.open();
        wait("all pages", || {
            docs.iter().all(|&c| cached(&ocr, &id(c)) == 3)
        });
        assert_eq!(most.load(Ordering::SeqCst), LIMIT);
    }

    #[test]
    fn focus_reorders() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(1);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("page 1 sent", || chats(&fake) == 1);
        ocr.focus(&id('a'), 3, false);
        gate.open();
        wait("job finished", || finished(&log));
        assert_eq!(done_pages(&log), [1, 3, 2]);
    }

    #[test]
    fn detached_job_keeps_running() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("pages sent", || chats(&fake) == 3);
        ocr.inner.detach(1);
        gate.open();
        wait("all pages", || cached(&ocr, &id('a')) == 3);
        assert!(done_pages(&log).is_empty());
        wait("job gone", || ocr.job(&id('a')).is_none());
    }

    #[test]
    fn two_subscribers_both_receive() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(1);
        ocr.start(&id('a'), &[1, 2], false).unwrap();
        let one = listen(&ocr, &id('a'), 1);
        let two = listen(&ocr, &id('a'), 2);
        gate.open();
        wait("both finished", || finished(&one) && finished(&two));
        for log in [&one, &two] {
            let ev = events(log);
            assert!(matches!(ev[0], OcrEvent::State { total: 2, .. }), "{ev:?}");
            // State comes once, on attach, never again.
            assert_eq!(
                ev.iter()
                    .filter(|e| matches!(e, OcrEvent::State { .. }))
                    .count(),
                1
            );
            assert_eq!(done_pages(log), [1, 2]);
            let page = ev
                .iter()
                .find_map(|e| match e {
                    OcrEvent::PageDone { page } => Some(page.clone()),
                    _ => None,
                })
                .unwrap();
            assert!(page.md.contains("Hello from the page"), "{}", page.md);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn visible_opening_does_not_flush_other_pages_or_lose_later_text() {
        let dir = home(&['a']);
        let doc = id('a');
        let ocr = Ocr::new(
            paths(dir.path()),
            Arc::new(Docs::new(docs(dir.path()))),
            quick_client,
        );
        let log = listen(&ocr, &doc, 1);
        let chunks = || {
            events(&log)
                .into_iter()
                .filter_map(|event| match event {
                    OcrEvent::Tokens { page, text } => Some((page, text)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        ocr.inner.tokens(1, &doc, 2, "other", false);
        ocr.inner.tokens(1, &doc, 1, "first", true);
        ocr.inner.tokens(1, &doc, 1, " later", false);
        assert_eq!(chunks(), vec![(1, "first".into())]);
        ocr.inner.flush();
        assert_eq!(
            chunks(),
            vec![
                (1, "first".into()),
                (2, "other".into()),
                (1, " later".into())
            ]
        );
        assert_eq!(ocr.inner.subs.lock().partial[&(1, 1)], "first later");
    }

    #[test]
    fn tokens_are_batched() {
        let gate = Gate::default();
        let fake = {
            let gate = gate.clone();
            server(move |_, s| {
                gate.wait();
                // 40 one-character events in two bursts, 300 ms apart: each
                // burst fits in one batch and the gap splits them, however
                // coarse the machine's timers (a CI VM's 5 ms sleep is not).
                sse_head(s);
                for burst in 0..2 {
                    if burst > 0 {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    for _ in 0..20 {
                        let _ = s.write_all(delta("x").as_bytes());
                        let _ = s.flush();
                    }
                }
                let _ = s.write_all(finish("stop").as_bytes());
                let _ = s.write_all(b"data: [DONE]\n\n");
            })
        };
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        gate.open();
        wait("finished", || finished(&log));
        let ev = events(&log);
        let tokens: Vec<&String> = ev
            .iter()
            .filter_map(|e| match e {
                OcrEvent::Tokens { page: 1, text } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            tokens.iter().map(|t| t.as_str()).collect::<String>(),
            "x".repeat(40)
        );
        assert!(
            tokens.len() > 1 && tokens.len() < 20,
            "{} batches",
            tokens.len()
        );
        // Every token is out before the page is done.
        let last_token = ev
            .iter()
            .rposition(|e| matches!(e, OcrEvent::Tokens { .. }))
            .unwrap();
        let done = ev
            .iter()
            .position(|e| matches!(e, OcrEvent::PageDone { .. }))
            .unwrap();
        assert!(last_token < done);
    }

    #[test]
    fn bad_pdf_fails_job_only() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a']);
        let bad = id('b');
        std::fs::write(
            docs(dir.path()).join(format!("{bad}.pdf")),
            "not a pdf at all",
        )
        .unwrap();
        let ocr = open(dir.path(), &fake.url);
        // One page at a time, so the bad job waits while we attach.
        ocr.set_limit(1);
        ocr.start(&id('a'), &[1], false).unwrap();
        ocr.start(&bad, &[1, 2], false).unwrap();
        let log = listen(&ocr, &bad, 1);
        gate.open();
        wait("bad job finished", || finished(&log));
        let failed: Vec<u32> = events(&log)
            .iter()
            .filter_map(|e| match e {
                OcrEvent::PageFailed { page, message } => {
                    assert!(!message.is_empty());
                    Some(*page)
                }
                _ => None,
            })
            .collect();
        assert_eq!(failed, [1, 2]);
        wait("good page", || cached(&ocr, &id('a')) == 1);
        assert_eq!(chats(&fake), 1);
        assert!(ocr.pages(&bad).is_err());
    }

    #[test]
    fn unauthorized_pauses_and_reports() {
        let fake = server(|_, s| status(s, "401 Unauthorized", "no"));
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(1);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        wait("unreachable", || {
            matches!(ocr.status(), OcrStatus::Unreachable { .. })
        });
        assert_eq!(
            ocr.status(),
            OcrStatus::Unreachable {
                message: ClientError::Unauthorized.to_string(),
                refused: true,
            }
        );
        std::thread::sleep(Duration::from_millis(300));
        // Nothing retried, nothing else sent.
        assert_eq!(chats(&fake), 1);
        // The page isn't the problem: it waits again, with the others.
        let info = ocr.job(&id('a')).unwrap();
        assert_eq!((info.done, info.failed, info.total), (0, 0, 3));
        let log = listen(&ocr, &id('a'), 1);
        assert!(matches!(
            &events(&log)[0],
            OcrEvent::State { pending, running, .. } if pending.len() == 3 && running.is_empty()
        ));
    }

    #[test]
    fn resume_after_restart_skips_done_pages() {
        let gate = Gate::default();
        // The first page is answered, the others hang.
        let first = {
            let gate = gate.clone();
            server(move |n, s| {
                if n > 0 {
                    gate.wait();
                    return;
                }
                answer(s, PAGE, 4, Duration::ZERO);
            })
        };
        let dir = home(&['a']);
        let ocr = open(dir.path(), &first.url);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        wait("one page", || cached(&ocr, &id('a')) == 1);
        wait("all sent", || chats(&first) == 3);
        ocr.shutdown();
        drop(ocr);
        gate.open();

        let second = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let ocr = open(dir.path(), &second.url);
        wait("all pages", || cached(&ocr, &id('a')) == 3);
        assert_eq!(chats(&second), 2);
    }

    #[test]
    fn deleted_pdf_drops_job() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        std::fs::remove_file(docs(dir.path()).join(format!("{}.pdf", id('a')))).unwrap();
        ocr.start(&id('a'), &[1, 2], false).unwrap();
        wait("job dropped", || ocr.job(&id('a')).is_none());
        assert_eq!(chats(&fake), 0);
        assert_eq!(ocr.status(), OcrStatus::Connected);
    }

    #[test]
    fn deleting_a_doc_stops_its_job() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a', 'b']);
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(1);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        ocr.start(&id('b'), &[1], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("page 1 sent", || chats(&fake) == 1);
        // What DELETE /api/docs/:id does: stop the job, remove the PDF.
        ocr.stop_doc(&id('a'));
        std::fs::remove_file(docs(dir.path()).join(format!("{}.pdf", id('a')))).unwrap();
        assert!(finished(&log));
        assert!(ocr.job(&id('a')).is_none());
        gate.open();
        // The other document's job carries on; nothing more is sent for this one.
        wait("other doc done", || cached(&ocr, &id('b')) == 1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(chats(&fake), 2);
        assert!(ocr.job(&id('b')).is_none());
        assert!(!done_pages(&log).contains(&2));
    }

    #[test]
    fn stop_cancels_in_flight() {
        let gate = Gate::default();
        let fake = gated(&gate);
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        let job = ocr.start(&id('a'), &[1], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("page sent", || chats(&fake) == 1);
        ocr.stop(job);
        assert!(ocr.job(&id('a')).is_none());
        assert!(finished(&log));
        gate.open();
        std::thread::sleep(Duration::from_millis(300));
        // The answer arrived to nobody: nothing cached.
        assert_eq!(cached(&ocr, &id('a')), 0);
    }

    #[test]
    fn not_connected_refuses_to_start() {
        let dir = home(&['a']);
        let ocr = make(dir.path());
        assert_eq!(ocr.status(), OcrStatus::NotConnected);
        assert_eq!(
            ocr.start(&id('a'), &[1], false),
            Err(ApiError::NotConnected)
        );
        assert!(matches!(
            ocr.start("../x", &[1], false),
            Err(ApiError::Invalid(_))
        ));
    }

    #[test]
    fn connect_checks_the_key_first() {
        let fake = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&[]);
        let ocr = make(dir.path());
        rt().block_on(ocr.connect(MODEL, conn(&fake.url), IN_FLIGHT))
            .unwrap();
        assert_eq!(ocr.status(), OcrStatus::Connected);
        assert!(fake.requests()[0].head.starts_with("GET /v1/models "));
    }

    #[test]
    fn connect_reports_a_bad_key_and_keeps_the_old_connection() {
        let fake = Fake::routed(move |_, _, s| status(s, "401 Unauthorized", ""));
        let dir = home(&[]);
        let ocr = make(dir.path());
        let r = rt().block_on(ocr.connect(MODEL, conn(&fake.url), IN_FLIGHT));
        assert_eq!(r, Err(ApiError::Unauthorized));
        assert_eq!(ocr.status(), OcrStatus::NotConnected);
    }

    #[test]
    fn short_chandra_run_releases_followers_on_the_first_token() {
        let first = Gate::default();
        let finish_page = Gate::default();
        let fake = {
            let first = first.clone();
            let finish_page = finish_page.clone();
            server(move |n, s| {
                if n == 0 {
                    sse_head(s);
                    first.wait();
                    s.write_all(delta("first").as_bytes()).unwrap();
                    finish_page.wait();
                    s.write_all(finish("stop").as_bytes()).unwrap();
                } else {
                    answer(s, PAGE, 4, Duration::ZERO);
                }
            })
        };
        let dir = home(&['a']);
        let ocr = make(dir.path());
        ocr.use_connection(datalab::CHANDRA_MODEL.into(), Some(conn(&fake.url)), 32);
        let log = listen(&ocr, &id('a'), 1);
        ocr.start(&id('a'), &[3, 1, 2], false).unwrap();
        wait("leader", || chats(&fake) > 0);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(chats(&fake), 1);
        first.open();
        wait("followers", || chats(&fake) == 3);
        wait("visible page streamed", || {
            events(&log)
                .iter()
                .any(|e| matches!(e, OcrEvent::Tokens {page: 3, text} if text == "first"))
        });
        finish_page.open();
        wait("finished", || finished(&log));
        assert_eq!(page_failures(&log), 0);
    }

    #[test]
    fn pages_wait_for_the_server_to_warm() {
        let gate = Gate::default();
        let fake = {
            let gate = gate.clone();
            Fake::routed(move |_, seen, s| {
                if seen.head.starts_with("GET /health") {
                    gate.wait();
                    status(s, "200 OK", "");
                } else {
                    answer(s, PAGE, 4, Duration::ZERO);
                }
            })
        };
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1, 2], false).unwrap();
        wait("warming", || ocr.status() == OcrStatus::Warming);
        let log = listen(&ocr, &id('a'), 1);
        assert!(events(&log).contains(&OcrEvent::Warming));
        std::thread::sleep(Duration::from_millis(200));
        // No page is sent to a cold server, and only one warm-up runs.
        assert_eq!(chats(&fake), 0);
        assert_eq!(fake.requests().len(), 1);
        gate.open();
        wait("finished", || finished(&log));
        assert_eq!(chats(&fake), 2);
    }

    fn page_failures(log: &Log) -> usize {
        events(log)
            .iter()
            .filter(|e| matches!(e, OcrEvent::PageFailed { .. }))
            .count()
    }

    #[test]
    fn a_network_blip_requeues_the_batch_and_waits_for_the_server() {
        let gate = Gate::default();
        let down = Arc::new(AtomicBool::new(false));
        let fake = {
            let (gate, down) = (gate.clone(), down.clone());
            // While down, every request is dropped unanswered.
            Fake::routed(move |_, seen, s| {
                if seen.head.starts_with("GET ") {
                    if !down.load(Ordering::SeqCst) {
                        status(s, "200 OK", "");
                    }
                    return;
                }
                gate.wait();
                if !down.load(Ordering::SeqCst) {
                    answer(s, PAGE, 4, Duration::ZERO);
                }
            })
        };
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.set_limit(2);
        ocr.start(&id('a'), &[1, 2, 3], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("batch sent", || chats(&fake) == 2);
        down.store(true, Ordering::SeqCst);
        gate.open();
        // The two pages in flight are lost, then put back to wait for the
        // server.
        wait("warming", || ocr.status() == OcrStatus::Warming);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(chats(&fake), 2, "nothing is sent while the server is away");
        let info = ocr.job(&id('a')).unwrap();
        assert_eq!((info.done, info.failed, info.total), (0, 0, 3));
        down.store(false, Ordering::SeqCst);
        wait("all pages", || cached(&ocr, &id('a')) == 3);
        assert_eq!(page_failures(&log), 0);
        assert_eq!(ocr.status(), OcrStatus::Connected);
    }

    #[test]
    fn a_page_that_keeps_failing_fails_after_three_tries() {
        // Health is fine; every page request is dropped.
        let fake = server(|_, _| {});
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("finished", || finished(&log));
        assert_eq!(page_failures(&log), 1);
        // Three tries, each behind a warm-up.
        assert_eq!(chats(&fake), 3);
    }

    #[test]
    fn reconnect_during_a_warm_up_leaves_the_new_connection_usable() {
        let gate = Gate::default();
        let first = {
            let gate = gate.clone();
            Fake::routed(move |_, seen, s| {
                if seen.head.starts_with("GET /health") {
                    gate.wait();
                    status(s, "404 Not Found", "");
                    return;
                }
                status(s, "401 Unauthorized", "");
            })
        };
        let second = server(|_, s| answer(s, PAGE, 4, Duration::ZERO));
        let dir = home(&['a']);
        let ocr = open(dir.path(), &first.url);
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("warming", || ocr.status() == OcrStatus::Warming);
        rt().block_on(ocr.connect(MODEL, conn(&second.url), IN_FLIGHT))
            .unwrap();
        wait("page done", || cached(&ocr, &id('a')) == 1);
        // The old warm-up ending badly now changes nothing.
        gate.open();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(ocr.status(), OcrStatus::Connected);
        assert_eq!(chats(&first), 0);
        ocr.start(&id('a'), &[2], false).unwrap();
        wait("second page", || cached(&ocr, &id('a')) == 2);
    }

    #[test]
    fn a_refused_key_stays_paused_after_the_server_answers() {
        // Health checks need no key: the second one is held until opened;
        // every page request is refused.
        let gate = Gate::default();
        let fake = {
            let gate = gate.clone();
            let gets = AtomicUsize::new(0);
            Fake::routed(move |_, seen, s| {
                if !seen.head.starts_with("GET ") {
                    status(s, "401 Unauthorized", "");
                    return;
                }
                if gets.fetch_add(1, Ordering::SeqCst) > 0 {
                    gate.wait();
                }
                status(s, "200 OK", "");
            })
        };
        let dir = home(&['a']);
        let ocr = open(dir.path(), &fake.url);
        ocr.start(&id('a'), &[1], false).unwrap();
        let log = listen(&ocr, &id('a'), 1);
        wait("refused", || page_failures(&log) == 1);
        // Long since the server was heard, a new document warms it up.
        *ocr.inner.heard.lock() = None;
        ocr.prewarm();
        wait("warming", || ocr.status() == OcrStatus::Warming);
        // A key-less health check succeeding doesn't prove the key works.
        gate.open();
        wait("warm-up over", || ocr.status() != OcrStatus::Warming);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            matches!(ocr.status(), OcrStatus::Unreachable { refused: true, .. }),
            "{:?}",
            ocr.status()
        );
        assert_eq!(chats(&fake), 1, "nothing more is sent");
    }

    #[test]
    fn a_server_that_cant_be_reached_is_not_reported_as_refused() {
        // Nothing listens at this address.
        let url = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", l.local_addr().unwrap())
        };
        let dir = home(&['a']);
        // A short first-token allowance, so the warm-up gives up quickly.
        let ocr = make_with(dir.path(), |c| {
            let t = Timeouts {
                connect: Duration::from_secs(1),
                first_token: Duration::from_millis(300),
                idle: Duration::from_secs(1),
            };
            Client::new(c, t)
        });
        ocr.use_connection(MODEL.into(), Some(conn(&url)), IN_FLIGHT);
        ocr.start(&id('a'), &[1], false).unwrap();
        wait("unreachable", || {
            matches!(ocr.status(), OcrStatus::Unreachable { .. })
        });
        assert!(matches!(
            ocr.status(),
            OcrStatus::Unreachable { refused: false, .. }
        ));
    }
}
