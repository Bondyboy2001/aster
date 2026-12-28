//! Unlimited-OCR-2 (`baidu/Unlimited-OCR-2`) client-side support:
//! its single-page prompt, sampling/retry settings, and layout-block parser
//! that turns `<PAGE><BLOCK>...<FORK>` output into Aster grounding format
//! (ported from the former `cloud/unlimited_server.py`).

/// Baidu's single-page prompt: one `<PAGE>` marker and one `<image>` per page.
pub const PROMPT: &str = "<PAGE><image>Multi page parsing.";
pub const MODEL: &str = "baidu/Unlimited-OCR-2";
pub const MAX_TOKENS: u32 = 8192;
pub const RETRY_TEMPERATURE: f32 = 0.2;
pub const RETRY_TOP_P: f32 = 0.95;

const LEFT_OUT: &[&str] = &["page_number", "footer", "header"];
const PICTURES: &[&str] = &["seal", "img", "figure", "chart", "image", "picture"];
const NOISE_CONTENT: &[&str] = &["[figure]", "[non-text]", "[unreadable]", "[image]"];
const BASE_LABELS: &[&str] = &[
    "title",
    "equation",
    "table",
    "image_caption",
    "image_footnote",
    "page_footnote",
    "algorithm",
    "page_number",
    "footer",
    "header",
    "seal",
    "img",
    "figure",
    "chart",
    "image",
    "picture",
    "text",
    "ref_text",
    "aside_text",
];

fn grounding_label(base: &str) -> &'static str {
    match base {
        "title" => "title",
        "equation" => "formula",
        "table" => "table",
        "image_caption" => "caption",
        "image_footnote" | "page_footnote" => "footnote",
        "algorithm" => "code",
        _ => "text",
    }
}

fn is_known_bare_label(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    let base = lower
        .strip_prefix("cross_")
        .or_else(|| lower.strip_prefix("append_"))
        .unwrap_or(&lower);
    BASE_LABELS.contains(&base)
}

fn base_type(label: &str) -> &str {
    label
        .strip_prefix("append_")
        .or_else(|| label.strip_prefix("cross_"))
        .unwrap_or(label)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BBox([i32; 4]);

impl BBox {
    fn union(self, other: Self) -> Self {
        let ax1 = self.0[0].min(self.0[2]);
        let ay1 = self.0[1].min(self.0[3]);
        let ax2 = self.0[0].max(self.0[2]);
        let ay2 = self.0[1].max(self.0[3]);
        let bx1 = other.0[0].min(other.0[2]);
        let by1 = other.0[1].min(other.0[3]);
        let bx2 = other.0[0].max(other.0[2]);
        let by2 = other.0[1].max(other.0[3]);
        BBox([ax1.min(bx1), ay1.min(by1), ax2.max(bx2), ay2.max(by2)])
    }

    fn format(self) -> String {
        let [x1, y1, x2, y2] = self.0.map(|v| v.clamp(0, 1000));
        format!("{x1},{y1},{x2},{y2}")
    }
}

fn union_opt(a: Option<BBox>, b: Option<BBox>) -> Option<BBox> {
    match (a, b) {
        (None, b) => b,
        (a, None) => a,
        (Some(a), Some(b)) => Some(a.union(b)),
    }
}

#[derive(Debug, Clone)]
struct Block {
    label: String,
    bbox: Option<BBox>,
    level: Option<usize>,
    content: String,
    merge_prev: bool,
}

// ---- small ASCII/Unicode tag scanners ---------------------------------------

fn skip_ws(s: &str, mut pos: usize) -> usize {
    while let Some(ch) = s[pos..].chars().next() {
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn starts_ci(s: &str, pat: &str) -> bool {
    s.as_bytes()
        .get(..pat.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(pat.as_bytes()))
}

/// Match `<|...|>` or `<｜...｜>` (pipe or fullwidth pipe) with `[a-zA-Z_]+` inside.
fn match_pipe_token(s: &str, pos: usize) -> Option<usize> {
    let rest = s.get(pos..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let mut i = 1;
    let open = rest[i..].chars().next()?;
    if open != '|' && open != '｜' {
        return None;
    }
    i += open.len_utf8();
    if rest[i..].starts_with('/') {
        i += 1;
    }
    let word_start = i;
    while let Some(&b) = rest.as_bytes().get(i) {
        if b.is_ascii_alphabetic() || b == b'_' {
            i += 1;
        } else {
            break;
        }
    }
    if i == word_start {
        return None;
    }
    let close = rest[i..].chars().next()?;
    if close != '|' && close != '｜' {
        return None;
    }
    i += close.len_utf8();
    if rest.as_bytes().get(i) == Some(&b'>') {
        Some(pos + i + 1)
    } else {
        None
    }
}

/// Match `<[|｜]\s*det\s*[|｜]>` case-insensitively.
fn match_det_token(s: &str, pos: usize) -> Option<usize> {
    let rest = s.get(pos..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let mut i = 1;
    let open = rest[i..].chars().next()?;
    if open != '|' && open != '｜' {
        return None;
    }
    i += open.len_utf8();
    i = skip_ws(rest, i);
    if !starts_ci(&rest[i..], "det") {
        return None;
    }
    i += 3;
    i = skip_ws(rest, i);
    let close = rest[i..].chars().next()?;
    if close != '|' && close != '｜' {
        return None;
    }
    i += close.len_utf8();
    if rest.as_bytes().get(i) == Some(&b'>') {
        Some(pos + i + 1)
    } else {
        None
    }
}

/// Match `<\s*/?\s*TAG\s*>` case-insensitively.
fn match_simple_tag(s: &str, pos: usize, tag: &str) -> Option<usize> {
    let rest = s.get(pos..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let mut i = skip_ws(rest, 1);
    if rest.as_bytes().get(i) == Some(&b'/') {
        i = skip_ws(rest, i + 1);
    }
    if !starts_ci(&rest[i..], tag) {
        return None;
    }
    i += tag.len();
    i = skip_ws(rest, i);
    if rest.as_bytes().get(i) == Some(&b'>') {
        Some(pos + i + 1)
    } else {
        None
    }
}

/// Match `<\s*/?\s*PAGE\s*\d*\s*>` case-insensitively.
fn match_page_tag(s: &str, pos: usize) -> Option<usize> {
    let rest = s.get(pos..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let mut i = skip_ws(rest, 1);
    if rest.as_bytes().get(i) == Some(&b'/') {
        i = skip_ws(rest, i + 1);
    }
    if !starts_ci(&rest[i..], "page") {
        return None;
    }
    i += 4;
    i = skip_ws(rest, i);
    while rest.as_bytes().get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    i = skip_ws(rest, i);
    if rest.as_bytes().get(i) == Some(&b'>') {
        Some(pos + i + 1)
    } else {
        None
    }
}

/// Match `<\s*/?\s*LEVEL\s*(\d*)\s*[>}]?` case-insensitively.
/// Note: closing `>`/`}` is optional, matching Python's `[>}]?`.
fn match_level_tag(s: &str, pos: usize) -> Option<(usize, Option<usize>)> {
    let rest = s.get(pos..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let mut i = skip_ws(rest, 1);
    if rest.as_bytes().get(i) == Some(&b'/') {
        i = skip_ws(rest, i + 1);
    }
    if !starts_ci(&rest[i..], "level") {
        return None;
    }
    i += 5;
    i = skip_ws(rest, i);
    let dig_start = i;
    while rest.as_bytes().get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    let level = if i > dig_start {
        rest[dig_start..i].parse::<usize>().ok()
    } else {
        None
    };
    i = skip_ws(rest, i);
    if matches!(rest.as_bytes().get(i), Some(b'>' | b'}')) {
        i += 1;
    }
    Some((pos + i, level))
}

fn parse_signed_int(s: &str, pos: usize) -> Option<(usize, i32)> {
    let rest = s.get(pos..)?;
    let mut i = 0;
    if rest.starts_with('-') {
        i += 1;
    }
    let dig_start = i;
    while rest.as_bytes().get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i == dig_start {
        return None;
    }
    let val = rest[..i].parse::<i32>().ok()?;
    Some((pos + i, val))
}

fn skip_box_sep(s: &str, mut pos: usize) -> Option<usize> {
    pos = skip_ws(s, pos);
    let ch = s[pos..].chars().next()?;
    if ch != ',' && ch != '，' {
        return None;
    }
    Some(skip_ws(s, pos + ch.len_utf8()))
}

/// Match `\[\s*(-?\d+)\s*[,，]\s*(-?\d+)\s*[,，]\s*(-?\d+)\s*[,，]\s*(-?\d+)(?:\s*[,，]\s*-?\d+)*\s*\]`.
fn match_box(s: &str, pos: usize) -> Option<(usize, BBox)> {
    if s.as_bytes().get(pos) != Some(&b'[') {
        return None;
    }
    let mut i = skip_ws(s, pos + 1);
    let mut coords = [0i32; 4];
    for (idx, slot) in coords.iter_mut().enumerate() {
        if idx > 0 {
            i = skip_box_sep(s, i)?;
        }
        let (next, val) = parse_signed_int(s, i)?;
        *slot = val;
        i = next;
    }
    // Optional trailing coordinates.
    loop {
        let saved = i;
        if let Some(after_sep) = skip_box_sep(s, i)
            && let Some((after_num, _)) = parse_signed_int(s, after_sep)
        {
            i = after_num;
            continue;
        }
        i = saved;
        break;
    }
    i = skip_ws(s, i);
    if s.as_bytes().get(i) == Some(&b']') {
        Some((i + 1, BBox(coords)))
    } else {
        None
    }
}

/// Match a bare box `\[\s*-?\d+(?:\s*[,，]\s*-?\d+){3,}[^\]]*\]`.
fn match_bare_box(s: &str, pos: usize) -> Option<usize> {
    if s.as_bytes().get(pos) != Some(&b'[') {
        return None;
    }
    let mut i = skip_ws(s, pos + 1);
    let (next, _) = parse_signed_int(s, i)?;
    i = next;
    for _ in 0..3 {
        i = skip_box_sep(s, i)?;
        let (next, _) = parse_signed_int(s, i)?;
        i = next;
    }
    let rel_end = s[i..].find(']')?;
    Some(i + rel_end + 1)
}

fn ends_ci_at(s: &str, pos: usize, tag: &str) -> bool {
    pos >= tag.len() && s.as_bytes()[pos - tag.len()..pos].eq_ignore_ascii_case(tag.as_bytes())
}

/// Insert `<BLOCK>` before bare `<label>[<LEVELn>][box]` headers and strip
/// stray `\n<FORK>` right before `<BLOCK>`.
fn fix_bare_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    let mut pos = 0;

    while pos <= input.len() {
        let boundary = pos == 0
            || input.as_bytes()[pos - 1] == b'\n'
            || ends_ci_at(input, pos, "<FORK>")
            || ends_ci_at(input, pos, "<PAGE>");

        if boundary {
            let after_det = match_det_token(input, pos).unwrap_or(pos);
            let rest = &input[after_det..];
            if let Some(first) = rest.as_bytes().first()
                && (first.is_ascii_alphabetic() || *first == b'_')
            {
                let mut i = 1;
                while rest
                    .as_bytes()
                    .get(i)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    i += 1;
                }
                let label = &rest[..i];
                if is_known_bare_label(label) {
                    let mut scan = skip_ws(input, after_det + i);
                    if let Some((after_lvl, _)) = match_level_tag(input, scan) {
                        scan = skip_ws(input, after_lvl);
                    }
                    if let Some(end) = match_bare_box(input, scan) {
                        out.push_str(&input[last..pos]);
                        out.push_str("<BLOCK>");
                        out.push_str(&input[after_det..end]);
                        last = end;
                        pos = end;
                        continue;
                    }
                }
            }
        }

        if pos == input.len() {
            break;
        }
        pos += input[pos..].chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&input[last..]);

    // Remove `\s*<FORK>\s*` right after `\n` when followed by `<BLOCK>`.
    strip_fork_before_block(&out)
}

fn strip_fork_before_block(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let after_ws = skip_ws(s, i + 1);
            if let Some(after_fork) = match_simple_tag(s, after_ws, "fork") {
                let before_block = skip_ws(s, after_fork);
                if starts_ci(&s[before_block..], "<BLOCK>") {
                    out.push_str(&s[last..=i]);
                    last = before_block;
                    i = before_block;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn split_pages(s: &str) -> Vec<&str> {
    let mut segs = Vec::new();
    let mut last = 0;
    let mut i = 0;
    while i < s.len() {
        if s.as_bytes()[i] == b'<'
            && let Some(end) = match_page_tag(s, i)
        {
            segs.push(&s[last..i]);
            last = end;
            i = end;
            continue;
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    segs.push(&s[last..]);
    if segs.first().is_some_and(|first| first.trim().is_empty()) {
        segs.remove(0);
    }
    segs
}

fn strip_merge_tags(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    let mut found = false;
    let mut last = 0;
    let mut i = 0;
    while i < s.len() {
        if s.as_bytes()[i] == b'<'
            && let Some(end) = match_simple_tag(s, i, "merge")
        {
            found = true;
            out.push_str(&s[last..i]);
            last = end;
            i = end;
            continue;
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&s[last..]);
    (out, found)
}

struct BlockHeaderMatch {
    start: usize,
    end: usize,
    label: String,
    level: Option<usize>,
    bbox: Option<BBox>,
}

fn match_block_header(s: &str, pos: usize) -> Option<BlockHeaderMatch> {
    let after_open = match_simple_tag(s, pos, "block")?;
    let label_start = skip_ws(s, after_open);
    let mut label_end = label_start;
    while s
        .as_bytes()
        .get(label_end)
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        label_end += 1;
    }
    if label_end == label_start {
        return None;
    }
    let label = s[label_start..label_end].to_ascii_lowercase();
    let mut cursor = label_end;
    let mut level = None;
    let mut bbox = None;

    let ws1 = skip_ws(s, cursor);
    if let Some((after_lvl, lvl)) = match_level_tag(s, ws1) {
        level = lvl;
        cursor = after_lvl;
        let ws2 = skip_ws(s, cursor);
        if let Some((after_box, b)) = match_box(s, ws2) {
            bbox = Some(b);
            cursor = after_box;
        }
    } else if let Some((after_box, b)) = match_box(s, ws1) {
        bbox = Some(b);
        cursor = after_box;
        let ws2 = skip_ws(s, cursor);
        if let Some((after_lvl, lvl)) = match_level_tag(s, ws2) {
            level = lvl;
            cursor = after_lvl;
        }
    }

    let ws_fork = skip_ws(s, cursor);
    if let Some(after_fork) = match_simple_tag(s, ws_fork, "fork") {
        cursor = after_fork;
    }

    Some(BlockHeaderMatch {
        start: pos,
        end: cursor,
        label,
        level,
        bbox,
    })
}

fn parse_blocks(raw: &str) -> Vec<Block> {
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix("```markdown") {
        text = rest.trim();
    }
    if let Some(rest) = text.strip_suffix("```") {
        text = rest.trim();
    }
    let fixed = fix_bare_blocks(text);
    let mut blocks = Vec::new();

    for seg in split_pages(&fixed) {
        if seg.trim().is_empty() {
            continue;
        }
        let mut matches = Vec::new();
        let mut i = 0;
        while i < seg.len() {
            if seg.as_bytes()[i] == b'<'
                && let Some(m) = match_block_header(seg, i)
            {
                i = m.end;
                matches.push(m);
                continue;
            }
            i += seg[i..].chars().next().map_or(1, char::len_utf8);
        }

        if matches.is_empty() {
            let (cleaned, _) = strip_merge_tags(seg);
            let content = cleaned.trim().to_string();
            if !content.is_empty() {
                blocks.push(Block {
                    label: "__raw__".into(),
                    bbox: None,
                    level: None,
                    content,
                    merge_prev: false,
                });
            }
            continue;
        }

        for j in 0..matches.len() {
            let m = &matches[j];
            let gap = if j == 0 {
                &seg[..m.start]
            } else {
                &seg[matches[j - 1].end..m.start]
            };
            let (gap_cleaned, merge_prev) = strip_merge_tags(gap);
            if j == 0 {
                let raw_content = gap_cleaned.trim().to_string();
                if !raw_content.is_empty() {
                    blocks.push(Block {
                        label: "__raw__".into(),
                        bbox: None,
                        level: None,
                        content: raw_content,
                        merge_prev: false,
                    });
                }
            }
            let end = matches.get(j + 1).map_or(seg.len(), |next| next.start);
            let (body_cleaned, _) = strip_merge_tags(&seg[m.end..end]);
            blocks.push(Block {
                label: m.label.clone(),
                bbox: m.bbox,
                level: m.level,
                content: body_cleaned.trim().to_string(),
                merge_prev,
            });
        }
    }
    blocks
}

fn merge_adjacent_titles(blocks: Vec<Block>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    for blk in blocks {
        if let Some(prev) = out.last_mut()
            && blk.label == "title"
            && prev.label == "title"
            && blk.level.is_some()
            && blk.level == prev.level
        {
            if !blk.content.is_empty() {
                if !prev.content.is_empty() {
                    prev.content.push(' ');
                }
                prev.content.push_str(&blk.content);
            }
            prev.bbox = union_opt(prev.bbox, blk.bbox);
        } else {
            out.push(blk);
        }
    }
    out
}

/// Tighten `$ x $` with spaces/tabs inside single dollars into `$x$`.
fn tight_inline_math(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'$' {
            let prev = i.checked_sub(1).map(|p| bytes[p]);
            let next = bytes.get(i + 1).copied();
            let valid_open = !matches!(prev, Some(b'$' | b'\\')) && next != Some(b'$');
            if valid_open {
                let mut open_ws = i + 1;
                while matches!(bytes.get(open_ws), Some(b' ' | b'\t')) {
                    open_ws += 1;
                }
                if open_ws > i + 1 {
                    // Find closing `$` on the same line without crossing `$` or `\n`.
                    let mut j = open_ws;
                    let mut found_close = None;
                    while j < bytes.len() {
                        match bytes[j] {
                            b'\n' => break,
                            b'$' => {
                                let cprev = bytes[j - 1];
                                let cnext = bytes.get(j + 1).copied();
                                if cprev != b'\\' && cnext != Some(b'$') {
                                    // Must have at least one space/tab right before `$` and non-empty core.
                                    let mut close_ws = j;
                                    while close_ws > open_ws
                                        && matches!(bytes[close_ws - 1], b' ' | b'\t')
                                    {
                                        close_ws -= 1;
                                    }
                                    if close_ws < j && close_ws > open_ws {
                                        found_close = Some((j, close_ws));
                                    }
                                    break;
                                }
                                break;
                            }
                            _ => j += 1,
                        }
                    }
                    if let Some((close_dollar, close_ws)) = found_close {
                        out.push_str(&s[last..i]);
                        out.push('$');
                        out.push_str(&s[open_ws..close_ws]);
                        out.push('$');
                        last = close_dollar + 1;
                        i = last;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn strip_stray_tokens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    while i < s.len() {
        if s.as_bytes()[i] == b'<' {
            let end = match_pipe_token(s, i)
                .or_else(|| starts_ci(&s[i..], "<image>").then_some(i + "<image>".len()))
                .or_else(|| match_page_tag(s, i))
                .or_else(|| match_simple_tag(s, i, "block"))
                .or_else(|| match_simple_tag(s, i, "fork"))
                .or_else(|| match_level_tag(s, i).map(|(e, _)| e))
                .or_else(|| match_simple_tag(s, i, "merge"));
            if let Some(end) = end {
                out.push_str(&s[last..i]);
                last = end;
                i = end;
                continue;
            }
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&s[last..]);
    out
}

fn fix_span_attrs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let word_boundary = s.is_char_boundary(i)
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'));
        if word_boundary {
            let attr_len =
                (starts_ci(&s[i..], "colspan") || starts_ci(&s[i..], "rowspan")).then_some(7);
            if let Some(alen) = attr_len {
                let name = &s[i..i + alen];
                let mut cur = skip_ws(s, i + alen);
                if bytes.get(cur) == Some(&b'=') {
                    cur = skip_ws(s, cur + 1);
                    if bytes.get(cur) == Some(&b'"') {
                        let val_start = cur + 1;
                        if let Some(rel_end) = s[val_start..].find('"') {
                            let val_end = val_start + rel_end;
                            let val = &s[val_start..val_end];
                            if val.trim().parse::<i64>().is_err() {
                                let digits = first_digits(val).unwrap_or("1");
                                out.push_str(&s[last..i]);
                                out.push_str(name);
                                out.push_str("=\"");
                                out.push_str(digits);
                                out.push('"');
                                last = val_end + 1;
                                i = last;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn first_digits(s: &str) -> Option<&str> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let end = start
        + s[start..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(s.len() - start);
    Some(&s[start..end])
}

fn is_bare_coords_line(line: &str) -> bool {
    let t = line.trim();
    let Some(inner) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return false;
    };
    let mut parts = inner.split(',');
    let mut count = 0;
    for part in &mut parts {
        if part.trim().parse::<i64>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn clean_content(raw: &str) -> String {
    let s = tight_inline_math(raw)
        .replace("\\coloneqq", ":=")
        .replace("\\eqqcolon", "=:");
    let s = strip_stray_tokens(&s);
    let s = fix_span_attrs(&s);

    // Drop bare `[x1, y1, x2, y2]` lines and strip trailing horizontal space before `\n`.
    let lines: Vec<&str> = s
        .split('\n')
        .map(|line| {
            if is_bare_coords_line(line) {
                ""
            } else {
                line.trim_end_matches([' ', '\t'])
            }
        })
        .collect();
    let joined = lines.join("\n");

    // Collapse runs of 3+ newlines to `\n\n`, then trim.
    let mut collapsed = String::with_capacity(joined.len());
    let mut nl_run = 0usize;
    for ch in joined.chars() {
        if ch == '\n' {
            nl_run += 1;
            if nl_run <= 2 {
                collapsed.push('\n');
            }
        } else {
            nl_run = 0;
            collapsed.push(ch);
        }
    }
    collapsed.trim().to_string()
}

fn tag(label: &str, box_str: Option<&str>, text: &str) -> String {
    match box_str {
        None => text.to_string(),
        Some(b) if text.is_empty() => format!("![{label}]({b})"),
        Some(b) => format!("![{label}]({b}) {text}"),
    }
}

/// Convert Unlimited-OCR-2's raw `<PAGE><BLOCK>...` output into Aster's
/// grounding markdown format (`![label](x1,y1,x2,y2) content`), joined by
/// `\n\n`.
pub fn grounded(raw: &str) -> String {
    let blocks = merge_adjacent_titles(parse_blocks(raw));
    let mut out = Vec::new();
    let mut prev_was_text = false;

    for blk in blocks {
        if blk.label == "__raw__" {
            let content = clean_content(&blk.content);
            if !content.is_empty() {
                out.push(content);
                prev_was_text = true;
            }
            continue;
        }
        let base = base_type(&blk.label);
        if LEFT_OUT.contains(&base) {
            continue;
        }
        let box_str = blk.bbox.map(BBox::format);
        let mut content = clean_content(&blk.content);
        if NOISE_CONTENT.contains(&content.to_ascii_lowercase().as_str()) {
            content.clear();
        }
        if PICTURES.contains(&base) {
            if let Some(b) = box_str.as_deref() {
                out.push(tag("image", Some(b), ""));
            }
            if !content.is_empty() {
                out.push(tag("text", box_str.as_deref(), &content));
            }
            prev_was_text = false;
            continue;
        }
        if content.is_empty() {
            continue;
        }
        if base == "title" {
            let lv = blk.level.unwrap_or(1).clamp(1, 6);
            let collapsed: String = content.split_whitespace().collect::<Vec<_>>().join(" ");
            let heading = if collapsed.starts_with('#') {
                collapsed
            } else {
                format!("{} {collapsed}", "#".repeat(lv))
            };
            out.push(tag("title", box_str.as_deref(), &heading));
            prev_was_text = false;
            continue;
        }
        let label = grounding_label(base);
        let merged = label == "text" && blk.merge_prev && prev_was_text && box_str.is_some();
        let emit_label = if merged { "text+" } else { label };
        out.push(tag(emit_label, box_str.as_deref(), &content));
        prev_was_text = label == "text";
    }

    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks_levels_boxes_and_drops_furniture() {
        let raw = "\
<PAGE>\
<BLOCK>header[0,0,1000,40]<FORK>Chapter 1\
<BLOCK>title<LEVEL2>[100,100,900,150]<FORK>Introduction\nNext line\
<BLOCK>text[100,160,900,300]<FORK>Let $ x $ and $ a \\coloneqq b $ be $y$.\
<BLOCK>equation[150,310,850,370]<FORK>$$x^2 + y^2 = z^2$$\
<BLOCK>table[100，380，900，500，10]<FORK><table><tr><td colspan=\"two\">A</td><td rowspan=\"bad\">B</td></tr></table>\
<BLOCK>footer[0,960,1000,1000]<FORK>Page 1\
<BLOCK>page_number[490,970,510,990]<FORK>1";

        assert_eq!(
            grounded(raw),
            "\
![title](100,100,900,150) ## Introduction Next line\n\n\
![text](100,160,900,300) Let $x$ and $a := b$ be $y$.\n\n\
![formula](150,310,850,370) $$x^2 + y^2 = z^2$$\n\n\
![table](100,380,900,500) <table><tr><td colspan=\"1\">A</td><td rowspan=\"1\">B</td></tr></table>"
        );
    }

    #[test]
    fn merges_adjacent_same_level_titles_and_handles_merge_continuations() {
        let raw = "\
```markdown\n\
<PAGE>\
<BLOCK>title<LEVEL1>[100,50,400,90]<FORK>First\
<BLOCK>title[410,50,800,90]<LEVEL1><FORK>Second\
<BLOCK>text[100,100,900,200]<FORK>Paragraph starts\
<MERGE><BLOCK>text[100,205,900,260]<FORK>and continues.\n\
```";
        assert_eq!(
            grounded(raw),
            "\
![title](100,50,800,90) # First Second\n\n\
![text](100,100,900,200) Paragraph starts\n\n\
![text+](100,205,900,260) and continues."
        );
    }

    #[test]
    fn repairs_bare_blocks_and_handles_pictures_and_noise() {
        let raw = "\
<|det|>title[50,40,500,80]<FORK>Bare Heading\n\
<FORK>\n\
<BLOCK>figure[100,100,900,400]<FORK>[figure]\
<BLOCK>image[100,420,900,600]<FORK>Diagram caption inside\
<BLOCK>image_caption[100,610,900,640]<FORK>Figure 1\
<BLOCK>algorithm[100,650,900,800]<FORK>x := 1\n[100,650,900,800]\nend";
        assert_eq!(
            grounded(raw),
            "\
![title](50,40,500,80) # Bare Heading\n\n\
![image](100,100,900,400)\n\n\
![image](100,420,900,600)\n\n\
![text](100,420,900,600) Diagram caption inside\n\n\
![caption](100,610,900,640) Figure 1\n\n\
![code](100,650,900,800) x := 1\n\nend"
        );
    }

    #[test]
    fn handles_cross_and_append_prefixes_and_clamps_boxes() {
        let raw = "<BLOCK>cross_text[-10,20,1200,500]<FORK>Continued<BLOCK>append_page_footnote[10,900,500,950]<FORK>Footnote";
        assert_eq!(
            grounded(raw),
            "![text](0,20,1000,500) Continued\n\n![footnote](10,900,500,950) Footnote"
        );
    }

    #[test]
    fn handles_multibyte_utf8_in_text_and_tables() {
        let raw = "<BLOCK>text[10,10,900,100]<FORK>中文 — café colspan=\"2\" <BLOCK>table[10,110,900,300]<FORK><table><tr><td colspan=\"three\">α</td></tr></table>";
        assert_eq!(
            grounded(raw),
            "![text](10,10,900,100) 中文 — café colspan=\"2\"\n\n![table](10,110,900,300) <table><tr><td colspan=\"1\">α</td></tr></table>"
        );
    }
}
