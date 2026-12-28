//! Fast lazy zero-copy PDF reader for `keys_of`.
//!
//! Avoids parsing unused PDF objects (such as structure trees, annotations,
//! outlines, and unreferenced streams) and hashes stream payloads directly from
//! the input slice without copying them. Falls back to `lopdf::Document` for
//! encrypted, repaired, or non-standard PDFs.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use lopdf::xref::{Xref, XrefEntry, XrefType};
use lopdf::{DEFAULT_MAX_DECOMPRESSED_SIZE, Dictionary, Object, ObjectId, ObjectStream, Stream};

use super::pdf::{MAX_DEPTH, NOT_DRAWN, hash_bytes};

/// Compute page keys lazily without loading the whole PDF. Returns `None` if
/// the PDF needs full `lopdf::Document` recovery or decryption.
pub(super) fn lazy_keys_of(bytes: &[u8]) -> Option<Vec<String>> {
    let offset = if bytes.starts_with(b"%PDF-") {
        0
    } else {
        bytes.windows(5).position(|w| w == b"%PDF-")?
    };
    let buf = &bytes[offset..];
    // Reject missing header early (matches lopdf).
    if !buf.starts_with(b"%PDF-") {
        return None;
    }

    let (xref, trailer) = load_xref_and_trailer(buf)?;
    if trailer.iter().any(|(k, _)| k.as_ref() == b"Encrypt") {
        return None;
    }

    let mut reader = LazyPdf {
        buf,
        xref,
        obj_streams: HashMap::new(),
        node_dicts: HashMap::new(),
        seen: Vec::new(),
    };

    let root_id = match dict_get(&trailer, b"Root")? {
        LazyObj::Reference(id) => *id,
        _ => return None,
    };
    let pages_root_id = {
        let root_dict = reader.get_dict(root_id)?;
        match dict_get(&root_dict, b"Pages")? {
            LazyObj::Reference(id) => *id,
            _ => return None,
        }
    };

    let pages = reader.collect_pages(pages_root_id)?;
    if pages.is_empty() {
        return None;
    }

    let mut hasher = LazyHasher {
        pdf: &mut reader,
        memo: HashMap::new(),
    };
    let mut keys = Vec::with_capacity(pages.len());
    for page in pages {
        keys.push(hasher.page_key(page)?);
    }
    Some(keys)
}

type LazyDict<'a> = Vec<(Cow<'a, [u8]>, LazyObj<'a>)>;

enum LazyObj<'a> {
    Null,
    Boolean(bool),
    Integer(i64),
    Real(f64),
    Name(Cow<'a, [u8]>),
    String(Cow<'a, [u8]>),
    Array(Vec<LazyObj<'a>>),
    Dictionary(LazyDict<'a>),
    Stream {
        dict: LazyDict<'a>,
        content: &'a [u8],
    },
    Reference(ObjectId),
}

fn dict_get<'a, 'b>(
    dict: &'b [(Cow<'a, [u8]>, LazyObj<'a>)],
    key: &[u8],
) -> Option<&'b LazyObj<'a>> {
    dict.iter()
        .rfind(|(k, _)| k.as_ref() == key)
        .map(|(_, v)| v)
}

struct LazyPdf<'a> {
    buf: &'a [u8],
    xref: Xref,
    obj_streams: HashMap<u32, Arc<ObjectStream>>,
    /// Cached page-tree dictionaries (`Page` / `Pages`) for `inherited()` and `collect_pages`.
    node_dicts: HashMap<ObjectId, Arc<LazyDict<'a>>>,
    seen: Vec<ObjectId>,
}

impl<'a> LazyPdf<'a> {
    fn collect_pages(&mut self, pages_root: ObjectId) -> Option<Vec<ObjectId>> {
        let mut pages = Vec::new();
        let mut stack: Vec<(ObjectId, usize)> = vec![(pages_root, 0)];
        let mut visited_nodes: HashSet<ObjectId> = HashSet::new();
        let mut iter_left = self.xref.entries.len().max(1024);

        while let Some((node_id, depth)) = stack.pop() {
            if depth > 256 || !visited_nodes.insert(node_id) {
                return None;
            }
            let dict = self.get_node_dict(node_id)?;
            match dict_get(&dict, b"Type") {
                Some(LazyObj::Name(t)) if t.as_ref() == b"Page" => {
                    pages.push(node_id);
                }
                Some(LazyObj::Name(t)) if t.as_ref() == b"Pages" => {
                    let kids_obj = dict_get(&dict, b"Kids")?;
                    let mut kids_refs = Vec::new();
                    self.extract_refs(kids_obj, &mut kids_refs, 0)?;
                    for kid_id in kids_refs.into_iter().rev() {
                        if iter_left == 0 {
                            return None;
                        }
                        iter_left -= 1;
                        stack.push((kid_id, depth + 1));
                    }
                }
                _ => {
                    // Handle nodes missing explicit /Type if they have /Kids vs not, by falling back.
                    return None;
                }
            }
        }
        Some(pages)
    }

    fn extract_refs(
        &mut self,
        obj: &LazyObj<'a>,
        out: &mut Vec<ObjectId>,
        depth: usize,
    ) -> Option<()> {
        if depth > 16 {
            return None;
        }
        match obj {
            LazyObj::Array(arr) => {
                for item in arr {
                    if let LazyObj::Reference(id) = item {
                        out.push(*id);
                    }
                }
                Some(())
            }
            LazyObj::Reference(id) => {
                let target = self.get_object(*id)?;
                match target {
                    Fetched::Borrowed(o) => self.extract_refs(&o, out, depth + 1),
                    Fetched::Compressed(os, cid) => extract_refs_lopdf(os.objects.get(&cid)?, out),
                    Fetched::Missing => None,
                }
            }
            _ => None,
        }
    }

    fn get_node_dict(&mut self, id: ObjectId) -> Option<Arc<LazyDict<'a>>> {
        if let Some(cached) = self.node_dicts.get(&id) {
            return Some(Arc::clone(cached));
        }
        let dict = self.get_dict(id)?;
        let arc = Arc::new(dict);
        self.node_dicts.insert(id, Arc::clone(&arc));
        Some(arc)
    }

    fn get_dict(&mut self, id: ObjectId) -> Option<LazyDict<'a>> {
        match self.get_object(id)? {
            Fetched::Borrowed(LazyObj::Dictionary(d))
            | Fetched::Borrowed(LazyObj::Stream { dict: d, .. }) => Some(d),
            Fetched::Compressed(os, cid) => match os.objects.get(&cid)? {
                Object::Dictionary(d) => Some(lopdf_dict_to_lazy(d)),
                Object::Stream(s) => Some(lopdf_dict_to_lazy(&s.dict)),
                _ => None,
            },
            _ => None,
        }
    }

    fn get_object(&mut self, id: ObjectId) -> Option<Fetched<'a>> {
        self.seen.clear();
        self.get_object_inner(id)
    }

    fn get_object_inner(&mut self, id: ObjectId) -> Option<Fetched<'a>> {
        if self.seen.contains(&id) {
            return None;
        }
        self.seen.push(id);
        let Some(entry) = self.xref.get(id.0).cloned() else {
            return Some(Fetched::Missing);
        };
        match entry {
            XrefEntry::Normal { offset, generation } => {
                if generation != id.1 {
                    return Some(Fetched::Missing);
                }
                let off = usize::try_from(offset).ok()?;
                let obj = self.parse_indirect_at(off, id)?;
                Some(Fetched::Borrowed(obj))
            }
            XrefEntry::Compressed { container, .. } => {
                if id.1 != 0 {
                    return Some(Fetched::Missing);
                }
                let obj_stream = self.get_obj_stream(container)?;
                let cid = (id.0, 0);
                if obj_stream.objects.contains_key(&cid) {
                    Some(Fetched::Compressed(obj_stream, cid))
                } else {
                    Some(Fetched::Missing)
                }
            }
            XrefEntry::Free | XrefEntry::UnusableFree => Some(Fetched::Missing),
        }
    }

    fn get_obj_stream(&mut self, container: u32) -> Option<Arc<ObjectStream>> {
        if let Some(cached) = self.obj_streams.get(&container) {
            return Some(Arc::clone(cached));
        }
        let Fetched::Borrowed(LazyObj::Stream { dict, content }) =
            self.get_object_inner((container, 0))?
        else {
            return None;
        };
        let lopdf_dict = lazy_dict_to_lopdf(&dict)?;
        let stream = Stream::new(lopdf_dict, content.to_vec());
        let parsed =
            ObjectStream::new_with_limit(&stream, Some(DEFAULT_MAX_DECOMPRESSED_SIZE)).ok()?;
        let arc = Arc::new(parsed);
        self.obj_streams.insert(container, Arc::clone(&arc));
        Some(arc)
    }

    fn parse_indirect_at(&mut self, offset: usize, expected: ObjectId) -> Option<LazyObj<'a>> {
        let mut cur = self.buf.get(offset..)?;
        cur = skip_space(cur);
        let (rest, num) = parse_u32(cur)?;
        let rest = skip_space(rest);
        let (rest, gen_num) = parse_u16(rest)?;
        let rest = skip_space(rest);
        let rest = rest.strip_prefix(b"obj")?;
        if (num, gen_num) != expected {
            return None;
        }
        let rest = skip_space(rest);
        if rest.starts_with(b"<<") {
            let (after_dict, dict) = parse_dict(rest, MAX_OBJ_DEPTH)?;
            if let Some(data_start) = match_stream_keyword(after_dict) {
                let len = self.resolve_length(&dict)?;
                let after_len = data_start.get(len..)?;
                let after_eol = strip_opt_eol(after_len);
                if !after_eol.starts_with(b"endstream") {
                    return None;
                }
                return Some(LazyObj::Stream {
                    dict,
                    content: &data_start[..len],
                });
            }
            return Some(LazyObj::Dictionary(dict));
        }
        let (_, obj) = parse_direct(rest, MAX_OBJ_DEPTH)?;
        Some(obj)
    }

    fn resolve_length(&mut self, dict: &LazyDict<'a>) -> Option<usize> {
        let val = dict_get(dict, b"Length")?;
        let n = match val {
            LazyObj::Integer(n) => *n,
            LazyObj::Reference(id) => match self.get_object_inner(*id)? {
                Fetched::Borrowed(LazyObj::Integer(n)) => n,
                Fetched::Compressed(os, cid) => match os.objects.get(&cid)? {
                    Object::Integer(n) => *n,
                    _ => return None,
                },
                _ => return None,
            },
            _ => return None,
        };
        usize::try_from(n).ok()
    }

    fn hash_page_contents(&mut self, page_id: ObjectId, hasher: &mut blake3::Hasher) -> Option<()> {
        let dict = self.get_node_dict(page_id)?;
        let Some(contents) = dict_get(&dict, b"Contents") else {
            return Some(());
        };
        self.hash_content_obj(contents, hasher, 0)
    }

    fn hash_content_id(
        &mut self,
        id: ObjectId,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        match self.get_object(id)? {
            Fetched::Borrowed(LazyObj::Stream { content, .. }) => {
                hash_bytes(hasher, content);
            }
            Fetched::Borrowed(other) => self.hash_content_obj(&other, hasher, depth + 1)?,
            Fetched::Compressed(os, cid) => match os.objects.get(&cid)? {
                Object::Array(arr) => {
                    for item in arr {
                        if let Ok(r) = item.as_reference()
                            && let Some(Fetched::Borrowed(LazyObj::Stream { content, .. })) =
                                self.get_object(r)
                        {
                            hash_bytes(hasher, content);
                        }
                    }
                }
                Object::Reference(next) => {
                    self.hash_content_id(*next, hasher, depth + 1)?;
                }
                _ => {}
            },
            Fetched::Missing => {}
        }
        Some(())
    }

    fn hash_content_obj(
        &mut self,
        obj: &LazyObj<'a>,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        if depth >= 128 {
            return Some(());
        }
        match obj {
            LazyObj::Reference(id) => self.hash_content_id(*id, hasher, depth)?,
            LazyObj::Array(arr) => {
                for item in arr {
                    if let LazyObj::Reference(id) = item
                        && let Some(Fetched::Borrowed(LazyObj::Stream { content, .. })) =
                            self.get_object(*id)
                    {
                        hash_bytes(hasher, content);
                    }
                }
            }
            _ => {}
        }
        Some(())
    }
}

enum Fetched<'a> {
    Borrowed(LazyObj<'a>),
    Compressed(Arc<ObjectStream>, ObjectId),
    Missing,
}

fn extract_refs_lopdf(obj: &Object, out: &mut Vec<ObjectId>) -> Option<()> {
    let Object::Array(arr) = obj else {
        return None;
    };
    for item in arr {
        if let Ok(id) = item.as_reference() {
            out.push(id);
        }
    }
    Some(())
}

fn lopdf_dict_to_lazy(d: &Dictionary) -> LazyDict<'static> {
    d.iter()
        .map(|(k, v)| (Cow::Owned(k.clone()), lopdf_obj_to_lazy(v)))
        .collect()
}

fn lopdf_obj_to_lazy(o: &Object) -> LazyObj<'static> {
    match o {
        Object::Null => LazyObj::Null,
        Object::Boolean(b) => LazyObj::Boolean(*b),
        Object::Integer(n) => LazyObj::Integer(*n),
        Object::Real(n) => LazyObj::Real(*n),
        Object::Name(b) => LazyObj::Name(Cow::Owned(b.clone())),
        Object::String(b, _) => LazyObj::String(Cow::Owned(b.clone())),
        Object::Array(arr) => LazyObj::Array(arr.iter().map(lopdf_obj_to_lazy).collect()),
        Object::Dictionary(d) => LazyObj::Dictionary(lopdf_dict_to_lazy(d)),
        Object::Reference(id) => LazyObj::Reference(*id),
        Object::Stream(_) => LazyObj::Null,
    }
}

fn lazy_dict_to_lopdf(d: &LazyDict<'_>) -> Option<Dictionary> {
    let mut out = Dictionary::new();
    for (k, v) in d {
        out.set(k.as_ref().to_vec(), lazy_obj_to_lopdf(v)?);
    }
    Some(out)
}

fn lazy_obj_to_lopdf(o: &LazyObj<'_>) -> Option<Object> {
    Some(match o {
        LazyObj::Null => Object::Null,
        LazyObj::Boolean(b) => Object::Boolean(*b),
        LazyObj::Integer(n) => Object::Integer(*n),
        LazyObj::Real(n) => Object::Real(*n),
        LazyObj::Name(b) => Object::Name(b.as_ref().to_vec()),
        LazyObj::String(b) => Object::string_literal(b.as_ref().to_vec()),
        LazyObj::Array(arr) => {
            let items: Option<Vec<Object>> = arr.iter().map(lazy_obj_to_lopdf).collect();
            Object::Array(items?)
        }
        LazyObj::Dictionary(d) => Object::Dictionary(lazy_dict_to_lopdf(d)?),
        LazyObj::Reference(id) => Object::Reference(*id),
        LazyObj::Stream { .. } => return None,
    })
}

struct LazyHasher<'p, 'a> {
    pdf: &'p mut LazyPdf<'a>,
    memo: HashMap<ObjectId, [u8; 32]>,
}

impl<'p, 'a> LazyHasher<'p, 'a> {
    fn page_key(&mut self, page: ObjectId) -> Option<String> {
        let mut hasher = blake3::Hasher::new();
        self.pdf.hash_page_contents(page, &mut hasher)?;
        for key in [&b"MediaBox"[..], b"CropBox", b"Rotate", b"Resources"] {
            if let Some((node, idx)) = self.inherited(page, key)? {
                hash_bytes(&mut hasher, key);
                self.lazy_obj(&node[idx].1, &mut hasher, 0)?;
            }
        }
        Some(hasher.finalize().to_hex()[..32].to_string())
    }

    fn inherited(
        &mut self,
        page: ObjectId,
        key: &[u8],
    ) -> Option<Option<(Arc<LazyDict<'a>>, usize)>> {
        let mut id = page;
        for _ in 0..MAX_DEPTH {
            let Some(node) = self.pdf.get_node_dict(id) else {
                return Some(None);
            };
            if let Some(idx) = node.iter().rposition(|(k, _)| k.as_ref() == key) {
                return Some(Some((node, idx)));
            }
            let Some(LazyObj::Reference(parent)) = dict_get(&node, b"Parent") else {
                return Some(None);
            };
            id = *parent;
        }
        Some(None)
    }

    fn fetched(
        &mut self,
        obj: &Fetched<'a>,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        match obj {
            Fetched::Borrowed(o) => self.lazy_obj(o, hasher, depth),
            Fetched::Compressed(os, cid) => match os.objects.get(cid) {
                Some(o) => self.lopdf_obj(o, hasher, depth),
                None => Some(()),
            },
            Fetched::Missing => Some(()),
        }
    }

    fn lazy_obj(
        &mut self,
        object: &LazyObj<'a>,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        if depth > MAX_DEPTH {
            return Some(());
        }
        match object {
            LazyObj::Reference(id) => {
                let digest = self.reference(*id, depth)?;
                hasher.update(&digest);
            }
            LazyObj::Dictionary(dict) => self.lazy_dict(dict, hasher, depth)?,
            LazyObj::Array(items) => {
                for item in items {
                    self.lazy_obj(item, hasher, depth + 1)?;
                }
            }
            LazyObj::Stream { dict, content } => {
                self.lazy_dict(dict, hasher, depth)?;
                hash_bytes(hasher, content);
            }
            LazyObj::Integer(n) => hash_bytes(hasher, &n.to_le_bytes()),
            LazyObj::Real(n) => hash_bytes(hasher, &n.to_le_bytes()),
            LazyObj::Boolean(b) => hash_bytes(hasher, &[u8::from(*b)]),
            LazyObj::Name(bytes) | LazyObj::String(bytes) => hash_bytes(hasher, bytes),
            LazyObj::Null => {}
        }
        Some(())
    }

    fn lopdf_obj(
        &mut self,
        object: &Object,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        if depth > MAX_DEPTH {
            return Some(());
        }
        match object {
            Object::Reference(id) => {
                let digest = self.reference(*id, depth)?;
                hasher.update(&digest);
            }
            Object::Dictionary(dict) => self.lopdf_dict(dict, hasher, depth)?,
            Object::Array(items) => {
                for item in items {
                    self.lopdf_obj(item, hasher, depth + 1)?;
                }
            }
            Object::Stream(stream) => {
                self.lopdf_dict(&stream.dict, hasher, depth)?;
                hash_bytes(hasher, &stream.content);
            }
            Object::Integer(n) => hash_bytes(hasher, &n.to_le_bytes()),
            Object::Real(n) => hash_bytes(hasher, &n.to_le_bytes()),
            Object::Boolean(b) => hash_bytes(hasher, &[u8::from(*b)]),
            Object::Name(bytes) | Object::String(bytes, _) => hash_bytes(hasher, bytes),
            Object::Null => {}
        }
        Some(())
    }

    fn lazy_dict(
        &mut self,
        dict: &LazyDict<'a>,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        let mut entries: Vec<(usize, &[u8], &LazyObj<'a>)> = dict
            .iter()
            .enumerate()
            .filter(|(_, (key, _))| !NOT_DRAWN.contains(&key.as_ref()))
            .map(|(i, (k, v))| (i, k.as_ref(), v))
            .collect();
        entries.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(&b.0)));
        // Deduplicate keys keeping the last occurrence (matching IndexMap).
        let mut i = 0;
        while i < entries.len() {
            while i + 1 < entries.len() && entries[i].1 == entries[i + 1].1 {
                i += 1;
            }
            let (_, key, value) = entries[i];
            hash_bytes(hasher, key);
            self.lazy_obj(value, hasher, depth + 1)?;
            i += 1;
        }
        Some(())
    }

    fn lopdf_dict(
        &mut self,
        dict: &Dictionary,
        hasher: &mut blake3::Hasher,
        depth: usize,
    ) -> Option<()> {
        let mut entries: Vec<_> = dict
            .iter()
            .filter(|(key, _)| !NOT_DRAWN.contains(&key.as_slice()))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        for (key, value) in entries {
            hash_bytes(hasher, key);
            self.lopdf_obj(value, hasher, depth + 1)?;
        }
        Some(())
    }

    fn reference(&mut self, id: ObjectId, depth: usize) -> Option<[u8; 32]> {
        if let Some(digest) = self.memo.get(&id) {
            return Some(*digest);
        }
        self.memo.insert(id, [0; 32]);
        let mut hasher = blake3::Hasher::new();
        let object = self.pdf.get_object(id)?;
        self.fetched(&object, &mut hasher, depth + 1)?;
        let digest = *hasher.finalize().as_bytes();
        self.memo.insert(id, digest);
        Some(digest)
    }
}

// ---- XRef and Trailer loading ----

fn find_xref_start(buf: &[u8]) -> Option<usize> {
    let tail_start = buf.len().saturating_sub(4096);
    let tail = &buf[tail_start..];
    let pos = tail.windows(9).rposition(|w| w == b"startxref")?;
    let mut cur = &tail[pos + 9..];
    if cur.first() == Some(&b' ') {
        cur = &cur[1..];
    }
    cur = strip_eol(cur)?;
    while cur.first() == Some(&b' ') {
        cur = &cur[1..];
    }
    let (rest, off) = parse_u64(cur)?;
    let mut rest = rest;
    while rest.first() == Some(&b' ') {
        rest = &rest[1..];
    }
    let rest = strip_eol(rest)?;
    if !rest.starts_with(b"%%EOF") {
        return None;
    }
    usize::try_from(off).ok()
}

fn load_xref_and_trailer(buf: &[u8]) -> Option<(Xref, LazyDict<'_>)> {
    let start = find_xref_start(buf)?;
    let (mut xref, trailer) = parse_xref_at(buf, start)?;
    if let Some(stm) = dict_get(&trailer, b"XRefStm") {
        let LazyObj::Integer(off) = stm else {
            return None;
        };
        let off = usize::try_from(*off).ok()?;
        let (stm_xref, _) = parse_xref_at(buf, off)?;
        xref.merge_hybrid(stm_xref);
    }

    let mut seen = HashSet::new();
    seen.insert(start);
    let mut prev = dict_get(&trailer, b"Prev").and_then(|o| match o {
        LazyObj::Integer(n) => usize::try_from(*n).ok(),
        _ => None,
    });
    let mut sections = 0usize;
    while let Some(off) = prev {
        if !seen.insert(off) || sections > 64 {
            break;
        }
        sections += 1;
        let (mut prev_xref, prev_trailer) = parse_xref_at(buf, off)?;
        if let Some(stm) = dict_get(&prev_trailer, b"XRefStm") {
            let LazyObj::Integer(stm_off) = stm else {
                return None;
            };
            let stm_off = usize::try_from(*stm_off).ok()?;
            let (stm_xref, _) = parse_xref_at(buf, stm_off)?;
            prev_xref.merge_hybrid(stm_xref);
        }
        xref.merge(prev_xref);
        prev = dict_get(&prev_trailer, b"Prev").and_then(|o| match o {
            LazyObj::Integer(n) => usize::try_from(*n).ok(),
            _ => None,
        });
    }
    let count = xref.max_id().checked_add(1)?;
    xref.size = count;
    Some((xref, trailer))
}

fn parse_xref_at(buf: &[u8], offset: usize) -> Option<(Xref, LazyDict<'_>)> {
    let cur = buf.get(offset..)?;
    if cur.starts_with(b"xref") {
        parse_xref_table(cur)
    } else {
        parse_xref_stream(cur)
    }
}

fn parse_xref_table(mut cur: &[u8]) -> Option<(Xref, LazyDict<'_>)> {
    cur = cur.strip_prefix(b"xref")?;
    if cur.first() == Some(&b' ') {
        cur = &cur[1..];
    }
    cur = strip_eol(cur)?;
    let mut xref = Xref::new(0, XrefType::CrossReferenceTable);
    let mut any_section = false;
    loop {
        if cur.starts_with(b"trailer") {
            break;
        }
        let (rest, start) = parse_u64(cur)?;
        let rest = rest.strip_prefix(b" ")?;
        let (rest, count) = parse_u32(rest)?;
        let mut rest = rest;
        if rest.first() == Some(&b' ') {
            rest = &rest[1..];
        }
        rest = strip_eol(rest)?;
        any_section = true;
        for idx in 0..count {
            let (r, offset) = parse_u64(rest)?;
            let r = r.strip_prefix(b" ")?;
            let (r, gen_u32) = parse_u32(r)?;
            let r = r.strip_prefix(b" ")?;
            let kind = *r.first()?;
            if kind != b'n' && kind != b'f' {
                return None;
            }
            let r = &r[1..];
            let r = strip_xref_eol(r)?;
            rest = r;
            if let Some(id) = start
                .checked_add(u64::from(idx))
                .and_then(|v| u32::try_from(v).ok())
            {
                if kind == b'n' {
                    let offset = u32::try_from(offset).ok()?;
                    let generation = u16::try_from(gen_u32).ok()?;
                    xref.insert(id, XrefEntry::Normal { offset, generation });
                } else {
                    xref.insert(id, XrefEntry::Free);
                }
            }
        }
        cur = skip_space(rest);
    }
    if !any_section {
        return None;
    }
    cur = cur.strip_prefix(b"trailer")?;
    cur = skip_space(cur);
    let (_, trailer) = parse_dict(cur, MAX_OBJ_DEPTH)?;
    let size = match dict_get(&trailer, b"Size")? {
        LazyObj::Integer(n) => u32::try_from(*n).ok()?,
        _ => return None,
    };
    xref.size = size;
    Some((xref, trailer))
}

fn parse_xref_stream(cur: &[u8]) -> Option<(Xref, LazyDict<'_>)> {
    let cur = skip_space(cur);
    let (rest, _) = parse_u32(cur)?;
    let rest = skip_space(rest);
    let (rest, _) = parse_u16(rest)?;
    let rest = skip_space(rest);
    let rest = rest.strip_prefix(b"obj")?;
    let rest = skip_space(rest);
    let (after_dict, dict) = parse_dict(rest, MAX_OBJ_DEPTH)?;
    let data_start = match_stream_keyword(after_dict)?;
    let len = match dict_get(&dict, b"Length")? {
        LazyObj::Integer(n) => usize::try_from(*n).ok()?,
        _ => return None,
    };
    let data = data_start.get(..len)?;
    let lopdf_dict = lazy_dict_to_lopdf(&dict)?;
    let mut stream = Stream::new(lopdf_dict, data.to_vec());
    if stream.is_compressed() {
        stream
            .decompress_with_limit(DEFAULT_MAX_DECOMPRESSED_SIZE)
            .ok()?;
    }
    let size = stream.dict.get(b"Size").and_then(Object::as_i64).ok()?;
    let size_u32 = u32::try_from(size).ok()?;
    let mut xref = Xref::new(size_u32, XrefType::CrossReferenceStream);

    let section_indices: Vec<i64> = stream
        .dict
        .get(b"Index")
        .ok()
        .and_then(|o| o.as_array().ok())
        .map(|arr| arr.iter().filter_map(|x| x.as_i64().ok()).collect())
        .unwrap_or_else(|| vec![0, size]);
    let w: Vec<i64> = stream
        .dict
        .get(b"W")
        .ok()
        .and_then(|o| o.as_array().ok())?
        .iter()
        .map(|x| x.as_i64().ok())
        .collect::<Option<Vec<_>>>()?;
    if w.len() < 3 || w[..3].iter().any(|&v| !(0..=8).contains(&v)) {
        return None;
    }
    let (w1, w2, w3) = (w[0] as usize, w[1] as usize, w[2] as usize);
    let entry_width = w1 + w2 + w3;
    if entry_width == 0 {
        return None;
    }

    let mut cursor = Cursor::new(&stream.content);
    for chunk in section_indices.as_chunks::<2>().0 {
        let start = chunk[0];
        let count = chunk[1];
        if start < 0 || count < 0 {
            return None;
        }
        for j in 0..count {
            let entry_type = if w1 > 0 { read_be(&mut cursor, w1)? } else { 1 };
            let f2 = read_be(&mut cursor, w2)?;
            let f3 = read_be(&mut cursor, w3)?;
            let id = u32::try_from(start + j).ok()?;
            match entry_type {
                0 => xref.insert(id, XrefEntry::Free),
                1 => {
                    let offset = u32::try_from(f2).ok()?;
                    let generation = u16::try_from(f3).ok()?;
                    xref.insert(id, XrefEntry::Normal { offset, generation });
                }
                2 => {
                    let container = u32::try_from(f2).ok()?;
                    let index = u16::try_from(f3).ok()?;
                    xref.insert(id, XrefEntry::Compressed { container, index });
                }
                _ => {}
            }
        }
    }
    Some((xref, dict))
}

fn read_be(cursor: &mut Cursor<&Vec<u8>>, len: usize) -> Option<u64> {
    use std::io::Read;
    if len == 0 {
        return Some(0);
    }
    let mut buf = [0u8; 8];
    cursor.read_exact(&mut buf[..len]).ok()?;
    let mut v = 0u64;
    for &b in &buf[..len] {
        v = (v << 8) | u64::from(b);
    }
    Some(v)
}

// ---- Low-level PDF lexer/parser ----

const MAX_OBJ_DEPTH: usize = 100;

#[inline]
fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0C)
}

#[inline]
fn is_delim(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

#[inline]
fn is_regular(c: u8) -> bool {
    !is_ws(c) && !is_delim(c)
}

fn skip_space(mut input: &[u8]) -> &[u8] {
    loop {
        let ws = input.iter().take_while(|&&c| is_ws(c)).count();
        input = &input[ws..];
        if input.first() == Some(&b'%') {
            if let Some(pos) = input.iter().position(|&c| c == b'\n' || c == b'\r') {
                input = strip_eol(&input[pos..]).unwrap_or(&input[pos + 1..]);
                continue;
            }
            return &[];
        }
        return input;
    }
}

fn strip_eol(input: &[u8]) -> Option<&[u8]> {
    if input.starts_with(b"\r\n") {
        Some(&input[2..])
    } else if matches!(input.first(), Some(b'\n' | b'\r')) {
        Some(&input[1..])
    } else {
        None
    }
}

fn strip_opt_eol(input: &[u8]) -> &[u8] {
    strip_eol(input).unwrap_or(input)
}

fn strip_xref_eol(input: &[u8]) -> Option<&[u8]> {
    if let Some(after_sp) = input.strip_prefix(b" ") {
        strip_eol(after_sp)
    } else {
        strip_eol(input)
    }
}

fn match_stream_keyword(input: &[u8]) -> Option<&[u8]> {
    let rest = skip_space(input);
    let rest = rest.strip_prefix(b"stream")?;
    let blanks = rest
        .iter()
        .take_while(|&&c| c == b' ' || c == b'\t')
        .count();
    strip_eol(&rest[blanks..])
}

fn parse_u64(input: &[u8]) -> Option<(&[u8], u64)> {
    let len = input.iter().take_while(|&&c| c.is_ascii_digit()).count();
    if len == 0 {
        return None;
    }
    let val = input[..len].iter().try_fold(0u64, |acc, &d| {
        acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })?;
    Some((&input[len..], val))
}

fn parse_u32(input: &[u8]) -> Option<(&[u8], u32)> {
    let (rest, v) = parse_u64(input)?;
    Some((rest, u32::try_from(v).ok()?))
}

fn parse_u16(input: &[u8]) -> Option<(&[u8], u16)> {
    let (rest, v) = parse_u64(input)?;
    Some((rest, u16::try_from(v).ok()?))
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_name(input: &[u8]) -> Option<(&[u8], Cow<'_, [u8]>)> {
    let mut cur = input.strip_prefix(b"/")?;
    let first_run = cur
        .iter()
        .position(|&c| c == b'#' || !is_regular(c))
        .unwrap_or(cur.len());
    if cur.get(first_run) != Some(&b'#') {
        return Some((&cur[first_run..], Cow::Borrowed(&cur[..first_run])));
    }
    let mut out = Vec::with_capacity(first_run + 8);
    out.extend_from_slice(&cur[..first_run]);
    cur = &cur[first_run..];
    loop {
        if cur.first() == Some(&b'#') {
            if cur.len() >= 3
                && let (Some(h), Some(l)) = (hex_val(cur[1]), hex_val(cur[2]))
            {
                out.push((h << 4) | l);
                cur = &cur[3..];
                let run = cur
                    .iter()
                    .position(|&c| c == b'#' || !is_regular(c))
                    .unwrap_or(cur.len());
                out.extend_from_slice(&cur[..run]);
                cur = &cur[run..];
                continue;
            }
            return Some((cur, Cow::Owned(out)));
        }
        return Some((cur, Cow::Owned(out)));
    }
}

fn parse_literal_string(input: &[u8]) -> Option<(&[u8], Cow<'_, [u8]>)> {
    let mut cur = input.strip_prefix(b"(")?;
    let first_run = cur
        .iter()
        .position(|&c| matches!(c, b'(' | b')' | b'\\' | b'\r' | b'\n'))?;
    if cur[first_run] == b')' {
        return Some((&cur[first_run + 1..], Cow::Borrowed(&cur[..first_run])));
    }
    let mut out = Vec::with_capacity(first_run + 16);
    out.extend_from_slice(&cur[..first_run]);
    cur = &cur[first_run..];
    let mut depth = 0usize;
    while !cur.is_empty() {
        let b = cur[0];
        match b {
            b')' => {
                cur = &cur[1..];
                if depth == 0 {
                    return Some((cur, Cow::Owned(out)));
                }
                depth -= 1;
                out.push(b')');
            }
            b'(' => {
                depth += 1;
                if depth > 100 {
                    return None;
                }
                out.push(b'(');
                cur = &cur[1..];
            }
            b'\\' => {
                cur = &cur[1..];
                let &esc = cur.first()?;
                match esc {
                    b'0'..=b'7' => {
                        let len = cur
                            .iter()
                            .take(3)
                            .take_while(|&&c| (b'0'..=b'7').contains(&c))
                            .count();
                        let mut val = 0u16;
                        for &d in &cur[..len] {
                            val = val * 8 + u16::from(d - b'0');
                        }
                        out.push(val as u8);
                        cur = &cur[len..];
                    }
                    b'\r' | b'\n' => {
                        cur = strip_eol(cur)?;
                    }
                    b'n' => {
                        out.push(b'\n');
                        cur = &cur[1..];
                    }
                    b'r' => {
                        out.push(b'\r');
                        cur = &cur[1..];
                    }
                    b't' => {
                        out.push(b'\t');
                        cur = &cur[1..];
                    }
                    b'b' => {
                        out.push(b'\x08');
                        cur = &cur[1..];
                    }
                    b'f' => {
                        out.push(b'\x0C');
                        cur = &cur[1..];
                    }
                    other => {
                        out.push(other);
                        cur = &cur[1..];
                    }
                }
            }
            b'\r' | b'\n' => {
                out.push(b'\n');
                cur = strip_eol(cur)?;
            }
            _ => {
                let run = cur
                    .iter()
                    .position(|&c| matches!(c, b'(' | b')' | b'\\' | b'\r' | b'\n'))
                    .unwrap_or(cur.len());
                out.extend_from_slice(&cur[..run]);
                cur = &cur[run..];
            }
        }
    }
    None
}

fn parse_hex_string(input: &[u8]) -> Option<(&[u8], Cow<'_, [u8]>)> {
    let mut cur = input.strip_prefix(b"<")?;
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    loop {
        let ws = cur.iter().take_while(|&&c| is_ws(c)).count();
        cur = &cur[ws..];
        let &b = cur.first()?;
        if b == b'>' {
            if let Some(h) = high {
                out.push(h << 4);
            }
            return Some((&cur[1..], Cow::Owned(out)));
        }
        let v = hex_val(b)?;
        cur = &cur[1..];
        if let Some(h) = high.take() {
            out.push((h << 4) | v);
        } else {
            high = Some(v);
        }
    }
}

fn parse_number_or_ref(input: &[u8]) -> Option<(&[u8], LazyObj<'static>)> {
    // Try `N G R` first when starting with an unsigned digit.
    if input.first().is_some_and(u8::is_ascii_digit)
        && let Some((r1, num)) = parse_u32(input)
        && (!r1.is_empty() && (is_ws(r1[0]) || r1[0] == b'%'))
    {
        let r2 = skip_space(r1);
        if let Some((r3, gen_num)) = parse_u16(r2)
            && (!r3.is_empty() && (is_ws(r3[0]) || r3[0] == b'%'))
        {
            let r4 = skip_space(r3);
            if let Some(after_r) = r4.strip_prefix(b"R") {
                return Some((after_r, LazyObj::Reference((num, gen_num))));
            }
        }
    }
    // Parse signed real or integer matching lopdf.
    let (after_sign, neg) = match input.first() {
        Some(b'+') => (&input[1..], false),
        Some(b'-') => (&input[1..], true),
        _ => (input, false),
    };
    let int_digits = after_sign
        .iter()
        .take_while(|&&c| c.is_ascii_digit())
        .count();
    let after_int = &after_sign[int_digits..];
    if after_int.first() == Some(&b'.') {
        let frac_part = &after_int[1..];
        let frac_len = frac_part
            .iter()
            .take_while(|&&c| c == b'-' || c.is_ascii_digit())
            .count();
        if int_digits == 0 && frac_len == 0 {
            return None;
        }
        let total = (input.len() - after_sign.len()) + int_digits + 1 + frac_len;
        let raw = &input[..total];
        let val: f64 = if frac_part[..frac_len].contains(&b'-') {
            let mut clean = Vec::with_capacity(raw.len());
            if neg {
                clean.push(b'-');
            }
            for &b in &after_sign[..int_digits + 1 + frac_len] {
                if b != b'-' {
                    clean.push(b);
                }
            }
            std::str::from_utf8(&clean).ok()?.parse().ok()?
        } else {
            std::str::from_utf8(raw).ok()?.parse().ok()?
        };
        return Some((&input[total..], LazyObj::Real(val)));
    }
    if int_digits == 0 {
        return None;
    }
    let mag = after_sign[..int_digits].iter().try_fold(0u64, |acc, &d| {
        acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })?;
    let val = if neg {
        0i64.checked_sub_unsigned(mag)?
    } else {
        i64::try_from(mag).ok()?
    };
    Some((after_int, LazyObj::Integer(val)))
}

fn parse_array(input: &[u8], depth: usize) -> Option<(&[u8], Vec<LazyObj<'_>>)> {
    let mut cur = skip_space(input.strip_prefix(b"[")?);
    let mut items = Vec::new();
    while !cur.starts_with(b"]") {
        let (next, item) = parse_direct(cur, depth)?;
        items.push(item);
        cur = skip_space(next);
    }
    Some((&cur[1..], items))
}

fn parse_dict(input: &[u8], depth: usize) -> Option<(&[u8], LazyDict<'_>)> {
    if depth == 0 {
        return None;
    }
    let mut cur = skip_space(input.strip_prefix(b"<<")?);
    let mut entries = Vec::new();
    while !cur.starts_with(b">>") {
        let (after_key, key) = parse_name(cur)?;
        let after_key = skip_space(after_key);
        let (after_val, val) = parse_direct(after_key, depth - 1)?;
        entries.push((key, val));
        cur = skip_space(after_val);
    }
    Some((&cur[2..], entries))
}

fn parse_direct(input: &[u8], depth: usize) -> Option<(&[u8], LazyObj<'_>)> {
    if depth == 0 {
        return None;
    }
    let cur = skip_space(input);
    let (rest, obj) = match *cur.first()? {
        b'n' => (cur.strip_prefix(b"null")?, LazyObj::Null),
        b't' => (cur.strip_prefix(b"true")?, LazyObj::Boolean(true)),
        b'f' => (cur.strip_prefix(b"false")?, LazyObj::Boolean(false)),
        b'0'..=b'9' | b'+' | b'-' | b'.' => parse_number_or_ref(cur)?,
        b'/' => {
            let (r, n) = parse_name(cur)?;
            (r, LazyObj::Name(n))
        }
        b'(' => {
            let (r, s) = parse_literal_string(cur)?;
            (r, LazyObj::String(s))
        }
        b'<' if cur.get(1) == Some(&b'<') => {
            let (r, d) = parse_dict(cur, depth - 1)?;
            (r, LazyObj::Dictionary(d))
        }
        b'<' => {
            let (r, s) = parse_hex_string(cur)?;
            (r, LazyObj::String(s))
        }
        b'[' => {
            let (r, a) = parse_array(cur, depth - 1)?;
            (r, LazyObj::Array(a))
        }
        _ => return None,
    };
    Some((skip_space(rest), obj))
}
