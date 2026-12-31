//! The on-disk cache of OCR'd pages.
//!
//! Each finished page is stored under `root/<key>/<settings>/`: `page.md` (the
//! markdown), `meta.json` (timing, token counts and block boxes) and one file
//! per figure. The key identifies the page's content, the settings hash
//! identifies how it was OCR'd, so a page is never sent to the model twice for
//! the same settings.
//!
//! Writes go into `root/.staging/<unique>/` first and are then renamed into
//! place, so a crash never leaves a half-written page where a reader would find
//! it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::BlockBox;
use super::indent;
use super::is_settings_hash;
use super::misread;
use super::pdf::is_key;
use super::post::{figure_number, tidy_math};
use crate::files::write_atomic;

const STAGING: &str = ".staging";
const PAGE_FILE: &str = "page.md";
const META_FILE: &str = "meta.json";
/// What the PDF corrects in the code (`Indents`), beside the model's own
/// text: `page.md` is never changed.
const INDENT_FILE: &str = "indent.json";
/// Raised when `indent` or `misread` corrects differently, so pages are measured again.
const INDENT_VERSION: u32 = 3;
/// The equations taken from another model's reading (`Equations`), kept the
/// same way.
const MATHS_FILE: &str = "maths.json";

/// Counts staging directories, so two writes in one process never share one.
static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

/// Numbers recorded next to a page's markdown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub ms: u32,
    pub tokens: u32,
    pub truncated: bool,
    /// Where each block's lines came from; none for pages cached before boxes
    /// were kept.
    #[serde(default)]
    pub boxes: Vec<BlockBox>,
    /// The model identifier that produced this page, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// What the PDF says about a page's code.
#[derive(Serialize, Deserialize)]
struct Indents {
    version: u32,
    /// The hash of the text it was measured for (the page can be read again).
    hash: String,
    #[serde(flatten)]
    fixes: Fixes,
}

/// What another reading of the page changes in its equations (see `maths`).
#[derive(Serialize, Deserialize)]
struct Equations {
    /// The hash of the model's text they were matched to.
    hash: String,
    /// `(line, text)` for each line replaced. None: the readings agree.
    lines: Vec<(u32, String)>,
}

/// The lines of a page's code that the PDF corrects.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Fixes {
    /// `(line, spaces)` for each indent that changes.
    pub lines: Vec<(u32, u32)>,
    /// `(line, text)` for each line with misread characters, before its indent
    /// changes.
    pub text: Vec<(u32, String)>,
}

impl Fixes {
    fn apply(&self, md: &str) -> String {
        indent::apply(&misread::apply(md, &self.text), &self.lines)
    }
}

/// A page read back from the cache.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedPage {
    pub md: String,
    /// It has code that has not been checked against the PDF yet.
    pub unmeasured: bool,
    /// The page's directory, where its figures are.
    pub dir: PathBuf,
    pub meta: Meta,
}

#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
}

#[derive(Default, Serialize)]
pub struct Storage {
    pub entries: u64,
    pub bytes: u64,
    pub unused: u64,
    pub reclaimed: u64,
}

impl Cache {
    pub fn storage(
        &self,
        live: &std::collections::HashSet<String>,
        clear: bool,
    ) -> io::Result<Storage> {
        let mut stats = Storage::default();
        if !self.root.try_exists()? {
            return Ok(stats);
        }
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let key = entry.file_name().to_string_lossy().into_owned();
            if !is_key(&key) || !entry.file_type()?.is_dir() {
                continue;
            }
            let unused = !live.contains(&key);
            for variant in fs::read_dir(entry.path())? {
                let variant = variant?;
                if !variant.file_type()?.is_dir()
                    || !is_settings_hash(&variant.file_name().to_string_lossy())
                {
                    continue;
                }
                let mut bytes = 0;
                let mut safe = true;
                for file in fs::read_dir(variant.path())? {
                    let file = file?;
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    if !file.file_type()?.is_file()
                        || !(name == META_FILE
                            || name == INDENT_FILE
                            || name == MATHS_FILE
                            || name == PAGE_FILE
                            || figure_number(&name).is_some())
                    {
                        safe = false;
                        continue;
                    }
                    bytes += file.metadata()?.len();
                }
                if unused && safe {
                    if clear {
                        fs::remove_dir_all(variant.path())?;
                        stats.reclaimed += bytes;
                        continue;
                    }
                    stats.unused += bytes;
                }
                stats.entries += 1;
                stats.bytes += bytes;
            }
        }
        Ok(stats)
    }

    /// Staging leftovers from an earlier crash are removed, since nothing
    /// reads them.
    pub fn new(root: PathBuf) -> Cache {
        let _ = fs::remove_dir_all(root.join(STAGING));
        Cache { root }
    }

    /// None when the page is missing or its markdown or metadata can't be
    /// read.
    pub fn get(&self, key: &str, settings: &str) -> Option<CachedPage> {
        read_page(&self.root.join(key).join(settings))
    }

    /// Only after page_flags has validated the metadata. Export never uses boxes.
    pub fn export(&self, key: &str, settings: &str) -> Option<CachedPage> {
        let dir = self.root.join(key).join(settings);
        let (md, unmeasured) = read_markdown(&dir)?;
        Some(CachedPage {
            md,
            unmeasured,
            dir,
            meta: Meta::default(),
        })
    }

    /// Keep the PDF's corrections to `page` (just read, still unmeasured), and
    /// put them in its text.
    pub fn measured(&self, page: &mut CachedPage, fixes: Fixes) {
        let indents = Indents {
            version: INDENT_VERSION,
            hash: text_hash(&page.md),
            fixes,
        };
        // Not kept (a full disk, say): the page is measured again next time.
        if let Ok(json) = serde_json::to_vec(&indents) {
            let _ = write_atomic(&page.dir.join(INDENT_FILE), &json);
        }
        page.md = indents.fixes.apply(&page.md);
        page.unmeasured = false;
    }

    /// Whether the page's equations have been checked against another reading.
    pub fn equations_checked(&self, key: &str, settings: &str) -> bool {
        let dir = self.root.join(key).join(settings);
        read_own(&dir).is_some_and(|md| read_equations(&dir, &md).is_some())
    }

    /// Take these lines of the page's equations from another reading, and give
    /// the page as it is now.
    pub fn take_equations(
        &self,
        key: &str,
        settings: &str,
        lines: Vec<(u32, String)>,
    ) -> io::Result<CachedPage> {
        let dir = self.root.join(key).join(settings);
        let gone = || io::Error::from(io::ErrorKind::NotFound);
        let hash = text_hash(&read_own(&dir).ok_or_else(gone)?);
        let json = serde_json::to_vec(&Equations { hash, lines }).map_err(io::Error::other)?;
        write_atomic(&dir.join(MATHS_FILE), &json)?;
        read_page(&dir).ok_or_else(gone)
    }

    pub fn truncated(&self, key: &str, settings: &str) -> Option<bool> {
        #[derive(Deserialize)]
        struct Flags {
            truncated: bool,
        }
        let dir = self.root.join(key).join(settings);
        if !dir.join(PAGE_FILE).is_file() {
            return None;
        }
        let meta = fs::read(dir.join(META_FILE)).ok()?;
        Some(serde_json::from_slice::<Flags>(&meta).ok()?.truncated)
    }

    /// Store a page under `key` and `settings`, with its figures as `(file name,
    /// bytes)` pairs. If the page is already cached, the existing copy is kept
    /// and returned unchanged.
    pub fn put(
        &self,
        key: &str,
        settings: &str,
        md: &str,
        meta: &Meta,
        figures: &[(String, Vec<u8>)],
    ) -> io::Result<CachedPage> {
        let dest = self.root.join(key).join(settings);
        if let Some(existing) = read_page(&dest) {
            return Ok(existing);
        }
        self.write(key, &dest, md, meta, figures, place)
    }

    /// Store a page under `key` and `settings` like `put`, but over the page
    /// cached there, if any (a page read again). The old copy is moved aside
    /// first and removed after, so a reader finds one or the other, or for a
    /// moment none.
    pub fn put_over(
        &self,
        key: &str,
        settings: &str,
        md: &str,
        meta: &Meta,
        figures: &[(String, Vec<u8>)],
    ) -> io::Result<CachedPage> {
        let dest = self.root.join(key).join(settings);
        let aside = self.staging_dir()?;
        let replace = |stage: &Path, dest: &Path, md: &str, meta: &Meta| {
            // `aside` is empty, so a directory renames onto it.
            match fs::rename(dest, &aside) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            place(stage, dest, md, meta)
        };
        let result = self.write(key, &dest, md, meta, figures, replace);
        let _ = fs::remove_dir_all(&aside);
        result
    }

    fn write(
        &self,
        key: &str,
        dest: &Path,
        md: &str,
        meta: &Meta,
        figures: &[(String, Vec<u8>)],
        into: impl FnOnce(&Path, &Path, &str, &Meta) -> io::Result<CachedPage>,
    ) -> io::Result<CachedPage> {
        if let Some((name, _)) = figures.iter().find(|(name, _)| !is_plain_name(name)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("figure name {name:?} is not a plain file name"),
            ));
        }

        let stage = self.staging_dir()?;
        let result = write_stage(&stage, md, meta, figures).and_then(|()| {
            fs::create_dir_all(self.root.join(key))?;
            into(&stage, dest, md, meta)
        });
        // After a successful rename the staging dir is already gone.
        let _ = fs::remove_dir_all(&stage);
        result
    }

    /// Whether the page for `key` under `settings` looks cached, from its
    /// metadata file being there (cheaper than `get`, which reads both files).
    /// A page is put in place whole, its directory renamed in, so one file
    /// is enough; this is called for every page of every document listed.
    pub fn has(&self, key: &str, settings: &str) -> bool {
        self.root.join(key).join(settings).join(META_FILE).is_file()
    }

    /// The file of figure `name` of the page cached under `key` and
    /// `settings`: None unless all three are well formed (hex names, a
    /// `fig<N>.png` file name), so nothing outside a page directory, and
    /// nothing but a figure, can be named, and unless the file is there.
    pub fn figure_path(&self, key: &str, settings: &str, name: &str) -> Option<PathBuf> {
        if !(is_key(key) && is_settings_hash(settings) && figure_number(name).is_some()) {
            return None;
        }
        Some(self.root.join(key).join(settings).join(name))
    }

    #[cfg(test)]
    pub fn figure(&self, key: &str, settings: &str, name: &str) -> Option<PathBuf> {
        let file = self.figure_path(key, settings, name)?;
        file.is_file().then_some(file)
    }

    fn staging_dir(&self) -> io::Result<PathBuf> {
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = self
            .root
            .join(STAGING)
            .join(format!("{}-{seq}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

fn text_hash(md: &str) -> String {
    blake3::hash(md.as_bytes()).to_hex()[..16].to_string()
}

fn has_code(md: &str) -> bool {
    md.contains("```") || md.contains("~~~")
}

/// A page's text as its own model read it.
fn read_own(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join(PAGE_FILE)).ok()?;
    Some(if text.contains(['$', '\\']) {
        tidy_math(&text)
    } else {
        text
    })
}

/// What another reading changes in `md`, the page's own text, if one was made.
fn read_equations(dir: &Path, md: &str) -> Option<Vec<(u32, String)>> {
    let json = fs::read(dir.join(MATHS_FILE)).ok()?;
    let found: Equations = serde_json::from_slice(&json).ok()?;
    (found.hash == text_hash(md)).then_some(found.lines)
}

/// A page's text, and whether its code is still to be measured.
fn read_markdown(dir: &Path) -> Option<(String, bool)> {
    let mut md = read_own(dir)?;
    if md.contains("$$")
        && let Some(lines) = read_equations(dir, &md)
    {
        md = misread::apply(&md, &lines);
    }
    if !has_code(&md) {
        return Some((md, false));
    }
    let indents = fs::read(dir.join(INDENT_FILE))
        .ok()
        .and_then(|json| serde_json::from_slice::<Indents>(&json).ok())
        .filter(|i| i.version == INDENT_VERSION && i.hash == text_hash(&md));
    Some(match indents {
        Some(i) => (i.fixes.apply(&md), false),
        None => (md, true),
    })
}

fn read_page(dir: &Path) -> Option<CachedPage> {
    let (md, unmeasured) = read_markdown(dir)?;
    let meta: Meta = serde_json::from_slice(&fs::read(dir.join(META_FILE)).ok()?).ok()?;
    Some(CachedPage {
        md,
        unmeasured,
        dir: dir.to_path_buf(),
        meta,
    })
}

fn write_stage(
    stage: &Path,
    md: &str,
    meta: &Meta,
    figures: &[(String, Vec<u8>)],
) -> io::Result<()> {
    fs::write(stage.join(PAGE_FILE), md)?;
    let meta_json = serde_json::to_vec(meta).map_err(io::Error::other)?;
    fs::write(stage.join(META_FILE), meta_json)?;
    for (name, bytes) in figures {
        fs::write(stage.join(name), bytes)?;
    }
    Ok(())
}

/// If another writer got `dest` first, its copy is kept. A destination without
/// a readable page is a miss, so it is replaced.
fn place(stage: &Path, dest: &Path, md: &str, meta: &Meta) -> io::Result<CachedPage> {
    let page = || CachedPage {
        md: md.to_string(),
        unmeasured: has_code(md),
        dir: dest.to_path_buf(),
        meta: meta.clone(),
    };
    match fs::rename(stage, dest) {
        Ok(()) => Ok(page()),
        Err(err) => {
            if let Some(existing) = read_page(dest) {
                return Ok(existing);
            }
            if !dest.exists() {
                return Err(err);
            }
            fs::remove_dir_all(dest)?;
            fs::rename(stage, dest)?;
            Ok(page())
        }
    }
}

/// True for a single file name that can't escape its page directory and doesn't
/// collide with the page's own files.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\'])
        && name != "."
        && name != ".."
        && name != PAGE_FILE
        && name != META_FILE
        && name != INDENT_FILE
        && name != MATHS_FILE
}

/// Move saved OCR pages from a legacy cache location (`from`) into durable
/// storage (`to`), preserving any variant already present in `to`.
pub fn migrate(from: &Path, to: &Path) -> io::Result<()> {
    if from == to || !from.is_dir() {
        return Ok(());
    }
    if !to.exists() {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let key = entry.file_name();
        let Some(key_str) = key.to_str() else {
            continue;
        };
        if key_str == STAGING || !is_key(key_str) || !entry.file_type()?.is_dir() {
            continue;
        }
        let dst_key = to.join(&key);
        for variant in fs::read_dir(entry.path())? {
            let variant = variant?;
            let settings = variant.file_name();
            let Some(settings_str) = settings.to_str() else {
                continue;
            };
            if !is_settings_hash(settings_str) || !variant.file_type()?.is_dir() {
                continue;
            }
            let src_dir = variant.path();
            let dst_dir = dst_key.join(&settings);
            if dst_dir.exists() {
                continue;
            }
            fs::create_dir_all(&dst_key)?;
            if fs::rename(&src_dir, &dst_dir).is_err() {
                copy_dir_atomic(&src_dir, &dst_dir, to)?;
                let _ = fs::remove_dir_all(&src_dir);
            }
        }
        let _ = fs::remove_dir(entry.path());
    }
    let _ = fs::remove_dir_all(from.join(STAGING));
    let _ = fs::remove_dir(from);
    Ok(())
}

fn copy_dir_atomic(src: &Path, dst: &Path, root: &Path) -> io::Result<()> {
    let staging = root.join(STAGING);
    fs::create_dir_all(&staging)?;
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = staging.join(format!("mig-{}-{seq}", process::id()));
    fs::create_dir_all(&tmp)?;
    let result = (|| -> io::Result<()> {
        for item in fs::read_dir(src)? {
            let item = item?;
            if item.file_type()?.is_file() {
                fs::copy(item.path(), tmp.join(item.file_name()))?;
            }
        }
        fs::rename(&tmp, dst)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> Meta {
        Meta {
            ms: 1200,
            tokens: 345,
            truncated: false,
            boxes: vec![BlockBox {
                line: 0,
                end: 1,
                r#box: [0, 0, 1000, 100],
            }],
            model: None,
        }
    }

    fn figures() -> Vec<(String, Vec<u8>)> {
        vec![("fig-1.png".into(), vec![1, 2, 3])]
    }

    #[test]
    fn cleanup_skips_unrecognized_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path().to_owned());
        let path = tmp.path().join("a".repeat(32)).join("b".repeat(16));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join(PAGE_FILE), "text").unwrap();
        fs::write(path.join("notes.txt"), "keep").unwrap();
        let stats = cache.storage(&Default::default(), true).unwrap();
        assert_eq!(stats.reclaimed, 0);
        assert_eq!(stats.bytes, 4);
        assert!(path.join("notes.txt").exists());
    }

    #[test]
    fn put_then_get() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let put = cache
            .put("key1", "set1", "# Hello", &meta(), &figures())
            .unwrap();
        assert_eq!(put.md, "# Hello");
        assert_eq!(put.meta, meta());

        let got = cache.get("key1", "set1").expect("cached page");
        assert_eq!(got.md, "# Hello");
        assert_eq!(got.meta, meta());
        assert_eq!(got.dir, put.dir);
        assert_eq!(
            std::fs::read(got.dir.join("fig-1.png")).unwrap(),
            vec![1, 2, 3]
        );
        assert!(cache.get("key1", "other-settings").is_none());
        assert!(cache.get("other-key", "set1").is_none());
    }

    #[test]
    fn put_over_existing_keeps_first() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        cache.put("key1", "set1", "first", &meta(), &[]).unwrap();
        let second = cache.put("key1", "set1", "second", &meta(), &[]).unwrap();
        assert_eq!(second.md, "first");
        assert_eq!(cache.get("key1", "set1").unwrap().md, "first");
        let staging = dir.path().join("pages").join(".staging");
        let leftovers = std::fs::read_dir(&staging).unwrap().count();
        assert_eq!(leftovers, 0, "the losing staging dir must be removed");
    }

    #[test]
    fn put_over_replaces_the_page_and_its_figures() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        cache
            .put("key1", "set1", "first", &meta(), &figures())
            .unwrap();
        let second = cache
            .put_over("key1", "set1", "second", &meta(), &[])
            .unwrap();
        assert_eq!(second.md, "second");
        let got = cache.get("key1", "set1").unwrap();
        assert_eq!(got.md, "second");
        assert!(
            !got.dir.join("fig-1.png").exists(),
            "the old figure is gone"
        );
        // Nothing cached yet: it is simply stored.
        let fresh = cache.put_over("key2", "set1", "new", &meta(), &[]).unwrap();
        assert_eq!(fresh.md, "new");
        let staging = dir.path().join("pages").join(".staging");
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
    }

    #[test]
    fn equations_from_another_reading_sit_beside_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let key = "0123456789abcdef0123456789abcdef";
        let settings = "0123456789abcdef";
        let md = "Text\n\n$$a = b$$\n\n```\na\nb\n```";
        let page = cache.put(key, settings, md, &meta(), &[]).unwrap();
        assert!(!cache.equations_checked(key, settings));

        let mut got = cache
            .take_equations(key, settings, vec![(2, "$$a = c$$".into())])
            .unwrap();
        let want = md.replace("= b", "= c");
        assert_eq!(got.md, want);
        assert!(cache.equations_checked(key, settings));
        // The code is still corrected, and both last.
        assert!(got.unmeasured);
        let fixes = Fixes {
            lines: vec![(6, 4)],
            text: Vec::new(),
        };
        cache.measured(&mut got, fixes);
        let read = cache.get(key, settings).unwrap();
        assert_eq!(read.md, want.replace("\nb\n", "\n    b\n"));
        assert!(!read.unmeasured);
        assert_eq!(fs::read_to_string(page.dir.join("page.md")).unwrap(), md);
        // It counts as part of the page when unused pages are cleared.
        assert!(cache.storage(&Default::default(), false).unwrap().unused > 0);

        // Read again, the page has its new text and is checked anew.
        let new = cache
            .put_over(key, settings, "$$x$$", &meta(), &[])
            .unwrap();
        assert_eq!(new.md, "$$x$$");
        assert!(!cache.equations_checked(key, settings));
    }

    #[test]
    fn measured_indents_sit_beside_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let key = "0123456789abcdef0123456789abcdef";
        let settings = "0123456789abcdef";
        let md = "```\na\nb\n```";
        let fixes = || Fixes {
            lines: vec![(2, 4)],
            text: vec![(2, "c".into())],
        };
        let mut page = cache.put(key, settings, md, &meta(), &[]).unwrap();
        assert!(page.unmeasured);
        cache.measured(&mut page, fixes());
        assert_eq!(page.md, "```\na\n    c\n```");
        assert_eq!(cache.get(key, settings).unwrap(), page);
        // The model's own text is as it was, and is back without the file.
        assert_eq!(fs::read_to_string(page.dir.join(PAGE_FILE)).unwrap(), md);
        fs::remove_file(page.dir.join(INDENT_FILE)).unwrap();
        let got = cache.get(key, settings).unwrap();
        assert_eq!((got.md.as_str(), got.unmeasured), (md, true));

        // Indents measured for other text are not used.
        cache.measured(&mut page, fixes());
        fs::write(page.dir.join(PAGE_FILE), "```\nx\ny\n```").unwrap();
        let got = cache.get(key, settings).unwrap();
        assert_eq!((got.md.as_str(), got.unmeasured), ("```\nx\ny\n```", true));

        // The file is one of the app's own, so an unused page can be cleared.
        cache.storage(&Default::default(), true).unwrap();
        assert!(!page.dir.exists());
    }

    #[test]
    fn a_page_without_code_has_nothing_to_measure() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        cache.put("key1", "set1", "Prose.", &meta(), &[]).unwrap();
        assert!(!cache.get("key1", "set1").unwrap().unmeasured);
    }

    #[test]
    fn staging_is_cleared_on_new() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pages");
        let stale = root.join(".staging").join("crashed-write");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("page.md"), "half").unwrap();

        let _cache = Cache::new(root.clone());
        assert!(!root.join(".staging").join("crashed-write").exists());
    }

    #[test]
    fn meta_without_boxes_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let put = cache.put("key1", "set1", "text", &meta(), &[]).unwrap();
        std::fs::write(
            put.dir.join("meta.json"),
            r#"{"ms":7,"tokens":3,"truncated":true}"#,
        )
        .unwrap();
        let got = cache.get("key1", "set1").unwrap();
        assert_eq!((got.meta.ms, got.meta.truncated), (7, true));
        assert!(got.meta.boxes.is_empty());
    }

    #[test]
    fn missing_meta_is_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let put = cache.put("key1", "set1", "text", &meta(), &[]).unwrap();
        std::fs::remove_file(put.dir.join("meta.json")).unwrap();
        assert!(cache.get("key1", "set1").is_none());

        std::fs::write(put.dir.join("meta.json"), "not json").unwrap();
        assert!(cache.get("key1", "set1").is_none());
    }

    #[test]
    fn figure_names_only_a_cached_figure() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let key = "0123456789abcdef0123456789abcdef";
        let settings = "0123456789abcdef";
        let figs = vec![("fig1.png".to_string(), vec![1, 2, 3])];
        cache.put(key, settings, "md", &meta(), &figs).unwrap();
        let file = cache.figure(key, settings, "fig1.png").unwrap();
        assert_eq!(std::fs::read(file).unwrap(), vec![1, 2, 3]);
        // Not there.
        assert!(cache.figure(key, settings, "fig2.png").is_none());
        // Not a figure, or not a plain name.
        for (k, s, n) in [
            (key, settings, "page.md"),
            (key, settings, "meta.json"),
            (key, settings, "../fig1.png"),
            (key, settings, "fig1.png/.."),
            (key, settings, "figx.png"),
            (key, settings, "fig.png"),
            ("..", settings, "fig1.png"),
            (key, "..", "fig1.png"),
            ("../../../../etc", settings, "fig1.png"),
            (&key[..31], settings, "fig1.png"),
        ] {
            assert!(cache.figure(k, s, n).is_none(), "{k} {s} {n}");
        }
    }

    #[test]
    fn cached_pages_have_spaced_inline_maths_tidied_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("pages"));
        let raw = "in this book $ ^{2} $, and $ Hs = (H + H^{T})/2 $";
        cache.put("key1", "set1", raw, &meta(), &[]).unwrap();
        let got = cache.get("key1", "set1").unwrap();
        assert_eq!(got.md, "in this book $^{2}$, and $Hs = (H + H^{T})/2$");
    }

    #[test]
    fn migrate_moves_legacy_pages_without_overwriting_existing() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("cache/pages");
        let durable = dir.path().join("data/pages");
        let k1 = "0123456789abcdef0123456789abcdef";
        let s1 = "0123456789abcdef";
        let s2 = "fedcba9876543210";
        Cache::new(legacy.clone())
            .put(k1, s1, "old-s1", &meta(), &[])
            .unwrap();
        Cache::new(legacy.clone())
            .put(k1, s2, "legacy-s2", &meta(), &[])
            .unwrap();
        Cache::new(durable.clone())
            .put(k1, s1, "newer-s1", &meta(), &[])
            .unwrap();

        migrate(&legacy, &durable).unwrap();
        let dst = Cache::new(durable);
        assert_eq!(dst.get(k1, s1).unwrap().md, "newer-s1");
        assert_eq!(dst.get(k1, s2).unwrap().md, "legacy-s2");
    }
}
