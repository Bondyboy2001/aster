//! Saving a document's OCR'd pages as one markdown note with its figures.
//!
//! A new note is `<folder>/<name>.md`, `<name>` being the PDF's name without
//! `.pdf`; if that is taken it becomes `<name> 2.md`, `<name> 3.md` and so on,
//! so nothing is overwritten. The full PDF goes to `<folder>/.pdf/<name>.pdf`. Figures go to
//! `<folder>/.attachments/<name>/p<N>-fig<K>.png` (page N, figure K), in a
//! folder made fresh for this note, and are embedded as standard markdown
//! links with spaces and the like percent-encoded, which Obsidian and Orchid
//! both follow. The pages follow in order, a blank line apart, with no marks
//! between them (Orchid would show them); the front matter names the source
//! PDF and the engine that read it.
//!
//! Each document's last save is recorded in `saves.json`: the note, a hash of
//! the text written and the figure files written. Saving again into the same
//! folder can then tell whether the note would change at all, and whether it
//! was edited since (by its hash), and the note can be replaced in place: its
//! figures are written over in its attachments folder, and recorded figures
//! the new note no longer uses are removed (those files only, nothing else).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::{ApiError, ApiResult};
use crate::files::{in_lanes, write_atomic, write_json};
use crate::ocr::post::{figure_links, figure_name, figure_number};

const ATTACHMENTS: &str = ".attachments";

/// What a note is of, for its front matter.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub file: &'a Path,
    pub source_links: bool,
    pub template: Option<&'a str>,
    /// The PDF's original name.
    pub pdf: &'a str,
    /// What read its pages (`engine::note_label`).
    pub ocr: &'a str,
}

/// Encoded in a link path: everything that could end the link or be read as
/// something else.
const IN_LINK: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'(')
    .add(b')')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Encoded in the path of an `orchid://` link: everything but the
/// unreserved characters and `/`.
const IN_URL: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/');

/// One page to save: its number, markdown (figures as `figK.png`) and the
/// folder its figures are in.
pub struct Page<'a> {
    pub page: u32,
    pub md: &'a str,
    pub figures: &'a Path,
}

/// How to save a document saved before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(rename = "SaveMode")]
pub enum Mode {
    /// Over the last note saved.
    Replace,
    /// As a new note beside it.
    New,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    /// The note was unchanged, though a missing PDF may have been restored.
    pub unchanged: bool,
}

/// A document's last save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub path: PathBuf,
    /// The blake3 hash (hex) of the text written.
    pub hash: String,
    /// Each figure file written.
    pub figures: Vec<PathBuf>,
}

struct Written {
    path: PathBuf,
    text: String,
    figures: Vec<PathBuf>,
}

/// The record of saves, `saves.json`.
pub struct Saves {
    file: PathBuf,
    /// Held for a whole save, so two saves can't race over a note or the
    /// record.
    lock: Mutex<()>,
}

impl Saves {
    pub fn new(file: PathBuf) -> Saves {
        Saves {
            file,
            lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub fn record(&self, doc: &str) -> Option<Record> {
        self.load().remove(doc)
    }

    /// Every record; none if the file is missing or can't be read.
    fn load(&self) -> BTreeMap<String, Record> {
        fs::read(&self.file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn store(&self, records: &BTreeMap<String, Record>) -> ApiResult<()> {
        write_json(&self.file, records)?;
        Ok(())
    }

    /// Save a note named `name` (without `.md`) of `source`,
    /// from `pages` (in page order), into `folder`, which must exist. `doc`
    /// keys the record of saves: a document, or a part of one saved on its own.
    ///
    /// When `doc`'s last note is in `folder` and still there: with no `mode`,
    /// the note stays untouched if it would come out the same (`unchanged`),
    /// and otherwise the answer is `Saved` (the note is as it was saved) or
    /// `SavedEdited` (it was changed since), naming the note; `Replace` writes
    /// over it. Otherwise, or with `New`, a new note is made.
    pub fn save(
        &self,
        doc: &str,
        name: &str,
        folder: &Path,
        source: Source<'_>,
        pages: &[Page<'_>],
        mode: Option<Mode>,
    ) -> ApiResult<Saved> {
        if !folder.is_dir() {
            return Err(ApiError::Folder(format!(
                "the folder doesn't exist: {}",
                folder.display()
            )));
        }
        let _held = self.lock.lock();
        let mut records = self.load();
        let last = records
            .get(doc)
            .filter(|r| r.path.is_file() && r.path.parent() == Some(folder))
            .cloned();
        let written = match (last, mode) {
            (Some(last), None) => return unchanged(&last, source, pages),
            (Some(last), Some(Mode::Replace)) => replace(&last, source, pages)?,
            _ => new_note(folder, source, name, pages)?,
        };
        records.insert(
            doc.to_string(),
            Record {
                path: written.path.clone(),
                hash: hash(written.text.as_bytes()),
                figures: written.figures,
            },
        );
        self.store(&records)?;
        Ok(Saved {
            path: written.path,
            unchanged: false,
        })
    }
}

/// `last` if the note would come out as it is on disk; otherwise why not.
fn unchanged(last: &Record, source: Source<'_>, pages: &[Page<'_>]) -> ApiResult<Saved> {
    let (text, _) = note_text(source, pages, &last.path);
    let on_disk = fs::read(&last.path)?;
    if on_disk == text.as_bytes() {
        require_pdf(source.file, &last.path)?;
        return Ok(Saved {
            path: last.path.clone(),
            unchanged: true,
        });
    }
    let name = last
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if hash(&on_disk) == last.hash {
        Err(ApiError::Saved(name))
    } else {
        Err(ApiError::SavedEdited(name))
    }
}

/// Write the note over `last`, and its figures over those in its attachments
/// folder; remove the figures `last` wrote that the note no longer uses.
fn replace(last: &Record, source: Source<'_>, pages: &[Page<'_>]) -> ApiResult<Written> {
    let folder = last.path.parent().unwrap_or(Path::new("/"));
    let stem = stem_of(&last.path);
    require_pdf(source.file, &last.path)?;
    let (text, copies) = note_text(source, pages, &last.path);
    let dir = folder.join(ATTACHMENTS).join(&stem);
    if !copies.is_empty() {
        fs::create_dir_all(&dir)?;
    }
    // Figures first, so the note never links to one not there yet.
    let figures = copy_figures(&dir, &copies, true)?;
    write_atomic(&last.path, text.as_bytes())
        .map_err(|e| ApiError::Io(format!("{}: {e}", last.path.display())))?;
    for old in &last.figures {
        // Only a figure of this note's own folder, as this module names them.
        let ours = old.parent() == Some(dir.as_path())
            && old
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_figure_file);
        if ours && !figures.contains(old) {
            match fs::remove_file(old) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(Written {
        path: last.path.clone(),
        text,
        figures,
    })
}

/// Write a new note into `folder`, never over an existing file.
fn new_note(
    folder: &Path,
    source: Source<'_>,
    base: &str,
    pages: &[Page<'_>],
) -> ApiResult<Written> {
    let figures_used = pages
        .iter()
        .any(|p| p.md.as_bytes().contains(&b']') && figure_links(p.md).next().is_some());
    let attachments = folder.join(ATTACHMENTS);
    if figures_used {
        fs::create_dir_all(&attachments)?;
    }
    let mut n = 1;
    loop {
        let stem = numbered(base, n);
        n += 1;
        let note = folder.join(format!("{stem}.md"));
        let dir = attachments.join(&stem);
        if note.exists() || (figures_used && dir.exists()) || !ensure_pdf(source.file, &note)? {
            continue;
        }
        if figures_used {
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        let (text, copies) = note_text(source, pages, &note);
        let figures = copy_figures(&dir, &copies, false)?;
        match write_new(&note, text.as_bytes()) {
            Ok(()) => {
                return Ok(Written {
                    path: note,
                    text,
                    figures,
                });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(ApiError::Io(format!("{}: {e}", note.display()))),
        }
    }
}

fn companion(note: &Path) -> PathBuf {
    let dir = note.parent().unwrap_or(Path::new("/"));
    let books = dir.join("Books");
    let pdf_dir = if books.is_dir() {
        books.join(".pdf")
    } else {
        dir.join(".pdf")
    };
    pdf_dir.join(format!("{}.pdf", stem_of(note)))
}

// Publish a complete copy without overwriting a different book.
fn ensure_pdf(file: &Path, note: &Path) -> io::Result<bool> {
    let path = companion(note);
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    if !path.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        io::copy(&mut fs::File::open(file)?, &mut tmp)?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(&path) {
            Ok(_) => return Ok(true),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.error),
        }
    }
    if !path.is_file() || fs::metadata(&path)?.len() != fs::metadata(file)?.len() {
        return Ok(false);
    }
    let digest = |p: &Path| -> io::Result<_> {
        Ok(blake3::Hasher::new()
            .update_reader(fs::File::open(p)?)?
            .finalize())
    };
    Ok(digest(&path)? == digest(file)?)
}

fn require_pdf(file: &Path, note: &Path) -> ApiResult<()> {
    if !ensure_pdf(file, note)? {
        return Err(ApiError::Io(format!(
            "A different file already exists at {}",
            companion(note).display()
        )));
    }
    Ok(())
}

pub fn prepare(
    pages: &[Page<'_>],
    cleanup: bool,
    continuations: &[u32],
    joins: &BTreeMap<u32, Join>,
) -> ApiResult<BTreeMap<u32, String>> {
    let mut out = BTreeMap::new();
    if cleanup && pages.len() >= 3 {
        let mut counts = BTreeMap::new();
        let edges = |s: &str| {
            [
                s.trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                s.trim()
                    .lines()
                    .next_back()
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            ]
        };
        for p in pages {
            for (side, line) in edges(p.md).into_iter().enumerate() {
                if line.len() <= 120
                    && !line.is_empty()
                    && !line.contains(['`', '$', '|', '[', '#', '<', '>', '~'])
                    && !line.ends_with(['.', ':', '?', '!'])
                {
                    *counts.entry((side, line)).or_insert(0usize) += 1;
                }
            }
        }
        for p in pages {
            let mut md = p.md.trim();
            if md.lines().count() < 2 {
                continue;
            }
            for (side, line) in edges(md).into_iter().enumerate() {
                if counts.get(&(side, line)).copied().unwrap_or_default() * 3 < pages.len() * 2 {
                    continue;
                }
                let rest = if side == 0 {
                    md.split_once('\n').map(|x| x.1)
                } else {
                    md.rsplit_once('\n').map(|x| x.0)
                };
                if let Some(s) = rest
                    && !s.trim().is_empty()
                {
                    md = s.trim();
                }
            }
            if md != p.md.trim() {
                out.insert(p.page, md.to_string());
            }
        }
    }
    for n in continuations
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .rev()
    {
        let i = pages
            .binary_search_by_key(&n, |p| p.page)
            .map_err(|_| ApiError::Invalid("Missing continuation".into()))?;
        if i + 1 >= pages.len()
            || pages[i + 1].page != n + 1
            || joins.contains_key(&n)
            || joins.contains_key(&(n + 1))
            || joins.contains_key(&n.saturating_sub(1))
        {
            return Err(ApiError::Invalid(
                "Choose adjacent prose pages outside a code join".into(),
            ));
        }
        let a = out.remove(&n).unwrap_or_else(|| pages[i].md.into());
        let b = out
            .remove(&(n + 1))
            .unwrap_or_else(|| pages[i + 1].md.into());
        let (first, rest) = b
            .trim_start()
            .split_once('\n')
            .unwrap_or((b.trim_start(), ""));
        if first.is_empty()
            || first.contains("](fig")
            || first.contains("```")
            || a.trim_end().ends_with("```")
        {
            return Err(ApiError::Invalid(
                "Check the paragraph break before joining".into(),
            ));
        }
        let mut text = a.trim_end().to_owned();
        if text.ends_with('-') {
            text.pop();
        } else {
            text.push(' ');
        }
        text.push_str(first);
        out.insert(n, text);
        out.insert(n + 1, rest.to_owned());
    }
    Ok(out)
}

fn pdf_link(note: &Path) -> String {
    let pdf = companion(note);
    let name = pdf
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rel = note
        .parent()
        .and_then(|dir| pdf.strip_prefix(dir).ok())
        .unwrap_or(&pdf);
    let rel_str = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    let encoded = utf8_percent_encode(&rel_str, IN_LINK);
    format!("[{name}]({encoded})")
}

fn note_text(
    source: Source<'_>,
    pages: &[Page<'_>],
    note: &Path,
) -> (String, Vec<(PathBuf, String)>) {
    let stem = &stem_of(note);
    let top_pdf_link = pdf_link(note);
    let url = source
        .source_links
        .then(|| utf8_percent_encode(&companion(note).to_string_lossy(), IN_LINK).to_string());
    let mut text = if source.template.is_some() {
        String::new()
    } else {
        format!("{}{top_pdf_link}\n\n", front_matter(source))
    };
    text.reserve(pages.iter().map(|p| p.md.len() + 2).sum());
    let mut copies = Vec::new();
    for p in pages {
        let (md, used) = relink(p.md, p.page, stem);
        copies.extend(used.into_iter().map(|k| {
            (
                p.figures.join(figure_name(k as usize)),
                figure_file(p.page, k),
            )
        }));
        let md = md.trim();
        if !md.is_empty() {
            text.push_str(md);
        }
        if let Some(url) = &url {
            text.push_str(&format!(
                "\n\n[Source · page {}](file://{url}#page={})",
                p.page, p.page
            ));
        }
        if !md.is_empty() || url.is_some() {
            text.push_str("\n\n");
        }
    }
    text.truncate(text.trim_end().len());
    text.push('\n');
    if let Some(template) = source.template {
        let mut out = String::new();
        let mut rest = template;
        while let Some((before, after)) = rest.split_once("{{") {
            out.push_str(before);
            let Some((token, tail)) = after.split_once("}}") else {
                out.push_str("{{");
                out.push_str(after);
                rest = "";
                break;
            };
            rest = tail;
            match token {
                "content" => out.push_str(text.trim_end()),
                "title" => out.push_str(stem),
                "source" => out.push_str(source.pdf),
                "pdf_link" => out.push_str(&top_pdf_link),
                "model" => out.push_str(source.ocr),
                "metadata" => out.push_str(front_matter(source).trim_end()),
                "pages" => {
                    if let (Some(first), Some(last)) = (pages.first(), pages.last()) {
                        out.push_str(&format!("{}–{}", first.page, last.page));
                    }
                }
                _ => {
                    out.push_str("{{");
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        text = out;
    }
    (text, copies)
}

/// Figures each thread copies, at least, when a note is saved.
const FIGURES_PER_LANE: usize = 8;

/// Copy each figure of `copies` into `dir` under its name, over a file of
/// that name if `over`. Returns the files written. A figure the cache lost is
/// skipped: its embed stays, pointing nowhere, rather than failing the note.
/// Each figure is flushed to the disk on its own, a few milliseconds apiece,
/// so a book's hundreds go on a few threads.
fn copy_figures(dir: &Path, copies: &[(PathBuf, String)], over: bool) -> ApiResult<Vec<PathBuf>> {
    if copies.is_empty() {
        return Ok(Vec::new());
    }
    in_lanes(copies, FIGURES_PER_LANE, |_, (from, name)| {
        let to = dir.join(name);
        let written = if over {
            match fs::read(from) {
                Ok(bytes) => write_atomic(&to, &bytes)
                    .map_err(|e| ApiError::Io(format!("{}: {e}", to.display()))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
                Err(e) => Err(e.into()),
            }
        } else {
            match fs::copy(from, &to) {
                Ok(_) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
                Err(e) => Err(e.into()),
            }
        };
        Some(written.map(|()| to))
    })
    .into_iter()
    .collect()
}

/// The link that opens `note` in Orchid (which picks the vault holding it,
/// or else opens its folder as one).
pub fn open_url(note: &Path) -> String {
    format!(
        "orchid://open?path={}",
        utf8_percent_encode(&note.to_string_lossy(), IN_URL)
    )
}

/// The record key and note name of a save of the document `id`, whose PDF is
/// named `pdf`: the whole of it, or pages `from` to `to` as a note of its own
/// (`<name> p4`, `<name> p120–145`), with its own record of saves.
pub fn note_of(id: &str, pdf: &str, part: Option<(u32, u32)>) -> (String, String) {
    let name = note_name(pdf);
    match part {
        None => (id.to_string(), name),
        Some((from, to)) if from == to => (format!("{id}@{from}-{to}"), format!("{name} p{from}")),
        Some((from, to)) => (format!("{id}@{from}-{to}"), format!("{name} p{from}–{to}")),
    }
}

/// The note's name for the PDF `source`: without `.pdf`, without characters
/// a file or wiki-link name can't hold.
fn note_name(source: &str) -> String {
    let stem = match source.len().checked_sub(4) {
        Some(at) if source.is_char_boundary(at) && source[at..].eq_ignore_ascii_case(".pdf") => {
            &source[..at]
        }
        _ => source,
    };
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|#^[]".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let name = words.join(" ");
    let name = name.trim_start_matches('.');
    let name: String = name.chars().take(150).collect();
    let name = name.trim();
    if name.is_empty() {
        "document".into()
    } else {
        name.to_string()
    }
}

fn numbered(base: &str, n: u32) -> String {
    if n <= 1 {
        base.to_string()
    } else {
        format!("{base} {n}")
    }
}

fn figure_file(page: u32, k: u32) -> String {
    format!("p{page}-{}", figure_name(k as usize))
}

/// Whether `name` is one `figure_file` gives.
fn is_figure_file(name: &str) -> bool {
    name.strip_prefix('p')
        .and_then(|n| n.split_once('-'))
        .is_some_and(|(page, fig)| {
            !page.is_empty()
                && page.bytes().all(|b| b.is_ascii_digit())
                && figure_number(fig).is_some()
        })
}

/// A note's name without `.md`, as its figure folder is named.
fn stem_of(note: &Path) -> String {
    note.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn front_matter(source: Source<'_>) -> String {
    let quoted = source.pdf.replace('\\', "\\\\").replace('"', "\\\"");
    format!("---\nsource: \"{quoted}\"\nocr: {}\n---\n\n", source.ocr)
}

/// The figure numbers `md` embeds, in order, each once.
/// `md` with each `](figK.png)` pointing at the figure's copy in the note's
/// attachments, and the figure numbers it uses.
fn relink<'a>(md: &'a str, page: u32, stem: &str) -> (Cow<'a, str>, Vec<u32>) {
    if !md.as_bytes().contains(&b']') {
        return (Cow::Borrowed(md), Vec::new());
    }
    let mut links = figure_links(md).peekable();
    if links.peek().is_none() {
        return (Cow::Borrowed(md), Vec::new());
    }
    let mut used = Vec::new();
    let folder = utf8_percent_encode(stem, IN_LINK).to_string();
    let mut out = String::with_capacity(md.len());
    let mut done = 0;
    for (start, end, k) in links {
        if !used.contains(&k) {
            used.push(k);
        }
        out.push_str(&md[done..start]);
        out.push_str(&format!(
            "]({ATTACHMENTS}/{folder}/{})",
            figure_file(page, k)
        ));
        done = end;
    }
    out.push_str(&md[done..]);
    (Cow::Owned(out), used)
}

/// Create `path` with `bytes`; an error if anything is there already.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = fs::File::create_new(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[derive(Deserialize, Default)]
pub struct Join {
    pub indent: u8,
    pub columns: Option<[Vec<u8>; 2]>,
}

pub fn join_code(left: &str, right: &str, rule: &Join) -> ApiResult<(String, String)> {
    let bad = || ApiError::Invalid("The code fences changed. Review the join again.".into());
    let before = left.trim_end().strip_suffix("\n```").ok_or_else(bad)?;
    let (opening, body) = right.trim_start().split_once('\n').ok_or_else(bad)?;
    if !opening.starts_with("```") || !before.contains("```") {
        return Err(bad());
    }
    let (code, tail) = body.split_once("\n```").ok_or_else(bad)?;
    let start = before.rfind("```").ok_or_else(bad)?;
    let head = start + before[start..].find('\n').ok_or_else(bad)? + 1;
    let align = |code: &str, side: usize| -> ApiResult<String> {
        let columns = rule.columns.as_ref().map(|c| &c[side]);
        if let Some(v) = columns
            && (v.len() != code.split('\n').count() || v.iter().any(|&n| n > 48))
        {
            return Err(bad());
        }
        let extra = if side == 1 { rule.indent as usize } else { 0 };
        Ok(code
            .split('\n')
            .enumerate()
            .map(|(i, line)| {
                let (spaces, text) =
                    columns.map_or((0, line), |c| (c[i] as usize, line.trim_start()));
                format!("{}{text}", " ".repeat(spaces + extra))
            })
            .collect::<Vec<_>>()
            .join("\n"))
    };
    let first = align(&before[head..], 0)?;
    let continuation = align(code, 1)?;
    Ok((
        format!("{}{first}\n{continuation}\n```", &before[..head]),
        tail.to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_join_keeps_indentation_and_prose() {
        let (left, right) = join_code(
            "intro\n```py\ndef test():\n```",
            "```py\nreturn 1\n```\nend",
            &Join {
                indent: 4,
                columns: None,
            },
        )
        .unwrap();
        assert_eq!(left, "intro\n```py\ndef test():\n    return 1\n```");
        assert_eq!(right.trim(), "end");
        assert!(join_code("plain text", "more", &Join::default()).is_err());
    }

    #[test]
    fn pdf_columns_repair_both_halves_without_changing_code() {
        let rule = Join {
            indent: 0,
            columns: Some([vec![0, 4], vec![0, 4]]),
        };
        let (left, tail) = join_code(
            "```py\nif a:\nx()\n```",
            "```py\n    else:\ny()\n```",
            &rule,
        )
        .unwrap();
        assert_eq!(left, "```py\nif a:\n    x()\nelse:\n    y()\n```");
        assert!(tail.is_empty());
    }

    const DOC: &str = "0123456789abcdef";
    fn x_pdf() -> Source<'static> {
        Source {
            file: Path::new("cloud/fixtures/maths-3p.pdf"),
            source_links: false,
            pdf: "x.pdf",
            template: None,
            ocr: "lighton-3-4b",
        }
    }

    fn figs(dir: &Path, names: &[&str]) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        for (i, n) in names.iter().enumerate() {
            fs::write(dir.join(n), [i as u8 + 1]).unwrap();
        }
        dir.to_path_buf()
    }

    /// `new_note`'s path.
    fn save(folder: &Path, pdf: &str, pages: &[Page<'_>]) -> ApiResult<PathBuf> {
        let source = Source { pdf, ..x_pdf() };
        new_note(folder, source, &note_name(pdf), pages).map(|w| w.path)
    }

    #[test]
    fn names_drop_pdf_and_bad_characters() {
        assert_eq!(note_name("Paper.pdf"), "Paper");
        assert_eq!(note_name("Paper.PDF"), "Paper");
        assert_eq!(note_name("a/b: c?.pdf"), "a b c");
        assert_eq!(note_name("..hidden.pdf"), "hidden");
        assert_eq!(note_name(".pdf"), "document");
        assert_eq!(note_name("notes"), "notes");
        assert_eq!(note_name("Ünïcode ✓.pdf"), "Ünïcode ✓");
    }

    #[test]
    fn relinks_figures_and_encodes_spaces() {
        let (md, used) = relink(
            "a ![x \\] y](fig1.png) b ![](fig2.png) ![again](fig1.png) [not](fig.png) ](figs)",
            3,
            "My Paper (2)",
        );
        assert_eq!(
            md,
            "a ![x \\] y](.attachments/My%20Paper%20%282%29/p3-fig1.png) b \
             ![](.attachments/My%20Paper%20%282%29/p3-fig2.png) \
             ![again](.attachments/My%20Paper%20%282%29/p3-fig1.png) [not](fig.png) ](figs)"
        );
        assert_eq!(used, [1, 2]);
        assert_eq!(
            relink("![a](fig2.png) ![b](fig10.png)", 1, "book").1,
            [2, 10]
        );
    }

    #[test]
    fn template_keeps_links_and_never_interprets_page_text() {
        let dir = tempfile::tempdir().unwrap();
        let figures = figs(dir.path(), &["fig1.png"]);
        let source = Source {
            template: Some("# {{title}} {{unknown}} {{broken {{content}}"),
            ..x_pdf()
        };
        let pages = [Page {
            page: 3,
            md: "{{title}} ![a](fig1.png)",
            figures: &figures,
        }];
        let (text, copies) = note_text(source, &pages, Path::new("Notes.md"));
        assert_eq!(
            text,
            "# Notes {{unknown}} {{broken {{title}} ![a](.attachments/Notes/p3-fig1.png)\n"
        );
        assert_eq!(
            copies,
            vec![(figures.join("fig1.png"), "p3-fig1.png".into())]
        );
    }

    #[test]
    fn cleanup_and_joins_are_scoped_to_export() {
        let texts = [
            "Top\nA hy-\nBottom",
            "Top\nphen splits\nBottom",
            "Top\nhere.\nBottom",
        ];
        let pages: Vec<_> = texts
            .iter()
            .enumerate()
            .map(|(i, md)| Page {
                page: i as u32 + 1,
                md,
                figures: Path::new("."),
            })
            .collect();
        let result = prepare(&pages, true, &[2, 1, 1], &BTreeMap::new()).unwrap();
        assert_eq!(result[&1], "A hyphen splits here.");
        assert_eq!(result[&2], "");
        assert!(prepare(&pages, false, &[3], &BTreeMap::new()).is_err());
        assert!(
            prepare(&pages, false, &[], &BTreeMap::new())
                .unwrap()
                .is_empty()
        );
        assert!(
            note_text(
                Source {
                    source_links: true,
                    ..x_pdf()
                },
                &pages,
                Path::new("/My Book.md")
            )
            .0
            .contains("file:///.pdf/My%20Book.pdf#page=2")
        );
        assert_eq!(pages[0].md, texts[0]);
    }

    #[test]
    fn writes_note_and_figures() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("vault");
        fs::create_dir(&out).unwrap();
        let p1 = figs(&dir.path().join("c1"), &["fig1.png"]);
        let p2 = figs(&dir.path().join("c2"), &[]);
        let pages = [
            Page {
                page: 1,
                md: "# Title\n\n![a plot](fig1.png)",
                figures: &p1,
            },
            Page {
                page: 2,
                md: "Some $x^2$ text.",
                figures: &p2,
            },
        ];
        let note = save(&out, "My \"Paper\".pdf", &pages).unwrap();
        assert_eq!(note, out.join("My Paper.md"));
        assert_eq!(
            fs::read_to_string(&note).unwrap(),
            "---\nsource: \"My \\\"Paper\\\".pdf\"\nocr: lighton-3-4b\n---\n\n\
             [My Paper.pdf](.pdf/My%20Paper.pdf)\n\n\
             # Title\n\n![a plot](.attachments/My%20Paper/p1-fig1.png)\n\n\
             Some $x^2$ text.\n"
        );
        assert_eq!(
            fs::read(out.join(".attachments/My Paper/p1-fig1.png")).unwrap(),
            [1]
        );

        // Again: numbered, nothing overwritten.
        let second = save(&out, "My \"Paper\".pdf", &pages).unwrap();
        assert_eq!(second, out.join("My Paper 2.md"));
        assert!(
            fs::read_to_string(&second)
                .unwrap()
                .contains("](.attachments/My%20Paper%202/p1-fig1.png)")
        );
        assert!(out.join(".attachments/My Paper 2/p1-fig1.png").is_file());
        assert!(fs::read_to_string(&note).unwrap().contains("My%20Paper/p1"));

        // A figure folder left from a deleted note isn't reused.
        fs::remove_file(out.join("My Paper 2.md")).unwrap();
        let third = save(&out, "My \"Paper\".pdf", &pages).unwrap();
        assert_eq!(third, out.join("My Paper 3.md"));
    }

    #[test]
    fn a_note_without_figures_makes_no_attachments_folder() {
        let dir = tempfile::tempdir().unwrap();
        let p = figs(&dir.path().join("c"), &[]);
        let pages = [Page {
            page: 4,
            md: "text",
            figures: &p,
        }];
        let note = save(dir.path(), "x.pdf", &pages).unwrap();
        assert!(!dir.path().join(".attachments").exists());
        assert!(
            fs::read_to_string(note)
                .unwrap()
                .ends_with("---\n\n[x.pdf](.pdf/x.pdf)\n\ntext\n")
        );
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let saves = Saves::new(dir.path().join("saves.json"));
        let r = saves.save(DOC, "x", &dir.path().join("nope"), x_pdf(), &[], None);
        assert!(matches!(r, Err(ApiError::Folder(_))), "{r:?}");
        assert!(!dir.path().join("nope").exists());
    }

    /// A folder to save into, a cache page with figures 1 and 2, and the
    /// record of saves.
    struct Setup {
        dir: tempfile::TempDir,
        out: PathBuf,
        cache: PathBuf,
        saves: Saves,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let cache = figs(&dir.path().join("cache"), &["fig1.png", "fig2.png"]);
        let saves = Saves::new(dir.path().join("data/saves.json"));
        Setup {
            dir,
            out,
            cache,
            saves,
        }
    }

    impl Setup {
        fn save(&self, md: &str, mode: Option<Mode>) -> ApiResult<Saved> {
            self.save_in(&self.out, md, mode)
        }

        fn save_in(&self, folder: &Path, md: &str, mode: Option<Mode>) -> ApiResult<Saved> {
            let pages = [Page {
                page: 1,
                md,
                figures: &self.cache,
            }];
            self.saves.save(DOC, "x", folder, x_pdf(), &pages, mode)
        }

        fn figure(&self, k: u32) -> PathBuf {
            self.out.join(format!(".attachments/x/p1-fig{k}.png"))
        }

        fn records(&self) -> String {
            fs::read_to_string(self.dir.path().join("data/saves.json")).unwrap()
        }
    }

    const BOTH: &str = "a ![](fig1.png) b ![](fig2.png)";

    #[test]
    fn saving_the_same_note_again_writes_nothing() {
        let s = setup();
        let first = s.save(BOTH, None).unwrap();
        let records = s.records();
        let modified = fs::metadata(&first.path).unwrap().modified().unwrap();
        fs::remove_file(s.figure(1)).unwrap();
        let again = s.save(BOTH, None).unwrap();
        assert_eq!(
            again,
            Saved {
                path: first.path.clone(),
                unchanged: true
            }
        );
        assert_eq!(
            fs::metadata(&first.path).unwrap().modified().unwrap(),
            modified
        );
        assert_eq!(s.records(), records);
        assert!(!s.figure(1).exists(), "nothing written, figures included");
        assert_eq!(
            fs::read_dir(&s.out).unwrap().count(),
            3,
            "x.md, .attachments, .pdf"
        );
    }

    #[test]
    fn books_folder_receives_companion_pdf() {
        let s = setup();
        fs::create_dir(s.out.join("Books")).unwrap();
        let saved = s.save("hello", None).unwrap();
        assert_eq!(saved.path, s.out.join("x.md"));
        assert!(s.out.join("Books/.pdf/x.pdf").is_file());
        assert!(!s.out.join(".pdf/x.pdf").exists());
    }

    #[test]
    fn a_different_pdf_is_never_overwritten() {
        let s = setup();
        let dir = s.out.join(".pdf");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("x.pdf"), b"another book").unwrap();
        let saved = s.save("one", None).unwrap();
        assert_eq!(saved.path, s.out.join("x 2.md"));
        assert_eq!(fs::read(dir.join("x.pdf")).unwrap(), b"another book");
        let copy = dir.join("x 2.pdf");
        let mut bytes = fs::read(x_pdf().file).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), bytes);
        bytes[0] ^= 1;
        fs::write(&copy, &bytes).unwrap();
        assert!(s.save("two", Some(Mode::Replace)).is_err());
        assert_eq!(fs::read(copy).unwrap(), bytes);
        assert!(fs::read_to_string(saved.path).unwrap().ends_with("one\n"));
    }

    #[test]
    fn a_changed_note_asks_first_and_says_whether_it_was_edited() {
        let s = setup();
        s.save(BOTH, None).unwrap();
        let note = s.out.join("x.md");
        assert_eq!(s.save("other", None), Err(ApiError::Saved("x.md".into())));
        fs::write(&note, "edited in Obsidian").unwrap();
        assert_eq!(
            s.save("other", None),
            Err(ApiError::SavedEdited("x.md".into()))
        );
        // Even when the pages haven't changed.
        assert_eq!(
            s.save(BOTH, None),
            Err(ApiError::SavedEdited("x.md".into()))
        );
        assert_eq!(fs::read_to_string(&note).unwrap(), "edited in Obsidian");
    }

    #[test]
    fn replace_writes_over_the_note_and_removes_only_its_unused_figures() {
        let s = setup();
        s.save(BOTH, None).unwrap();
        let note = s.out.join("x.md");
        fs::write(&note, "edited in Obsidian").unwrap();
        let mine = s.out.join(".attachments/x/mine.png");
        fs::write(&mine, "mine").unwrap();
        fs::write(s.figure(2), "stale").unwrap();
        // A record naming a file it never wrote can't make it go.
        let outside = s.out.join("keep.png");
        fs::write(&outside, "keep").unwrap();
        let mut records: BTreeMap<String, Record> = serde_json::from_str(&s.records()).unwrap();
        let rec = records.get_mut(DOC).unwrap();
        rec.figures.push(outside.clone());
        rec.figures.push(s.out.join(".attachments/x/mine.png"));
        s.saves.store(&records).unwrap();

        let saved = s.save("only ![](fig2.png)", Some(Mode::Replace)).unwrap();
        assert_eq!(
            saved,
            Saved {
                path: note.clone(),
                unchanged: false
            }
        );
        assert!(
            fs::read_to_string(&note)
                .unwrap()
                .ends_with("only ![](.attachments/x/p1-fig2.png)\n")
        );
        assert!(!s.figure(1).exists(), "no longer used");
        assert_eq!(fs::read(s.figure(2)).unwrap(), [2], "written over");
        assert!(mine.is_file() && outside.is_file());
        let rec = s.saves.record(DOC).unwrap();
        assert_eq!(rec.figures, [s.figure(2)]);
        // Nothing else in the folder; no temporary files.
        let mut names: Vec<_> = fs::read_dir(&s.out)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [".attachments", ".pdf", "keep.png", "x.md"]);
        assert!(s.save("only ![](fig2.png)", None).unwrap().unchanged);
    }

    #[test]
    fn new_numbers_and_the_record_follows_it() {
        let s = setup();
        s.save(BOTH, None).unwrap();
        let second = s.save("other", Some(Mode::New)).unwrap();
        assert_eq!(second.path, s.out.join("x 2.md"));
        assert!(s.out.join("x.md").is_file());
        // The next save compares with the new note.
        assert!(s.save("other", None).unwrap().unchanged);
        assert_eq!(s.save(BOTH, None), Err(ApiError::Saved("x 2.md".into())));
    }

    #[test]
    fn without_a_note_to_compare_a_save_is_new() {
        let s = setup();
        // Replace with no record yet.
        let first = s.save(BOTH, Some(Mode::Replace)).unwrap();
        assert_eq!(first.path, s.out.join("x.md"));
        // Another folder.
        let other = s.dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let there = s.save_in(&other, BOTH, None).unwrap();
        assert_eq!((there.path, there.unchanged), (other.join("x.md"), false));
        // The note gone.
        fs::remove_file(other.join("x.md")).unwrap();
        let again = s.save_in(&other, "text", Some(Mode::Replace)).unwrap();
        assert_eq!((again.path, again.unchanged), (other.join("x.md"), false));
        // The next save compares with that note.
        assert!(s.save_in(&other, "text", None).unwrap().unchanged);
    }

    #[test]
    fn figure_files_are_told_apart() {
        for name in ["p1-fig1.png", "p12-fig30.png"] {
            assert!(is_figure_file(name), "{name}");
        }
        for name in [
            "p1-fig.png",
            "p-fig1.png",
            "x1-fig1.png",
            "p1-fig1.jpg",
            "mine.png",
        ] {
            assert!(!is_figure_file(name), "{name}");
        }
    }

    #[test]
    fn notes_get_an_orchid_link() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("My Vault");
        let notes = vault.join("Ünï notes #1");
        let note = notes.join("a&b?c 100%.md");
        let url = open_url(&note);
        let encoded = url.strip_prefix("orchid://open?path=").unwrap();
        assert!(
            encoded.ends_with("/My%20Vault/%C3%9Cn%C3%AF%20notes%20%231/a%26b%3Fc%20100%25.md"),
            "{encoded}"
        );
        assert!(!encoded.contains([' ', '#', '?', '&']), "{encoded}");
        let decoded = percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .unwrap();
        assert_eq!(decoded, note.to_string_lossy());
        assert_eq!(
            open_url(Path::new("/a-b_c.d~e/f.md")),
            "orchid://open?path=/a-b_c.d~e/f.md"
        );
    }
}
