//! Rendering PDF pages to images and telling which pages changed.
//!
//! Pages are rendered with pdfium, without annotations or form fields: Orchid's
//! viewer saves highlights into the PDF as annotations, and a highlight must
//! neither reach the OCR model nor make a page look edited. For the same reason a
//! page's key (its cache identity) is a hash of what is drawn on it, never of its
//! `/Annots`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use lopdf::xref::XrefRecovery;
use lopdf::{Dictionary, Document, Object, ObjectId};
use parking_lot::Mutex;
use pdfium_render::prelude::{
    PdfBitmapFormat, PdfDocument, PdfPage, PdfRenderConfig, Pdfium, PdfiumError,
};

use super::indent::{Glyph, Layout};
use crate::error::{ApiError, ApiResult};
use crate::files::write_atomic;

/// The pdfium library, from the repo root: `scripts/fetch-pdfium.sh` puts it there.
#[cfg(target_os = "macos")]
pub const LIBRARY: &str = "resources/pdfium/libpdfium.dylib";
#[cfg(not(target_os = "macos"))]
pub const LIBRARY: &str = "resources/pdfium/libpdfium.so";

/// The longest side `render` accepts, in pixels.
const MAX_SIDE: u32 = 16384;

/// pdfium, bound once per process and shared (`Arc<Pdf>`) between threads.
/// pdfium itself is not thread-safe; pdfium-render's `thread_safe` feature
/// makes every call into it take a lock.
pub struct Pdf {
    pdfium: &'static Pdfium,
}

/// The one pdfium of this process. It can be set up only once (it is a global
/// inside pdfium-render), so every `Pdf::bind` after the first shares it. It
/// lives as long as the process, so the PDF kept open in `RENDERING` can
/// borrow it.
static PDFIUM: Mutex<Option<&'static Pdfium>> = Mutex::new(None);

/// Held for the whole of each render (see `render_with`), with the PDF the
/// last render opened.
static RENDERING: Mutex<Option<Open>> = Mutex::new(None);

/// A PDF kept open for the next render: opening a PDF and finding a page in
/// it cost pdfium more than drawing the page (on a 60 MB book, about 28 ms of
/// a 35 ms render), and pages are rendered one document after another. It is
/// opened again when the file's size or modified time changes (the viewer
/// saves highlights into it).
struct Open {
    file: PathBuf,
    len: u64,
    modified: SystemTime,
    doc: PdfDocument<'static>,
}

impl Pdf {
    /// Load the pdfium library at `lib`. Only the first call in a process loads
    /// it; later calls share that copy and ignore `lib`.
    pub fn bind(lib: &Path) -> ApiResult<Pdf> {
        let mut shared = PDFIUM.lock();
        if let Some(pdfium) = *shared {
            return Ok(Pdf { pdfium });
        }
        let bindings = Pdfium::bind_to_library(lib)
            .map_err(|e| ApiError::Internal(format!("can't load pdfium: {e}")))?;
        let pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
        *shared = Some(pdfium);
        Ok(Pdf { pdfium })
    }

    /// Render `page` (1-based) of `file`, scaled so its longest side is
    /// `max_side` pixels. Annotations and form fields are left out.
    pub fn render(&self, file: &Path, page: u32, max_side: u32) -> ApiResult<image::RgbImage> {
        self.render_with(file, page, max_side, false)
    }

    /// `render`, optionally drawing annotations (the tests use this to check
    /// that leaving them out makes a difference).
    fn render_with(
        &self,
        file: &Path,
        page: u32,
        max_side: u32,
        annotations: bool,
    ) -> ApiResult<image::RgbImage> {
        if max_side == 0 || max_side > MAX_SIDE {
            return Err(ApiError::Internal(format!(
                "can't render at {max_side} pixels (1 to {MAX_SIDE})"
            )));
        }
        self.opened(file, |doc| {
            let page = page_at(doc, file, page)?;

            // Scale straight to the target size, so nothing is rendered large and
            // shrunk afterwards.
            let (w, h) = (page.width().value, page.height().value);
            let scale = max_side as f32 / w.max(h).max(f32::EPSILON);
            let side = |points: f32| ((points * scale).round() as i32).clamp(1, max_side as i32);
            let (w, h) = if w >= h {
                (max_side as i32, side(h))
            } else {
                (side(w), max_side as i32)
            };

            // Rendered straight to RGB, three bytes a pixel, so no RGBA copy of the
            // page is made on the way.
            let config = PdfRenderConfig::new()
                .set_target_size(w, h)
                .set_format(PdfBitmapFormat::BGR)
                .set_reverse_byte_order(true)
                .render_annotations(annotations)
                .render_form_data(annotations);
            let bitmap = page
                .render_with_config(&config)
                .map_err(|e| pdfium_error(file, &e))?;
            let (w, h) = (bitmap.width() as usize, bitmap.height() as usize);
            let mut raw = bitmap.as_raw_bytes();
            // PDFium pads each row to a multiple of four bytes: close the gaps.
            let row = w * 3;
            let stride = raw.len() / h.max(1);
            if stride != row {
                for y in 1..h {
                    raw.copy_within(y * stride..y * stride + row, y * row);
                }
                raw.truncate(row * h);
            }
            image::RgbImage::from_raw(w as u32, h as u32, raw).ok_or_else(|| {
                ApiError::Internal(format!("can't render {}: bad bitmap", file.display()))
            })
        })
    }

    /// The characters drawn on each of `pages` (1-based), spaces and turned
    /// text left out. A page the PDF doesn't have is empty.
    pub fn text(&self, file: &Path, pages: &[u32]) -> ApiResult<Vec<Vec<Glyph>>> {
        self.opened(file, |doc| {
            Ok(pages.iter().map(|&n| glyphs(doc, file, n)).collect())
        })
    }

    /// How the PDF sets its code, from up to `most` pages spread over it.
    pub fn layout(&self, file: &Path, most: usize) -> ApiResult<Layout> {
        self.opened(file, |doc| {
            let count = u32::try_from(doc.pages().len()).unwrap_or(0);
            let step = (count as usize).div_ceil(most.max(1)).max(1);
            let pages: Vec<_> = (1..=count)
                .step_by(step)
                .map(|n| glyphs(doc, file, n))
                .collect();
            Ok(Layout::of(&pages))
        })
    }

    /// Run `work` on `file`, opened unless the last call left it open.
    fn opened<T>(
        &self,
        file: &Path,
        work: impl FnOnce(&PdfDocument<'static>) -> ApiResult<T>,
    ) -> ApiResult<T> {
        // One render at a time, start to finish (document opened, page drawn
        // and closed). pdfium-render locks each call, but documents open on
        // two threads at once still crashed pdfium (in its content parser,
        // under concurrent OCR renders). Declared first, so dropped last.
        let mut open = RENDERING.lock();
        let meta =
            std::fs::metadata(file).map_err(|e| pdfium_error(file, &PdfiumError::IoError(e)))?;
        let (len, modified) = (
            meta.len(),
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        );
        let current = open
            .as_ref()
            .is_some_and(|o| o.file == file && o.len == len && o.modified == modified);
        if !current {
            *open = None;
            let doc = self
                .pdfium
                .load_pdf_from_file(file, None)
                .map_err(|e| pdfium_error(file, &e))?;
            *open = Some(Open {
                file: file.to_path_buf(),
                len,
                modified,
                doc,
            });
        }
        let doc = &open.as_ref().expect("opened above").doc;
        work(doc)
    }
}

fn page_at<'a>(doc: &'a PdfDocument<'static>, file: &Path, page: u32) -> ApiResult<PdfPage<'a>> {
    let index = page
        .checked_sub(1)
        .and_then(|i| i32::try_from(i).ok())
        .ok_or_else(|| ApiError::Internal(format!("can't render page {page}")))?;
    doc.pages().get(index).map_err(|e| pdfium_error(file, &e))
}

fn glyphs(doc: &PdfDocument<'static>, file: &Path, page: u32) -> Vec<Glyph> {
    let Ok(page) = page_at(doc, file, page) else {
        return Vec::new();
    };
    let Ok(text) = page.text() else {
        return Vec::new();
    };
    let mut fonts: Vec<Rc<str>> = Vec::new();
    text.chars()
        .iter()
        .filter_map(|c| {
            let ch = c
                .unicode_char()
                // How pdfium reports a hyphen that ends a line.
                .map(|c| if c == '\u{2}' { '-' } else { c })
                .filter(|c| !c.is_whitespace() && !c.is_control())?;
            if c.angle_degrees()
                .is_ok_and(|a| a.abs() > 1.0 && (a - 360.0).abs() > 1.0)
            {
                return None;
            }
            let (x, y) = c.origin().ok()?;
            let name = c.font_name();
            let font = match fonts.iter().find(|f| ***f == *name) {
                Some(font) => font.clone(),
                None => {
                    fonts.push(name.into());
                    fonts.last()?.clone()
                }
            };
            Some(Glyph {
                c: ch,
                x: x.value,
                y: -y.value,
                size: c.scaled_font_size().value,
                font,
            })
        })
        .collect()
}

fn pdfium_error(file: &Path, e: &PdfiumError) -> ApiError {
    match e {
        PdfiumError::IoError(io) if io.kind() == std::io::ErrorKind::NotFound => {
            ApiError::NotFound(file.display().to_string())
        }
        _ => ApiError::Internal(format!("can't render {}: {e}", file.display())),
    }
}

/// Compressed at zlib level 1, not the crate's fast one: a page sent to the
/// model is a sixth smaller than at the fast level and within a fifth of the
/// default level's size, for a quarter of the default's encoding time, and it
/// decodes faster than either. No PNG filter: at this level the adaptive
/// filter's scanline trials cost a third again the encoding time without
/// winning the bytes back (measured on text and colour pages: 30% slower and
/// larger on all but the most image-dense). An image with no colour in it
/// (most pages of text) is written as greyscale: a third of the bytes to
/// compress, and the same pixels once it is read back as RGB.
pub fn png(img: &image::RgbImage) -> Vec<u8> {
    let mut out = Vec::with_capacity(img.as_raw().len() / 8);
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Level(1), FilterType::NoFilter);
    match grey(img) {
        Some(grey) => grey.write_with_encoder(encoder),
        None => img.write_with_encoder(encoder),
    }
    .expect("encoding an image into memory cannot fail");
    out
}

/// `img` as greyscale, or None if any pixel has colour in it.
fn grey(img: &image::RgbImage) -> Option<image::GrayImage> {
    let pixels = img.as_raw().as_chunks::<3>().0;
    let mut grey = Vec::with_capacity(pixels.len());
    for &[r, g, b] in pixels {
        if r != g || g != b {
            return None;
        }
        grey.push(r);
    }
    image::GrayImage::from_raw(img.width(), img.height(), grey)
}

/// Whether `s` is a page key (as `page_keys` makes them).
pub fn is_key(s: &str) -> bool {
    crate::is_hex(s, 32)
}

/// One key per page of `file`: 32 hex characters naming what is drawn on the
/// page (its content, and the fonts, images and so on it uses), so a page keeps
/// its key when other pages, annotations or the file's name change.
#[cfg(test)]
pub fn page_keys(file: &Path) -> ApiResult<Vec<String>> {
    keys_of(&read(file)?)
}

fn read(file: &Path) -> ApiResult<Vec<u8>> {
    std::fs::read(file).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ApiError::NotFound(file.display().to_string()),
        _ => ApiError::Io(format!("{}: {e}", file.display())),
    })
}

fn keys_of(bytes: &[u8]) -> ApiResult<Vec<String>> {
    if let Some(keys) = super::pdf_lazy::lazy_keys_of(bytes) {
        return Ok(keys);
    }
    let doc = Document::load_mem(bytes)
        .map_err(|e| ApiError::Internal(format!("can't read the PDF: {e}")))?;
    // lopdf 0.48 synthesises a minimal `/Root`-only trailer when a truncated
    // file has no trailer or cross-reference stream; reject it so cut-off PDFs
    // aren't accepted with missing objects.
    if doc.xref_recovery == Some(XrefRecovery::Reconstructed) && !doc.trailer.has(b"Size") {
        return Err(ApiError::Internal(
            "can't read the PDF: missing trailer".into(),
        ));
    }
    let keys = {
        let mut hasher = KeyHasher {
            doc: &doc,
            memo: HashMap::new(),
        };
        doc.get_pages()
            .values()
            .map(|&page| hasher.page_key(page))
            .collect::<Vec<String>>()
    };
    // Freeing the document (a few hundred MB of small objects for a book)
    // takes long enough to show in the answer's latency, and nothing in it
    // is needed once the keys are out, so it goes on a thread of its own.
    std::thread::spawn(move || drop(doc));
    Ok(keys)
}

/// How deep to follow nested objects before giving up on a malformed PDF.
pub(super) const MAX_DEPTH: usize = 64;

/// Keys that lead away from what a page draws: back up the page tree, or to
/// annotations and the document's structure.
pub(super) const NOT_DRAWN: [&[u8]; 5] = [b"Parent", b"Annots", b"P", b"Prev", b"Next"];

/// Hashes pages. An object reached from several pages (a shared font) is
/// hashed once, by its object id.
struct KeyHasher<'a> {
    doc: &'a Document,
    memo: HashMap<ObjectId, [u8; 32]>,
}

impl<'a> KeyHasher<'a> {
    fn page_key(&mut self, page: ObjectId) -> String {
        let mut hasher = blake3::Hasher::new();
        for id in self.doc.get_page_contents(page) {
            if let Ok(Object::Stream(stream)) = self.doc.get_object(id) {
                hash_bytes(&mut hasher, &stream.content);
            }
        }
        // Page size and rotation change the picture, so they count. All of
        // these are inherited from the page tree when the page has none.
        for key in [&b"MediaBox"[..], b"CropBox", b"Rotate", b"Resources"] {
            if let Some(value) = self.inherited(page, key) {
                hash_bytes(&mut hasher, key);
                self.object(value, &mut hasher, 0);
            }
        }
        hasher.finalize().to_hex()[..32].to_string()
    }

    /// The page's own `key`, or its nearest ancestor's.
    fn inherited(&self, page: ObjectId, key: &[u8]) -> Option<&'a Object> {
        let mut id = page;
        for _ in 0..MAX_DEPTH {
            let node = self.doc.get_dictionary(id).ok()?;
            if let Ok(value) = node.get(key) {
                return Some(value);
            }
            id = node.get(b"Parent").ok()?.as_reference().ok()?;
        }
        None
    }

    fn object(&mut self, object: &Object, hasher: &mut blake3::Hasher, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match object {
            Object::Reference(id) => {
                let digest = self.reference(*id, depth);
                hasher.update(&digest);
            }
            Object::Dictionary(dict) => self.dictionary(dict, hasher, depth),
            Object::Array(items) => {
                for item in items {
                    self.object(item, hasher, depth + 1);
                }
            }
            Object::Stream(stream) => {
                self.dictionary(&stream.dict, hasher, depth);
                hash_bytes(hasher, &stream.content);
            }
            Object::Integer(n) => hash_bytes(hasher, &n.to_le_bytes()),
            Object::Real(n) => hash_bytes(hasher, &n.to_le_bytes()),
            Object::Boolean(b) => hash_bytes(hasher, &[u8::from(*b)]),
            Object::Name(bytes) | Object::String(bytes, _) => hash_bytes(hasher, bytes),
            Object::Null => {}
        }
    }

    /// Entries in key order, so a rewritten file that lists them differently
    /// keeps its hash.
    fn dictionary(&mut self, dict: &Dictionary, hasher: &mut blake3::Hasher, depth: usize) {
        let mut entries: Vec<_> = dict
            .iter()
            .filter(|(key, _)| !NOT_DRAWN.contains(&key.as_slice()))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        for (key, value) in entries {
            hash_bytes(hasher, key);
            self.object(value, hasher, depth + 1);
        }
    }

    fn reference(&mut self, id: ObjectId, depth: usize) -> [u8; 32] {
        if let Some(digest) = self.memo.get(&id) {
            return *digest;
        }
        // A reference back to an object still being hashed contributes nothing.
        self.memo.insert(id, [0; 32]);
        let mut hasher = blake3::Hasher::new();
        if let Ok(object) = self.doc.get_object(id) {
            self.object(object, &mut hasher, depth + 1);
        }
        let digest = *hasher.finalize().as_bytes();
        self.memo.insert(id, digest);
        digest
    }
}

/// Bytes with their length, so neighbouring pieces can't run together.
pub(super) fn hash_bytes(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Remembers each PDF's page keys, so a PDF is only read through once.
///
/// Looked up in memory by (path, size, modified time), which costs a `stat`;
/// then on disk by the file's name (`<dir>/<name>.v1.json`), which needs no
/// read at all: Aster names each PDF it keeps by the hash of its bytes (see
/// `docs::id_of`), so the name already says which content it is. Only then
/// are the keys computed.
type KeysMemo = HashMap<(PathBuf, u64, SystemTime), Arc<Vec<String>>>;

pub struct KeysIndex {
    dir: PathBuf,
    memo: Mutex<KeysMemo>,
    /// How many files have been read (for tests).
    #[cfg(test)]
    read: AtomicUsize,
    /// How many files have had their keys worked out (for tests).
    #[cfg(test)]
    computed: AtomicUsize,
}

/// What an index file holds. `pages` is repeated so a damaged file (cut short,
/// or edited) is noticed rather than trusted. Bump the `.v1` in its name when
/// the way keys are made changes, so old files are never read as new ones.
#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    pages: usize,
    keys: Vec<String>,
}

impl Stored {
    fn keys(self) -> Option<Vec<String>> {
        let sound = self.keys.len() == self.pages && self.keys.iter().all(|k| is_key(k));
        sound.then_some(self.keys)
    }
}

impl KeysIndex {
    /// The index files live in `dir`, made when first needed.
    pub fn new(dir: PathBuf) -> KeysIndex {
        KeysIndex {
            dir,
            memo: Mutex::new(HashMap::new()),
            #[cfg(test)]
            read: AtomicUsize::new(0),
            #[cfg(test)]
            computed: AtomicUsize::new(0),
        }
    }

    pub fn get_or_compute(&self, file: &Path) -> ApiResult<Arc<Vec<String>>> {
        self.index(file, None)
    }

    /// `file`'s keys, with its `bytes` already read by the caller (an upload
    /// has them: a book read back costs more than looking its keys up).
    pub fn get_or_compute_bytes(&self, file: &Path, bytes: &[u8]) -> ApiResult<Arc<Vec<String>>> {
        self.index(file, Some(bytes))
    }

    fn index(&self, file: &Path, have: Option<&[u8]>) -> ApiResult<Arc<Vec<String>>> {
        let meta = std::fs::metadata(file).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ApiError::NotFound(file.display().to_string()),
            _ => ApiError::Io(format!("{}: {e}", file.display())),
        })?;
        let stamp = (
            file.to_path_buf(),
            meta.len(),
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        );
        if let Some(keys) = self.memo.lock().get(&stamp) {
            return Ok(Arc::clone(keys));
        }

        let name = file
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| ApiError::Invalid(format!("no file name: {}", file.display())))?;
        let indexed = self.dir.join(format!("{name}.v1.json"));
        let stored = std::fs::read(&indexed)
            .ok()
            .and_then(|json| serde_json::from_slice::<Stored>(&json).ok())
            .and_then(Stored::keys);
        let keys = Arc::new(match stored {
            Some(keys) => keys,
            None => {
                #[cfg(test)]
                self.computed.fetch_add(1, Ordering::Relaxed);
                let keys = match have {
                    Some(bytes) => keys_of(bytes)?,
                    None => {
                        #[cfg(test)]
                        self.read.fetch_add(1, Ordering::Relaxed);
                        keys_of(&read(file)?)?
                    }
                };
                // The index only saves work later, so failing to write it is not
                // a reason to fail now.
                let _ = self.store(&indexed, &keys);
                keys
            }
        });

        let mut memo = self.memo.lock();
        memo.retain(|(path, _, _), _| *path != stamp.0);
        memo.insert(stamp, Arc::clone(&keys));
        Ok(keys)
    }

    fn store(&self, indexed: &Path, keys: &[String]) -> std::io::Result<()> {
        let stored = Stored {
            pages: keys.len(),
            keys: keys.to_vec(),
        };
        write_atomic(indexed, &serde_json::to_vec(&stored)?)
    }

    #[cfg(test)]
    fn read(&self) -> usize {
        self.read.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn computed(&self) -> usize {
        self.computed.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;
    use std::time::Duration;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/maths-3p.pdf")
    }

    fn pdfium() -> Pdf {
        Pdf::bind(&Path::new(env!("CARGO_MANIFEST_DIR")).join(LIBRARY)).unwrap()
    }

    /// The fixture with a highlight annotation added to page 1.
    fn highlighted(dir: &Path) -> PathBuf {
        let mut doc = Document::load(fixture()).unwrap();
        let page = doc.get_pages()[&1];
        let annot = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Highlight",
            "Rect" => vec![100.into(), 600.into(), 300.into(), 620.into()],
            "QuadPoints" => vec![
                100.into(), 620.into(), 300.into(), 620.into(),
                100.into(), 600.into(), 300.into(), 600.into(),
            ],
            "C" => vec![1.0.into(), 1.0.into(), 0.0.into()],
            "F" => 4,
        });
        let page_dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        page_dict.set("Annots", vec![Object::Reference(annot)]);
        let out = dir.join("highlighted.pdf");
        doc.save(&out).unwrap();
        out
    }

    /// The fixture with extra drawing on page 2.
    fn page_two_changed(dir: &Path) -> PathBuf {
        let mut doc = Document::load(fixture()).unwrap();
        let page = doc.get_pages()[&2];
        doc.add_page_contents(page, b"0 0 50 50 re f".to_vec())
            .unwrap();
        let out = dir.join("changed.pdf");
        doc.save(&out).unwrap();
        out
    }

    #[test]
    fn keys_one_per_page_and_stable() {
        let keys = page_keys(&fixture()).unwrap();
        assert_eq!(keys.len(), 3);
        for k in &keys {
            assert_eq!(k.len(), 32);
            assert!(k.chars().all(|c| c.is_ascii_hexdigit()), "{k}");
        }
        let distinct: std::collections::HashSet<_> = keys.iter().collect();
        assert_eq!(distinct.len(), 3, "pages differ, so do their keys");
        assert_eq!(page_keys(&fixture()).unwrap(), keys);
    }

    #[test]
    fn annotation_changes_neither_key_nor_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let annotated = highlighted(dir.path());
        assert_eq!(
            page_keys(&annotated).unwrap(),
            page_keys(&fixture()).unwrap()
        );

        let pdf = pdfium();
        let plain = pdf.render(&fixture(), 1, 800).unwrap();
        let marked = pdf.render(&annotated, 1, 800).unwrap();
        assert_eq!(plain.as_raw(), marked.as_raw());

        // The test means something only if pdfium would have drawn the highlight.
        let drawn = pdf.render_with(&annotated, 1, 800, true).unwrap();
        assert_ne!(plain.as_raw(), drawn.as_raw());
    }

    #[test]
    fn changed_page_changes_only_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let before = page_keys(&fixture()).unwrap();
        let after = page_keys(&page_two_changed(dir.path())).unwrap();
        assert_eq!(after.len(), 3);
        assert_eq!(after[0], before[0]);
        assert_ne!(after[1], before[1]);
        assert_eq!(after[2], before[2]);
    }

    #[test]
    fn a_changed_file_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("doc.pdf");
        std::fs::copy(fixture(), &file).unwrap();
        let pdf = pdfium();
        let before = pdf.render(&file, 2, 300).unwrap();

        std::fs::copy(page_two_changed(dir.path()), &file).unwrap();
        let after = pdf.render(&file, 2, 300).unwrap();
        assert_ne!(before.as_raw(), after.as_raw());
        let fresh = pdf.render(&dir.path().join("changed.pdf"), 2, 300).unwrap();
        assert_eq!(after.as_raw(), fresh.as_raw());
    }

    #[test]
    fn render_longest_side_is_max_side() {
        let pdf = pdfium();
        for max_side in [300, 1000] {
            let img = pdf.render(&fixture(), 1, max_side).unwrap();
            assert_eq!(img.width().max(img.height()), max_side);
            assert!(img.width().min(img.height()) > max_side / 2);
        }
        // Past the last page is an error, not a panic.
        assert!(pdf.render(&fixture(), 4, 300).is_err());
        assert!(pdf.render(&fixture(), 0, 300).is_err());
        // So are sizes that make no sense, or that would overflow.
        assert!(pdf.render(&fixture(), 1, 0).is_err());
        assert!(pdf.render(&fixture(), 1, MAX_SIDE + 1).is_err());
        assert!(pdf.render(&fixture(), 1, u32::MAX).is_err());
    }

    #[test]
    fn rotate_change_changes_key() {
        let dir = tempfile::tempdir().unwrap();
        let before = page_keys(&fixture()).unwrap();
        let mut doc = Document::load(fixture()).unwrap();
        let page = doc.get_pages()[&1];
        let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        dict.set("Rotate", 90);
        let rotated = dir.path().join("rotated.pdf");
        doc.save(&rotated).unwrap();

        let after = page_keys(&rotated).unwrap();
        assert_ne!(after[0], before[0]);
        assert_eq!(after[1..], before[1..]);

        // Likewise the crop box.
        let page = doc.get_pages()[&3];
        let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        dict.set("CropBox", vec![0.into(), 0.into(), 100.into(), 100.into()]);
        let cropped = dir.path().join("cropped.pdf");
        doc.save(&cropped).unwrap();
        let after = page_keys(&cropped).unwrap();
        assert_ne!(after[2], before[2]);
        assert_eq!(after[1], before[1]);
    }

    #[test]
    fn a_damaged_index_file_is_recomputed() {
        let dir = tempfile::tempdir().unwrap();
        let index = KeysIndex::new(dir.path().join("index"));
        let keys = index.get_or_compute(&fixture()).unwrap();
        let file = std::fs::read_dir(dir.path().join("index"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();

        for damaged in [
            r#"{"pages":3,"keys":["00","11","22"]}"#,
            r#"{"pages":3,"keys":["00000000000000000000000000000000"]}"#,
            "not json",
        ] {
            std::fs::write(&file, damaged).unwrap();
            let fresh = KeysIndex::new(dir.path().join("index"));
            assert_eq!(fresh.get_or_compute(&fixture()).unwrap(), keys, "{damaged}");
        }
    }

    #[test]
    fn png_round_trips() {
        let img = pdfium().render(&fixture(), 2, 200).unwrap();
        let bytes = png(&img);
        assert_eq!(&bytes[1..4], b"PNG");
        let back = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(back.as_raw(), img.as_raw());
    }

    #[test]
    fn renders_from_several_threads() {
        let pdf = std::sync::Arc::new(pdfium());
        let threads: Vec<_> = (1..=3)
            .map(|page| {
                let pdf = pdf.clone();
                std::thread::spawn(move || pdf.render(&fixture(), page, 400).unwrap())
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
    }

    #[test]
    fn bad_pdf_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.pdf");
        std::fs::write(&empty, b"").unwrap();
        let bytes = std::fs::read(fixture()).unwrap();
        let truncated = dir.path().join("truncated.pdf");
        std::fs::write(&truncated, &bytes[..bytes.len() / 3]).unwrap();

        let pdf = pdfium();
        for bad in [&empty, &truncated] {
            assert!(page_keys(bad).is_err(), "{bad:?}");
            assert!(pdf.render(bad, 1, 300).is_err(), "{bad:?}");
        }
        assert!(page_keys(&dir.path().join("missing.pdf")).is_err());
    }

    #[test]
    fn index_is_found_by_name_without_reading_the_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let index = KeysIndex::new(dir.path().join("index"));
        let a = dir.path().join("a.pdf");
        std::fs::copy(fixture(), &a).unwrap();

        let keys = index.get_or_compute(&a).unwrap();
        assert_eq!(*keys, page_keys(&fixture()).unwrap());
        assert_eq!((index.read(), index.computed()), (1, 1));

        // The same file again: remembered in memory, nothing is read.
        assert_eq!(index.get_or_compute(&a).unwrap(), keys);
        assert_eq!((index.read(), index.computed()), (1, 1));

        // The same name elsewhere is a new path, found in the index file.
        std::fs::create_dir(dir.path().join("moved")).unwrap();
        let moved = dir.path().join("moved/a.pdf");
        std::fs::copy(fixture(), &moved).unwrap();
        assert_eq!(index.get_or_compute(&moved).unwrap(), keys);
        assert_eq!((index.read(), index.computed()), (1, 1));

        // A fresh index (the app restarted) reads only the index file.
        let again = KeysIndex::new(dir.path().join("index"));
        assert_eq!(again.get_or_compute(&a).unwrap(), keys);
        assert_eq!((again.read(), again.computed()), (0, 0));
    }

    /// The fixture's pages repeated to `pages` pages. Each page gets its own copy
    /// of the content streams (as in a real PDF); fonts and the like stay shared.
    fn long_pdf(dir: &Path, pages: usize) -> PathBuf {
        let mut doc = Document::load(fixture()).unwrap();
        let originals: Vec<ObjectId> = doc.get_pages().values().copied().collect();
        let parent = doc
            .get_dictionary(originals[0])
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        let mut kids: Vec<Object> = doc
            .get_dictionary(parent)
            .unwrap()
            .get(b"Kids")
            .unwrap()
            .as_array()
            .unwrap()
            .clone();
        for n in originals.len()..pages {
            let source = originals[n % originals.len()];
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
        }
        let node = doc.get_object_mut(parent).unwrap().as_dict_mut().unwrap();
        node.set("Count", kids.len() as i64);
        node.set("Kids", kids);
        let out = dir.join("long.pdf");
        doc.save(&out).unwrap();
        out
    }

    #[test]
    #[ignore = "timing; run with --release -- --ignored --nocapture"]
    fn perf_keys_500_pages_first_open_under_1500ms() {
        let dir = tempfile::tempdir().unwrap();
        let file = long_pdf(dir.path(), 500);
        println!("pdf is {} bytes", std::fs::metadata(&file).unwrap().len());

        let index = KeysIndex::new(dir.path().join("index"));
        let start = std::time::Instant::now();
        let keys = index.get_or_compute(&file).unwrap();
        let first = start.elapsed();
        assert_eq!(keys.len(), 500);
        println!("first open (read, compute, store): {first:?}");
        assert!(first < Duration::from_millis(1500), "{first:?}");

        // Same app run: only a stat.
        let start = std::time::Instant::now();
        index.get_or_compute(&file).unwrap();
        println!("reopen, memo hit: {:?}", start.elapsed());

        // After a restart: only the index file is read.
        let cold = KeysIndex::new(dir.path().join("index"));
        let start = std::time::Instant::now();
        assert_eq!(cold.get_or_compute(&file).unwrap(), keys);
        println!("cold reopen, disk index hit: {:?}", start.elapsed());
        assert_eq!(cold.computed(), 0);
    }

    #[test]
    #[ignore = "timing; run with --release -- --ignored --nocapture"]
    fn perf_keys_reopen_under_20ms() {
        let dir = tempfile::tempdir().unwrap();
        let file = long_pdf(dir.path(), 500);
        let index = KeysIndex::new(dir.path().join("index"));
        index.get_or_compute(&file).unwrap();

        let start = std::time::Instant::now();
        let keys = index.get_or_compute(&file).unwrap();
        let reopen = start.elapsed();
        assert_eq!(keys.len(), 500);
        println!("reopen, memo hit: {reopen:?}");
        assert!(reopen < Duration::from_millis(20), "{reopen:?}");

        let cold = KeysIndex::new(dir.path().join("index"));
        let start = std::time::Instant::now();
        cold.get_or_compute(&file).unwrap();
        println!("cold reopen, disk index hit: {:?}", start.elapsed());
    }
}
