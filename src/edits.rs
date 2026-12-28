//! The user's edits of OCR'd pages.
//!
//! The edit of page N of a document is `<dir>/<id>/<N>.md`. Like the page
//! cache it is kept by the document's id (its content hash), so it survives the
//! PDF being deleted and added again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};

use crate::docs::valid_id;
use crate::error::{ApiError, ApiResult};
use crate::files::write_atomic;
use crate::ocr::OcrPage;

/// The longest edit kept, in bytes.
pub const MAX_EDIT: usize = 1 << 20;

pub struct Edits {
    dir: PathBuf,
    /// Held while an edit is written or removed: two writes of one page would
    /// otherwise share a temporary file.
    lock: Mutex<()>,
    cache: RwLock<HashMap<String, Arc<HashMap<u32, String>>>>,
}

impl Edits {
    pub fn new(dir: PathBuf) -> Edits {
        Edits {
            dir,
            lock: Mutex::new(()),
            cache: RwLock::new(HashMap::new()),
        }
    }

    fn read_doc(&self, dir: &Path) -> HashMap<u32, String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let page = entry
                    .file_name()
                    .to_str()?
                    .strip_suffix(".md")?
                    .parse()
                    .ok()?;
                Some((page, std::fs::read_to_string(entry.path()).ok()?))
            })
            .collect()
    }

    fn doc_dir(&self, doc: &str) -> ApiResult<PathBuf> {
        if !valid_id(doc) {
            return Err(ApiError::NotFound(format!("document {doc}")));
        }
        Ok(self.dir.join(doc))
    }

    fn file(&self, doc: &str, page: u32) -> ApiResult<PathBuf> {
        Ok(self.doc_dir(doc)?.join(format!("{page}.md")))
    }

    /// Every edit of `doc`: one directory listing, so a book with no edits
    /// (the usual case) costs one check rather than a missed file per page.
    pub fn of(&self, doc: &str) -> DocEdits {
        let Ok(dir) = self.doc_dir(doc) else {
            return DocEdits::default();
        };
        if let Some(pages) = self.cache.read().get(doc) {
            return DocEdits {
                pages: pages.clone(),
            };
        }
        let pages = Arc::new(self.read_doc(&dir));
        let mut w = self.cache.write();
        let entry = w.entry(doc.to_string()).or_insert_with(|| pages.clone());
        DocEdits {
            pages: entry.clone(),
        }
    }

    pub fn put(&self, doc: &str, page: u32, md: &str) -> ApiResult<()> {
        if md.len() > MAX_EDIT {
            return Err(ApiError::Invalid(format!(
                "the page is too long to keep ({} KiB at most)",
                MAX_EDIT >> 10
            )));
        }
        let dir = self.doc_dir(doc)?;
        let file = dir.join(format!("{page}.md"));
        let _held = self.lock.lock();
        write_atomic(&file, md.as_bytes())?;
        let mut w = self.cache.write();
        if let Some(pages) = w.get_mut(doc) {
            Arc::make_mut(pages).insert(page, md.to_string());
        } else {
            let mut pages = self.read_doc(&dir);
            pages.insert(page, md.to_string());
            w.insert(doc.to_string(), Arc::new(pages));
        }
        Ok(())
    }

    /// Drop the edit of `page` of `doc`; fine if there is none.
    pub fn remove(&self, doc: &str, page: u32) -> ApiResult<()> {
        let file = self.file(doc, page)?;
        if let Some(pages) = self.cache.read().get(doc)
            && !pages.contains_key(&page)
        {
            return Ok(());
        }
        let _held = self.lock.lock();
        let res = match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
        if res.is_ok()
            && let Some(pages) = self.cache.write().get_mut(doc)
        {
            Arc::make_mut(pages).remove(&page);
        }
        res
    }
}

/// The edits of one document, by page.
#[derive(Default)]
pub struct DocEdits {
    pages: Arc<HashMap<u32, String>>,
}

impl DocEdits {
    pub fn numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.pages.keys().copied()
    }
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub fn md(&self, page: u32) -> Option<&str> {
        self.pages.get(&page).map(String::as_str)
    }

    /// `page` as the user sees it: with its edit, if it has one.
    pub fn apply(&self, page: OcrPage) -> OcrPage {
        match self.pages.get(&page.page) {
            Some(md) => edited(page, md.clone()),
            None => page,
        }
    }
}

/// `page` with `md` as its markdown: the model's boxes no longer fit its lines.
pub fn edited(page: OcrPage, md: String) -> OcrPage {
    OcrPage {
        md,
        boxes: Vec::new(),
        edited: true,
        ..page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::BlockBox;

    const DOC: &str = "0123456789abcdef";

    fn page(n: u32) -> OcrPage {
        OcrPage {
            page: n,
            md: "model".into(),
            fig_base: "/api/figures/k/s/".into(),
            ms: 9,
            tokens: 0,
            truncated: false,
            boxes: vec![BlockBox {
                line: 0,
                end: 1,
                r#box: [1, 2, 3, 4],
            }],
            edited: false,
            engine: None,
        }
    }

    #[test]
    fn put_apply_remove() {
        let dir = tempfile::tempdir().unwrap();
        let edits = Edits::new(dir.path().join("edits"));
        assert_eq!(edits.of(DOC).md(2), None);
        assert_eq!(edits.of(DOC).apply(page(2)), page(2));

        edits.put(DOC, 2, "mine ![x](fig1.png)").unwrap();
        assert_eq!(edits.of(DOC).md(2), Some("mine ![x](fig1.png)"));
        let edited = edits.of(DOC).apply(page(2));
        assert_eq!(edited.md, "mine ![x](fig1.png)");
        assert!(edited.edited && edited.boxes.is_empty());
        assert_eq!(
            (edited.fig_base.as_str(), edited.ms),
            ("/api/figures/k/s/", 9)
        );
        assert_eq!(edits.of(DOC).apply(page(3)), page(3));

        edits.put(DOC, 2, "again").unwrap();
        assert_eq!(edits.of(DOC).md(2), Some("again"));
        let names: Vec<_> = std::fs::read_dir(dir.path().join("edits").join(DOC))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, ["2.md"]);

        edits.remove(DOC, 2).unwrap();
        assert_eq!(edits.of(DOC).md(2), None);
        edits.remove(DOC, 2).unwrap();
        edits.remove(DOC, 7).unwrap();
    }

    #[test]
    fn a_documents_edits_are_read_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let edits = Edits::new(dir.path().join("edits"));
        assert_eq!(edits.of(DOC).apply(page(1)), page(1));
        assert_eq!(edits.of("not-an-id").md(1), None);
        edits.put(DOC, 1, "one").unwrap();
        edits.put(DOC, 12, "twelve").unwrap();
        let all = edits.of(DOC);
        assert_eq!(
            (all.md(1), all.md(12), all.md(2)),
            (Some("one"), Some("twelve"), None)
        );
        assert_eq!(all.apply(page(12)), edited(page(12), "twelve".into()));
        edits.remove(DOC, 1).unwrap();
        assert_eq!(edits.of(DOC).md(1), None);
    }

    #[test]
    fn too_long_or_a_bad_id_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let edits = Edits::new(dir.path().join("edits"));
        let long = "x".repeat(MAX_EDIT + 1);
        assert!(matches!(
            edits.put(DOC, 1, &long),
            Err(ApiError::Invalid(_))
        ));
        edits.put(DOC, 1, &long[1..]).unwrap();
        for bad in ["../../etc", "ABCDEF0123456789", ""] {
            assert!(matches!(edits.put(bad, 1, "x"), Err(ApiError::NotFound(_))));
            assert_eq!(edits.of(bad).md(1), None);
        }
        assert!(!dir.path().join("etc").exists());
    }
}
