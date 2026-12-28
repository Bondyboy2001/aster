//! The uploaded PDFs.
//!
//! Each PDF is stored once, by content: `<dir>/<id>.pdf`, where the id is the
//! first 16 hex characters of the blake3 hash of its bytes, next to
//! `<dir>/<id>.json` holding its original name, page count and when it was
//! added. Uploading the same bytes again keeps the one copy (under the newer
//! name and time).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::error::{ApiError, ApiResult};
use crate::files::{write_atomic, write_json};

/// The `<id>.json` beside each PDF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocMeta {
    pub id: String,
    /// The file name it was uploaded with.
    pub name: String,
    pub pages: u32,
    /// Milliseconds since 1970.
    pub added_at: u64,
    /// The OCR engines with saved conversions for this document, most recent first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<Engine>,
}

/// True for a doc id: 16 lowercase hex characters.
pub fn valid_id(id: &str) -> bool {
    crate::is_hex(id, 16)
}

/// The id the PDF `bytes` are stored under (`<id>.pdf`): their content, so
/// the page-key index can find a PDF's keys by its name alone.
pub fn id_of(bytes: &[u8]) -> String {
    if bytes.len() >= 128 * 1024 {
        let mut hasher = blake3::Hasher::new();
        hasher.update_rayon(bytes);
        hasher.finalize().to_hex()[..16].to_string()
    } else {
        blake3::hash(bytes).to_hex()[..16].to_string()
    }
}

/// The folder of uploaded PDFs.
pub struct Docs {
    dir: PathBuf,
    /// Held while a document is added or removed, so two uploads of the same
    /// bytes can't trip over each other.
    lock: Mutex<()>,
    cache: RwLock<Option<HashMap<String, DocMeta>>>,
}

impl Docs {
    pub fn new(dir: PathBuf) -> Docs {
        Docs {
            dir,
            lock: Mutex::new(()),
            cache: RwLock::new(None),
        }
    }

    fn read_from_disk(&self, id: &str) -> Option<DocMeta> {
        if !valid_id(id) || !self.pdf(id).is_file() {
            return None;
        }
        let json = std::fs::read(self.meta_file(id)).ok()?;
        serde_json::from_slice::<DocMeta>(&json)
            .ok()
            .filter(|m| m.id == id)
    }

    fn load_all(&self) -> HashMap<String, DocMeta> {
        let mut map = HashMap::new();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return map;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json"))
                && let Some(meta) = self.read_from_disk(id)
            {
                map.insert(id.to_string(), meta);
            }
        }
        map
    }

    fn ensure_loaded(&self) {
        if self.cache.read().is_some() {
            return;
        }
        let mut w = self.cache.write();
        if w.is_none() {
            *w = Some(self.load_all());
        }
    }

    fn pdf(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.pdf"))
    }

    /// The PDF of the document `id` (whether or not it is stored); Invalid
    /// if `id` isn't a document id.
    pub fn file(&self, id: &str) -> ApiResult<PathBuf> {
        if !valid_id(id) {
            return Err(ApiError::Invalid(format!("not a document id: {id:?}")));
        }
        Ok(self.pdf(id))
    }

    fn meta_file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Store an uploaded PDF named `name`. `pages` gives the stored file's
    /// page count, or fails if it isn't a PDF that can be read (the file is
    /// then removed again, unless it was there already).
    pub fn add(
        &self,
        name: &str,
        bytes: &[u8],
        pages: impl FnOnce(&Path) -> ApiResult<u32>,
    ) -> ApiResult<DocMeta> {
        if bytes.is_empty() {
            return Err(ApiError::BadPdf("the file is empty".into()));
        }
        let id = id_of(bytes);
        let _held = self.lock.lock();
        std::fs::create_dir_all(&self.dir)?;
        let pdf = self.pdf(&id);
        let fresh = !pdf.is_file();
        if fresh {
            write_atomic(&pdf, bytes)?;
        }
        let pages = match pages(&pdf) {
            Ok(n) if n > 0 => n,
            Ok(_) => Err(ApiError::BadPdf("the PDF has no pages".into()))?,
            Err(e) => {
                if fresh {
                    let _ = std::fs::remove_file(&pdf);
                }
                return Err(match e {
                    ApiError::Internal(m) | ApiError::Io(m) => ApiError::BadPdf(m),
                    e => e,
                });
            }
        };
        let models = self
            .read_from_disk(&id)
            .map(|m| m.models)
            .unwrap_or_default();
        let meta = DocMeta {
            id: id.clone(),
            name: plain_name(name),
            pages,
            added_at: now_ms(),
            models,
        };
        write_json(&self.meta_file(&id), &meta)?;
        if let Some(map) = &mut *self.cache.write() {
            map.insert(id, meta.clone());
        }
        Ok(meta)
    }

    pub fn get(&self, id: &str) -> Option<DocMeta> {
        if !valid_id(id) {
            return None;
        }
        self.ensure_loaded();
        self.cache.read().as_ref()?.get(id).cloned()
    }

    /// Every stored document, newest first.
    pub fn list(&self) -> Vec<DocMeta> {
        self.ensure_loaded();
        let mut docs: Vec<DocMeta> = self
            .cache
            .read()
            .as_ref()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        docs.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(a.id.cmp(&b.id)));
        docs
    }

    /// Record `engine` as the most recent model that converted pages of `id`.
    /// No-op on disk if `engine` is already recorded as the latest model.
    pub fn record_model(&self, id: &str, engine: Engine) {
        if !valid_id(id) {
            return;
        }
        if let Some(map) = self.cache.read().as_ref()
            && map
                .get(id)
                .is_some_and(|m| m.models.first() == Some(&engine))
        {
            return;
        }
        let _held = self.lock.lock();
        let Some(mut meta) = self.read_from_disk(id) else {
            return;
        };
        if meta.models.first() == Some(&engine) {
            if let Some(map) = &mut *self.cache.write() {
                map.insert(id.to_string(), meta);
            }
            return;
        }
        meta.models.retain(|&e| e != engine);
        meta.models.insert(0, engine);
        if write_json(&self.meta_file(id), &meta).is_ok()
            && let Some(map) = &mut *self.cache.write()
        {
            map.insert(id.to_string(), meta);
        }
    }

    /// Seed discovered models for a document that predates model tracking.
    pub fn seed_models(&self, id: &str, models: Vec<Engine>) {
        if !valid_id(id) || models.is_empty() {
            return;
        }
        let _held = self.lock.lock();
        let Some(mut meta) = self.read_from_disk(id) else {
            return;
        };
        if !meta.models.is_empty() {
            return;
        }
        for engine in models {
            if !meta.models.contains(&engine) {
                meta.models.push(engine);
            }
        }
        if write_json(&self.meta_file(id), &meta).is_ok()
            && let Some(map) = &mut *self.cache.write()
        {
            map.insert(id.to_string(), meta);
        }
    }

    /// Remove the document's PDF and its details. NotFound if it wasn't
    /// stored.
    pub fn remove(&self, id: &str) -> ApiResult<()> {
        if !valid_id(id) {
            return Err(ApiError::NotFound(format!("document {id}")));
        }
        let _held = self.lock.lock();
        let gone = |r: std::io::Result<()>| match r {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(ApiError::from(e)),
        };
        let pdf = gone(std::fs::remove_file(self.pdf(id)))?;
        let meta = gone(std::fs::remove_file(self.meta_file(id)))?;
        if let Some(map) = &mut *self.cache.write() {
            map.remove(id);
        }
        if pdf || meta {
            Ok(())
        } else {
            Err(ApiError::NotFound(format!("document {id}")))
        }
    }
}

/// The last part of an uploaded file's name (a browser may send a path),
/// with control characters dropped; `document.pdf` if nothing is left.
fn plain_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.is_empty() || clean == "." || clean == ".." {
        "document.pdf".into()
    } else {
        clean.to_string()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three(_: &Path) -> ApiResult<u32> {
        Ok(3)
    }

    #[test]
    fn ids_are_16_hex_of_the_content() {
        let id = id_of(b"%PDF-1.4 one");
        assert!(valid_id(&id), "{id}");
        assert_eq!(id, id_of(b"%PDF-1.4 one"));
        assert_ne!(id, id_of(b"%PDF-1.4 two"));
        for bad in [
            "",
            "abc",
            "0123456789ABCDEF",
            "0123456789abcdeg",
            "../../../../etc/x",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn add_list_get_remove() {
        let dir = tempfile::tempdir().unwrap();
        let docs = Docs::new(dir.path().join("docs"));
        let a = docs.add("a.pdf", b"one", three).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = docs.add("dir/b.pdf", b"two", three).unwrap();
        assert_eq!(b.name, "b.pdf");
        assert_eq!(a.pages, 3);
        assert_eq!(std::fs::read(docs.pdf(&a.id)).unwrap(), b"one");
        let ids: Vec<_> = docs.list().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, [b.id.clone(), a.id.clone()], "newest first");
        assert_eq!(docs.get(&a.id), Some(a.clone()));

        // The same bytes again: one copy, under the newer name.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let again = docs.add("renamed.pdf", b"one", three).unwrap();
        assert_eq!(again.id, a.id);
        assert_eq!(docs.list().len(), 2);
        assert_eq!(docs.list()[0].name, "renamed.pdf");

        docs.remove(&a.id).unwrap();
        assert_eq!(docs.get(&a.id), None);
        assert!(!docs.pdf(&a.id).exists());
        assert!(matches!(docs.remove(&a.id), Err(ApiError::NotFound(_))));
        assert!(matches!(docs.remove("../x"), Err(ApiError::NotFound(_))));
        assert_eq!(docs.list().len(), 1);
        let names: Vec<_> = std::fs::read_dir(dir.path().join("docs"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    }

    #[test]
    fn a_file_that_isnt_a_pdf_is_refused_and_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let docs = Docs::new(dir.path().join("docs"));
        let bad = |_: &Path| Err(ApiError::Internal("can't read the PDF".into()));
        let r = docs.add("x.pdf", b"nope", bad);
        assert!(matches!(r, Err(ApiError::BadPdf(_))), "{r:?}");
        assert!(docs.list().is_empty());
        assert!(!docs.pdf(&id_of(b"nope")).exists());
        assert!(matches!(
            docs.add("x.pdf", b"", three),
            Err(ApiError::BadPdf(_))
        ));
    }

    #[test]
    fn plain_names() {
        assert_eq!(plain_name("a/b/c.pdf"), "c.pdf");
        assert_eq!(plain_name("C:\\x\\y.pdf"), "y.pdf");
        assert_eq!(plain_name("  "), "document.pdf");
        assert_eq!(plain_name("a\u{0}b.pdf"), "ab.pdf");
        assert_eq!(plain_name(".."), "document.pdf");
    }
}
