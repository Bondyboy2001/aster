//! The app: its stores and what the reader can do with them (add a PDF, run
//! its pages, edit one, save a note). `api` turns HTTP requests into these
//! calls; everything here is plain Rust and blocking unless it says so (the
//! API runs it off the async threads).

use crate::ocr::runner::page_of;
use crate::ocr::settings_hash;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::docs::{DocMeta, Docs};
use crate::edits::{self, Edits};
use crate::engine::{Engine, EngineInfo};
use crate::engines::Engines;
use crate::error::{ApiError, ApiResult};
use crate::ocr::client::Client;
use crate::ocr::config::Connection;
use crate::ocr::{Ocr, OcrPage, OcrPaths, OcrStatus, Subscription};
use crate::save::{self, Saves};
use crate::settings::{self, Settings, SettingsBody};

/// Where the app keeps its files.
pub struct Dirs {
    /// Documents, edits, jobs, settings, the record of saves.
    pub data: PathBuf,
    /// Durable OCR'd pages and figures (kept outside system caches).
    pub pages: PathBuf,
    /// Rebuildable PDF page keys (and legacy cache path migrated on startup).
    pub cache: PathBuf,
    /// The engines' connection files.
    pub connections: PathBuf,
    pub pdfium: PathBuf,
    /// The folder notes are saved into until another is chosen.
    pub output: PathBuf,
    /// Open each note in Orchid once it is saved (off for tests and the
    /// fake model, whose notes are throwaway).
    pub open_notes: bool,
}

/// A document as the UI lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Doc {
    pub id: String,
    pub name: String,
    pub pages: u32,
    /// Pages in the cache.
    pub done: u32,
    pub running: bool,
    /// Pages its current job failed.
    pub failed: u32,
    /// How far its job has got, while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job: Option<JobProgress>,
    pub added_at: u64,
    /// Saved conversions across models, most recent first.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub conversions: Option<Vec<DocConversion>>,
}

/// Saved OCR pages for a document under one engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DocConversion {
    pub engine: Engine,
    pub done: u32,
}

/// A running job's pages done, of every page it was asked to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct JobProgress {
    pub done: u32,
    pub total: u32,
}

/// What to save: the whole document or `pages` (from, to) of it as a note of
/// its own, into `folder` (the settings' unless given), with every page done
/// unless `only_done`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    pub folder: Option<String>,
    pub only_done: bool,
    pub mode: Option<save::Mode>,
    pub pages: Option<[u32; 2]>,
    pub chapter: Option<String>,
    pub template: Option<String>,
    #[serde(default)]
    pub cleanup: bool,
    #[serde(default)]
    pub source_links: bool,
    #[serde(default)]
    pub continuations: Vec<u32>,
    #[serde(default)]
    pub joins: BTreeMap<u32, save::Join>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "Saved")]
pub struct SaveReply {
    pub path: String,
    /// Opens the note in Orchid.
    pub open_url: String,
    /// The note was already just so: nothing was written.
    pub unchanged: bool,
}

#[derive(Serialize, Default, TS)]
pub struct PageIndex {
    done: Vec<u32>,
    edited: Vec<u32>,
    truncated: Vec<u32>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Version {
    md: String,
    origin: String,
    at: u64,
}

pub struct App {
    pub(crate) ocr: Ocr,
    docs: Arc<Docs>,
    pub(crate) benchmark: PathBuf,
    pdfium: PathBuf,
    connections: PathBuf,
    settings: Settings,
    edits: Edits,
    native: Edits,
    versions: PathBuf,
    prewarm: PathBuf,
    saves: Saves,
    choices: parking_lot::Mutex<PathBuf>,
    library: parking_lot::Mutex<()>,
    scanned: parking_lot::Mutex<std::collections::HashSet<String>>,
    engines: Engines,
    open_notes: bool,
    /// Cancelled when the server stops: ends every event stream, so the
    /// server can close its connections.
    stopping: CancellationToken,
}

impl App {
    /// The app over the files in `dirs`, talking to OCR servers through
    /// `make_client`, reading with the engine chosen in its settings (or
    /// Surya). Must be called inside a tokio
    /// runtime.
    pub fn open(
        dirs: &Dirs,
        make_client: impl Fn(Connection) -> Client + Send + Sync + 'static,
    ) -> App {
        let legacy_pages = dirs.cache.join("pages");
        if let Err(e) = crate::ocr::cache::migrate(&legacy_pages, &dirs.pages) {
            crate::log!("couldn't migrate cached pages: {e}");
        }
        let docs = Arc::new(Docs::new(dirs.data.join("docs")));
        let paths = OcrPaths {
            jobs: dirs.data.join("jobs.json"),
            connections: dirs.connections.clone(),
            equations: Some(dirs.connections.join(Engine::Xiaomi.spec().file)),
            pages: dirs.pages.clone(),
            keys: dirs.cache.join("keys"),
            pdfium: dirs.pdfium.clone(),
        };
        let app = App {
            ocr: Ocr::new(paths, docs.clone(), make_client),
            docs,
            benchmark: dirs.data.join("benchmark/report.json"),
            pdfium: dirs.pdfium.clone(),
            connections: dirs.connections.clone(),
            settings: Settings::new(dirs.data.join("settings.json"), dirs.output.clone()),
            native: Edits::new(dirs.data.join("text-layer")),
            versions: dirs.data.join("versions"),
            prewarm: dirs.data.join("prewarm-disabled"),
            edits: Edits::new(dirs.data.join("edits")),
            library: parking_lot::Mutex::new(()),
            scanned: parking_lot::Mutex::new(std::collections::HashSet::new()),
            choices: parking_lot::Mutex::new(dirs.data.join("choices")),
            saves: Saves::new(dirs.data.join("saves.json")),
            engines: Engines::new(dirs.connections.clone()),
            open_notes: dirs.open_notes,
            stopping: CancellationToken::new(),
        };
        let engine = app.settings.get().engine;
        app.engines.select(&app.ocr, engine);
        app
    }

    pub(crate) fn benchmark_runner(
        &self,
        engine: Engine,
        dir: &std::path::Path,
        id: &str,
        pages: &[u32],
    ) -> ApiResult<(Ocr, String)> {
        use crate::ocr::{client::Timeouts, config};
        let spec = engine.spec();
        let conn = config::load(&self.connections.join(spec.file)).ok_or(ApiError::NotConnected)?;
        let paths = OcrPaths {
            jobs: dir.join("jobs.json"),
            connections: self.connections.clone(),
            // An engine is measured on its own.
            equations: None,
            pages: dir.join("pages"),
            keys: dir.join("keys"),
            pdfium: self.pdfium.clone(),
        };
        let (docs, doc) = if id == "study" {
            let docs = Arc::new(Docs::new(dir.join("docs")));
            let bytes = std::fs::read(self.study_file("source.pdf"))?;
            let doc = docs.add("Controlled sample.pdf", &bytes, |file| {
                self.ocr.page_count(file, &bytes)
            })?;
            (docs, doc)
        } else {
            (self.docs.clone(), self.doc(id)?)
        };
        let limit = if id == "study" { 150 } else { 20 };
        if pages.is_empty() || pages.len() > limit || pages.iter().any(|&p| p == 0 || p > doc.pages)
        {
            return Err(ApiError::Invalid(format!(
                "Choose 1 to {limit} pages in this document"
            )));
        }
        let runner = Ocr::new(paths, docs, |c| Client::new(c, Timeouts::default()));
        runner.use_connection(spec.model.into(), Some(conn), spec.in_flight);
        Ok((runner, doc.id))
    }

    pub(crate) fn study_file(&self, name: &str) -> PathBuf {
        self.benchmark.with_file_name("v2").join(name)
    }

    /// The server is stopping: pages in flight wait again (saved in
    /// `jobs.json`), and the event streams end.
    pub fn shutdown(&self) {
        self.ocr.shutdown();
        self.stopping.cancel();
    }

    /// Cancelled when the server stops (ends the event streams).
    pub fn stopping(&self) -> CancellationToken {
        self.stopping.clone()
    }

    pub fn status(&self) -> OcrStatus {
        self.ocr.status()
    }

    /// The settings, with the engine reading pages now.
    pub fn settings(&self) -> SettingsBody {
        SettingsBody {
            engine: self.engines.current(),
            ..self.settings.get()
        }
    }

    /// Save notes into `dir` from now on.
    pub fn choose_folder(&self, dir: &str) -> ApiResult<SettingsBody> {
        self.settings.put(dir)
    }

    /// A cached figure's file (see `Cache::figure`).
    pub fn figure(&self, key: &str, settings: &str, name: &str) -> Option<PathBuf> {
        self.ocr.figure(key, settings, name)
    }

    // ---- the engine ----

    /// Every engine, with whether it has a connection saved.
    pub fn engines(&self) -> Vec<EngineInfo> {
        self.engines.list()
    }

    /// Read pages with `engine` from now on, and remember it.
    pub fn use_engine(&self, engine: Engine) -> ApiResult<OcrStatus> {
        let _guard = self.library.lock();
        if self.engines.current() != engine && self.ocr.converting() {
            return Err(ApiError::Invalid(
                "Finish or stop background conversion before changing models".into(),
            ));
        }
        self.engines.select(&self.ocr, engine);
        self.settings.set_engine(engine)?;
        Ok(self.ocr.status())
    }

    /// Connect the engine in use to the server at `url` with `key`.
    pub async fn connect(&self, url: &str, key: &str) -> ApiResult<OcrStatus> {
        self.engines.connect(&self.ocr, url, key).await?;
        Ok(self.ocr.status())
    }

    // ---- documents ----

    fn doc(&self, id: &str) -> ApiResult<DocMeta> {
        self.docs
            .get(id)
            .ok_or_else(|| ApiError::NotFound(format!("document {id}")))
    }

    /// Every document, newest first.
    pub fn list(&self) -> Vec<Doc> {
        self.docs.list().into_iter().map(|d| self.view(d)).collect()
    }

    fn view(&self, meta: DocMeta) -> Doc {
        let job = self.ocr.job(&meta.id);
        let progress = job.as_ref().filter(|j| j.running).map(|j| JobProgress {
            done: j.done,
            total: j.total,
        });
        let current = self.engines.current();
        let done = if !self.native.of(&meta.id).is_empty()
            || self
                .choices
                .lock()
                .join(format!("{}-{}.json", meta.id, self.ocr.settings()))
                .exists()
        {
            self.page_index(&meta.id).map_or(0, |i| i.done.len() as u32)
        } else {
            self.ocr.done(&meta.id)
        };
        let conversions = self.doc_conversions(&meta, current, done);
        Doc {
            done,
            running: progress.is_some(),
            failed: job.map_or(0, |j| j.failed),
            job: progress,
            id: meta.id,
            name: meta.name,
            pages: meta.pages,
            added_at: meta.added_at,
            conversions: (!conversions.is_empty()).then_some(conversions),
        }
    }

    fn doc_conversions(
        &self,
        meta: &DocMeta,
        current: Engine,
        current_done: u32,
    ) -> Vec<DocConversion> {
        let mut models = meta.models.clone();
        if models.is_empty() && self.scanned.lock().insert(meta.id.clone()) {
            let mut found: Vec<(Engine, u32)> = crate::engine::ENGINES
                .iter()
                .filter_map(|spec| {
                    let count = self.ocr.done_for(&meta.id, spec.id);
                    (count > 0).then_some((spec.id, count))
                })
                .collect();
            found.sort_by_key(|a| std::cmp::Reverse(a.1));
            models = found.into_iter().map(|(e, _)| e).collect();
            if !models.is_empty() {
                self.docs.seed_models(&meta.id, models.clone());
            }
        }
        if current_done > 0 && !models.contains(&current) && self.ocr.done(&meta.id) > 0 {
            models.insert(0, current);
            self.docs.record_model(&meta.id, current);
        }
        let mut out = Vec::with_capacity(models.len());
        for engine in models {
            let count = if engine == current {
                self.ocr.done(&meta.id)
            } else {
                self.ocr.done_for(&meta.id, engine)
            };
            if count > 0 {
                out.push(DocConversion {
                    engine,
                    done: count,
                });
            }
        }
        out
    }

    /// Warm only the selected engine when the imported PDF needs OCR.
    pub fn add(&self, name: &str, bytes: &[u8]) -> ApiResult<Doc> {
        let _guard = self.library.lock();
        let meta = self
            .docs
            .add(name, bytes, |file| self.ocr.page_count(file, bytes))?;
        let doc = self.view(meta);
        if doc.done < doc.pages && self.warming().0 {
            self.ocr.prewarm();
        }
        Ok(doc)
    }

    /// Delete a document: its job stops and its PDF goes; its cached pages
    /// and edits stay, for the same PDF added again.
    pub fn delete(&self, id: &str) -> ApiResult<()> {
        let _guard = self.library.lock();
        self.doc(id)?;
        self.ocr.stop_doc(id);
        self.docs.remove(id)
    }

    /// A document's events (see `Ocr::subscribe`).
    pub fn events(&self, id: &str) -> ApiResult<Subscription> {
        self.doc(id)?;
        Ok(self.ocr.subscribe(id))
    }

    pub fn pdf(&self, id: &str) -> ApiResult<PathBuf> {
        self.doc(id)?;
        self.docs.file(id)
    }

    // ---- pages ----

    pub(crate) fn warming(&self) -> (bool, bool) {
        let locked = std::env::var("ASTER_PREWARM").as_deref() == Ok("0");
        (!locked && !self.prewarm.exists(), locked)
    }

    pub(crate) fn set_warming(&self, enabled: bool) -> ApiResult<(bool, bool)> {
        let _guard = self.library.lock();
        if enabled {
            if self.prewarm.try_exists()? {
                std::fs::remove_file(&self.prewarm)?;
            }
        } else {
            crate::files::write_atomic(&self.prewarm, b"off")?;
        }
        Ok(self.warming())
    }

    fn text_page(&self, id: &str, n: u32) -> Option<OcrPage> {
        Some(OcrPage {
            page: n,
            md: self.native.of(id).md(n)?.to_owned(),
            fig_base: format!("/api/docs/{id}/text/"),
            ms: 0,
            tokens: 0,
            truncated: false,
            boxes: vec![],
            edited: false,
            engine: None,
        })
    }

    pub(crate) fn extract(&self, id: &str, n: u32, md: &str) -> ApiResult<OcrPage> {
        let _guard = self.library.lock();
        if n == 0
            || n > self.doc(id)?.pages
            || md.trim().is_empty()
            || self.ocr.job(id).is_some_and(|j| j.running)
            || self.page(id, n)?.is_some()
            || self.edits.of(id).md(n).is_some()
        {
            return Err(ApiError::Invalid(
                "Choose an unread page with embedded text and no active job".into(),
            ));
        }
        self.native.put(id, n, md)?;
        self.text_page(id, n)
            .ok_or_else(|| ApiError::Io("Failed to save extracted text".into()))
    }

    pub(crate) fn history(&self, id: &str, n: u32) -> ApiResult<Vec<Version>> {
        if n == 0 || n > self.doc(id)?.pages {
            return Err(ApiError::Invalid("Invalid page".into()));
        }
        let file = self.versions.join(id).join(format!("{n}.json"));
        if !file.try_exists()? {
            return Ok(vec![]);
        }
        serde_json::from_slice(&std::fs::read(file)?).map_err(|e| ApiError::Io(e.to_string()))
    }

    fn remember(&self, id: &str, p: OcrPage) -> ApiResult<()> {
        let n = p.page;
        let mut history = self.history(id, n)?;
        let origin = if p.edited {
            "Edit"
        } else if p.fig_base.ends_with("/text/") {
            "PDF text"
        } else {
            self.choices(id)?
                .get(&n)
                .copied()
                .unwrap_or(self.engines.current())
                .spec()
                .note_label
        };
        if history
            .last()
            .is_some_and(|v| v.md == p.md && v.origin == origin)
        {
            return Ok(());
        }
        history.push(Version {
            md: p.md,
            origin: origin.to_string(),
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        });
        crate::files::write_json(&self.versions.join(id).join(format!("{n}.json")), &history)?;
        Ok(())
    }

    fn read_choices(path: &std::path::Path) -> ApiResult<BTreeMap<u32, Engine>> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| ApiError::Io(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.into()),
        }
    }

    pub(crate) fn choices(&self, id: &str) -> ApiResult<BTreeMap<u32, Engine>> {
        self.doc(id)?;
        Self::read_choices(
            &self
                .choices
                .lock()
                .join(format!("{id}-{}.json", self.ocr.settings())),
        )
    }

    fn update_choices(&self, id: &str, pages: &[u32], engine: Option<Engine>) -> ApiResult<()> {
        let dir = self.choices.lock();
        let settings = self.ocr.settings();
        let path = dir.join(format!("{id}-{settings}.json"));
        let mut map = Self::read_choices(&path)?;
        let mut changed = false;
        for &n in pages {
            if let Some(e) = engine.filter(|e| settings_hash(e.spec().model) != settings) {
                changed |= map.insert(n, e) != Some(e);
            } else {
                changed |= map.remove(&n).is_some();
            }
        }
        if changed {
            crate::files::write_json(&path, &map)?;
        }
        Ok(())
    }

    pub(crate) async fn alternative(
        &self,
        id: &str,
        n: u32,
        engine: Engine,
        region: Option<[u32; 4]>,
    ) -> ApiResult<OcrPage> {
        self.doc(id)?;
        let conn = crate::ocr::config::load(&self.connections.join(engine.spec().file));
        self.ocr.alternative(id, n, engine, conn, region).await
    }

    pub(crate) fn choose(
        &self,
        id: &str,
        n: u32,
        engine: Engine,
        base: Engine,
    ) -> ApiResult<OcrPage> {
        let _guard = self.library.lock();
        self.doc(id)?;
        if self.engines.current() != base || self.ocr.job(id).is_some_and(|j| j.running) {
            return Err(ApiError::Invalid(
                "Finish the current run and reopen the document".into(),
            ));
        }
        if self.edits.of(id).md(n).is_some() {
            return Err(ApiError::Invalid(
                "Keep or revert the manual edit first".into(),
            ));
        }
        let settings = settings_hash(engine.spec().model);
        let (_, key, hit) = self
            .ocr
            .cached_range(id, n, n, &settings)?
            .pop()
            .ok_or_else(|| ApiError::Invalid("Read this page first".into()))?;
        if let Some(old) = self.page(id, n)?
            && old.md != hit.md
        {
            self.remember(id, old)?;
        }
        self.update_choices(id, &[n], Some(engine))?;
        self.docs.record_model(id, engine);
        Ok(page_of(n, &key, &settings, Arc::unwrap_or_clone(hit)))
    }

    pub fn page_index(&self, id: &str) -> ApiResult<PageIndex> {
        self.doc(id)?;
        let edits = self.edits.of(id);
        let mut index = PageIndex::default();
        let mut flags = self.ocr.page_flags(id)?;
        let choices = self.choices(id)?;
        let native = self.native.of(id);
        if !choices.is_empty() || !native.is_empty() {
            let mut merged: BTreeMap<_, _> = flags.into_iter().collect();
            if !choices.is_empty() {
                merged.retain(|n, _| !choices.contains_key(n));
                merged.extend(self.ocr.chosen_flags(id, &choices)?);
            }
            for n in native.numbers() {
                merged.entry(n).or_insert(false);
            }
            flags = merged.into_iter().collect();
        }
        for (page, truncated) in flags {
            index.done.push(page);
            if truncated {
                index.truncated.push(page);
            }
            if edits.md(page).is_some() {
                index.edited.push(page);
            }
        }
        Ok(index)
    }

    /// A document's cached pages as the reader sees them (edits applied).
    /// Never touches the network.
    pub fn pages(&self, id: &str, range: Option<(u32, u32)>) -> ApiResult<Vec<OcrPage>> {
        let doc = self.doc(id)?;
        let edits = self.edits.of(id);
        let (from, to) = range.unwrap_or((1, doc.pages));
        let choices = self.choices(id)?;
        let mut result: Vec<OcrPage> = if choices.is_empty() {
            match range {
                Some(_) => self.ocr.pages_in(id, from, to)?,
                None => self.ocr.pages(id)?,
            }
        } else {
            let settings = self.ocr.settings();
            self.ocr
                .selected(id, from, to, &choices)?
                .into_iter()
                .map(|(n, key, hit)| {
                    let hash = choices.get(&n).map(|e| settings_hash(e.spec().model));
                    page_of(
                        n,
                        &key,
                        hash.as_deref().unwrap_or(&settings),
                        Arc::unwrap_or_clone(hit),
                    )
                })
                .collect()
        };
        let native = self.native.of(id);
        if !native.is_empty() {
            let have: std::collections::HashSet<_> = result.iter().map(|p| p.page).collect();
            result.extend(
                native
                    .numbers()
                    .filter(|n| (from..=to).contains(n) && !have.contains(n))
                    .filter_map(|n| self.text_page(id, n)),
            );
            result.sort_unstable_by_key(|p| p.page);
        }
        Ok(result.into_iter().map(|p| edits.apply(p)).collect())
    }

    pub fn page(&self, id: &str, n: u32) -> ApiResult<Option<OcrPage>> {
        if !self.choices(id)?.contains_key(&n) {
            return Ok(self
                .ocr
                .page(id, n)?
                .or_else(|| self.text_page(id, n))
                .map(|p| self.edits.of(id).apply(p)));
        }
        Ok(self.pages(id, Some((n, n)))?.pop())
    }

    fn done_page(&self, id: &str, n: u32) -> ApiResult<OcrPage> {
        if n == 0 || n > self.doc(id)?.pages {
            return Err(ApiError::NotFound(format!("page {n} isn't done")));
        }
        let settings = self
            .choices(id)?
            .get(&n)
            .map_or_else(|| self.ocr.settings(), |e| settings_hash(e.spec().model));
        self.ocr
            .cached_range(id, n, n, &settings)?
            .pop()
            .map(|(_, key, hit)| page_of(n, &key, &settings, Arc::unwrap_or_clone(hit)))
            .or_else(|| self.text_page(id, n))
            .ok_or_else(|| ApiError::NotFound(format!("page {n} isn't done")))
    }

    /// Keep `md` as page `n`'s markdown, in place of the model's.
    pub fn edit(&self, id: &str, n: u32, md: &str) -> ApiResult<OcrPage> {
        let _guard = self.library.lock();
        let page = self.done_page(id, n)?;
        self.remember(id, self.edits.of(id).apply(page.clone()))?;
        self.edits.put(id, n, md)?;
        Ok(edits::edited(page, md.to_owned()))
    }

    /// Page `n` back to the model's markdown.
    pub fn drop_edit(&self, id: &str, n: u32) -> ApiResult<OcrPage> {
        let _guard = self.library.lock();
        let page = self.done_page(id, n)?;
        self.remember(id, self.edits.of(id).apply(page.clone()))?;
        self.edits.remove(id, n)?;
        Ok(page)
    }

    pub fn storage(&self, clear: bool) -> ApiResult<crate::ocr::cache::Storage> {
        let _guard = self.library.lock();
        let mut live = std::collections::HashSet::new();
        for doc in self.docs.list() {
            live.extend(self.ocr.keys(&doc.id)?.iter().cloned());
        }
        self.ocr.storage(&live, clear)
    }

    pub fn readings(&self, id: &str, n: u32) -> ApiResult<Vec<(Engine, OcrPage)>> {
        if n == 0 || n > self.doc(id)?.pages {
            return Err(ApiError::Invalid("Invalid page".into()));
        }
        let mut results = Vec::new();
        for spec in &crate::engine::ENGINES {
            let hash = settings_hash(spec.model);
            if let Some((_, key, hit)) = self.ocr.cached_range(id, n, n, &hash)?.pop() {
                results.push((spec.id, page_of(n, &key, &hash, Arc::unwrap_or_clone(hit))));
            }
        }
        Ok(results)
    }

    pub fn batch(&self, ids: &[String], schedule: crate::ocr::queue::Schedule) -> ApiResult<usize> {
        let _guard = self.library.lock();
        if ids.is_empty() || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err(ApiError::Invalid("Choose distinct documents".into()));
        }
        let mut work = Vec::new();
        for id in ids {
            let doc = self.doc(id)?;
            let done = self.page_index(id)?.done;
            let edits = self.edits.of(id);
            let pages = (1..=doc.pages)
                .filter(|n| done.binary_search(n).is_err() && edits.md(*n).is_none())
                .collect();
            work.push((id.clone(), pages));
        }
        self.ocr.batch(work, schedule)
    }

    // ---- jobs ----

    /// Run `pages` of a document (`again`: read done pages again). Their
    /// edits are dropped once the job has started (the UI asks first).
    pub fn run(
        &self,
        id: &str,
        pages: &[u32],
        again: bool,
        engine: Option<Engine>,
    ) -> ApiResult<()> {
        let _guard = self.library.lock();
        let doc = self.doc(id)?;
        if pages.is_empty() {
            return Err(ApiError::Invalid("no pages given".into()));
        }
        if let Some(bad) = pages.iter().find(|&&p| p == 0 || p > doc.pages) {
            return Err(ApiError::Invalid(format!(
                "there is no page {bad} (the PDF has {})",
                doc.pages
            )));
        }
        if let Some(engine) = engine {
            if again || self.ocr.job(id).is_some_and(|job| job.running) {
                return Err(ApiError::Invalid(
                    "Finish or stop the current conversion first".into(),
                ));
            }
            let done = self.page_index(id)?.done;
            let edits = self.edits.of(id);
            if pages
                .iter()
                .any(|n| done.binary_search(n).is_ok() || edits.md(*n).is_some())
            {
                return Err(ApiError::Invalid(
                    "The selection changed. Reopen Convert.".into(),
                ));
            }
            let conn = crate::ocr::config::load(&self.connections.join(engine.spec().file))
                .ok_or(ApiError::NotConnected)?;
            // The choice only selects a cache namespace. A page is still
            // unread until a result exists there, including after Stop.
            self.update_choices(id, pages, Some(engine))?;
            if let Err(e) = self.ocr.start_preset(id, pages, engine, conn) {
                self.update_choices(id, pages, None)?;
                return Err(e);
            }
            return Ok(());
        }
        let choices = self.choices(id)?;
        let pinned: std::collections::BTreeSet<_> = if choices.is_empty() || again {
            Default::default()
        } else {
            self.ocr
                .chosen_flags(id, &choices)?
                .into_iter()
                .map(|(n, _)| n)
                .collect()
        };
        let native = self.native.of(id);
        let pending: Vec<_> = pages
            .iter()
            .copied()
            .filter(|n| !pinned.contains(n) && (again || native.md(*n).is_none()))
            .collect();
        let pages = pending.as_slice();
        if pages.is_empty() {
            return Ok(());
        }
        let edited = self.edits.of(id);
        for &n in pages {
            if (again || edited.md(n).is_some() || native.md(n).is_some())
                && let Some(old) = self.page(id, n)?
            {
                self.remember(id, old)?;
            }
        }
        self.ocr.start(id, pages, again)?;
        if !choices.is_empty() {
            self.update_choices(id, pages, None)?;
        }
        pages.iter().try_for_each(|&p| self.edits.remove(id, p))
    }

    /// The reader is looking at `page`: its job does it next.
    pub fn focus(&self, id: &str, page: u32, preview: bool) -> ApiResult<()> {
        self.doc(id)?;
        self.ocr.focus(id, page, preview);
        Ok(())
    }

    pub fn stop(&self, id: &str) -> ApiResult<()> {
        self.doc(id)?;
        self.ocr.stop_doc(id);
        Ok(())
    }

    // ---- saving ----

    /// Save a document (or part of it) as a note, and open it in Orchid,
    /// also when nothing was written: Save is how the note is reached.
    pub fn save(&self, id: &str, req: SaveRequest) -> ApiResult<SaveReply> {
        let doc = self.doc(id)?;
        let mut folder = match req.folder.as_deref().map(str::trim) {
            Some(f) if !f.is_empty() => settings::folder(f)?,
            _ => settings::folder(&self.settings.get().output_dir)?,
        };
        if req
            .folder
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
            && folder.join("Books").is_dir()
        {
            folder = folder.join("Books");
        }
        let [from, to] = req.pages.unwrap_or([1, doc.pages]);
        if from == 0 || from > to || to > doc.pages {
            return Err(ApiError::Invalid(format!(
                "pages {from}–{to} aren't in the PDF (it has {})",
                doc.pages
            )));
        }
        let (mut key, mut name) = save::note_of(id, &doc.name, req.pages.map(|_| (from, to)));
        if let Some(title) = &req.chapter {
            name = save::note_of(id, title, None).1;
            key.push_str(&format!("-{}", blake3::hash(name.as_bytes()).to_hex()));
        }
        let choices = self.choices(id)?;
        let mut cached = self.ocr.for_export(id, from, to, &choices)?;
        let native = self.native.of(id);
        let original = cached.len();
        if !native.is_empty() {
            let have: std::collections::HashSet<_> = cached.iter().map(|p| p.0).collect();
            for n in native
                .numbers()
                .filter(|n| (from..=to).contains(n) && !have.contains(n))
            {
                let hit = crate::ocr::cache::CachedPage {
                    unmeasured: false,
                    md: native.md(n).unwrap().to_owned(),
                    dir: self.versions.join(id).join("text"),
                    meta: Default::default(),
                };
                cached.push((n, Arc::from("text"), Arc::new(hit)));
            }
            cached.sort_unstable_by_key(|p| p.0);
        }
        if !req.only_done {
            // `cached` holds only pages in from..=to, each once.
            let missing = (to - from + 1) as usize - cached.len();
            if missing > 0 {
                return Err(ApiError::Incomplete(format!(
                    "{missing} of {} pages aren't done",
                    to - from + 1
                )));
            }
        }
        if cached.is_empty() {
            return Err(ApiError::Invalid("no pages are done yet".into()));
        }
        let edits = self.edits.of(id);
        let mut pages: Vec<save::Page<'_>> = cached
            .iter()
            .map(|(page, _, hit)| save::Page {
                page: *page,
                md: edits.md(*page).unwrap_or(&hit.md),
                figures: &hit.dir,
            })
            .collect();
        let transformed = save::prepare(&pages, req.cleanup, &req.continuations, &req.joins)?;
        for p in &mut pages {
            if let Some(md) = transformed.get(&p.page) {
                p.md = md;
            }
        }
        let mut joined = BTreeMap::new();
        for (&n, rule) in req.joins.iter().rev() {
            if n < from || n >= to || rule.indent > 32 {
                return Err(ApiError::Invalid("Invalid code join".into()));
            }
            let l = pages
                .iter()
                .find(|p| p.page == n)
                .ok_or_else(|| ApiError::Invalid("Missing page".into()))?;
            let r = pages
                .iter()
                .find(|p| p.page == n + 1)
                .ok_or_else(|| ApiError::Invalid("Missing continuation".into()))?;
            let right = joined.remove(&(n + 1)).unwrap_or_else(|| r.md.to_string());
            let (a, b) = save::join_code(l.md, &right, rule)?;
            joined.insert(n, a);
            joined.insert(n + 1, b);
        }
        for p in &mut pages {
            if let Some(md) = joined.get(&p.page) {
                p.md = md;
            }
        }
        if let Some(template) = &req.template
            && (template.len() > 16384 || template.matches("{{content}}").count() != 1)
        {
            return Err(ApiError::Invalid(
                "Use {{content}} exactly once in a template up to 16 KiB".into(),
            ));
        }
        let file = self.docs.file(id)?;
        let ocr = if original == 0 {
            "pdf-text"
        } else if original < cached.len() {
            "mixed"
        } else {
            let current = self.engines.current();
            let mut used = cached
                .iter()
                .map(|(n, _, _)| choices.get(n).copied().unwrap_or(current));
            let first = used.next().unwrap_or(current);
            if used.all(|e| e == first) {
                first.spec().note_label
            } else {
                "mixed"
            }
        };
        let source = save::Source {
            file: &file,
            source_links: req.source_links,
            template: req.template.as_deref(),
            pdf: &doc.name,
            ocr,
        };
        let saved = self
            .saves
            .save(&key, &name, &folder, source, &pages, req.mode)?;
        let reply = SaveReply {
            open_url: save::open_url(&saved.path),
            path: saved.path.display().to_string(),
            unchanged: saved.unchanged,
        };
        if self.open_notes && req.chapter.is_none() {
            open_in_orchid(reply.open_url.clone());
        }
        Ok(reply)
    }
}

/// Open `url` (a note's `orchid://` link) with the system's opener, in the
/// background. A failure is only logged: the "Saved." toast links the note too.
fn open_in_orchid(url: String) {
    const OPENER: &str = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    tokio::spawn(async move {
        match tokio::process::Command::new(OPENER)
            .arg(&url)
            .status()
            .await
        {
            Ok(s) if s.success() => {}
            Ok(s) => crate::log!("can't open the note in Orchid ({s})"),
            Err(e) => crate::log!("can't open the note in Orchid: {e}"),
        }
    });
}
