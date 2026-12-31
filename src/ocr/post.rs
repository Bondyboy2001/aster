//! Turning the model's raw page text into Orchid markdown.
//!
//! Every engine answers in grounding blocks of the form
//! `![label](x1,y1,x2,y2) content`, the box being on a 0 to 1000 scale of the
//! page image (text before any block is a block without a box). Figures are
//! cropped out of the page image into PNGs named `fig<N>.png`, page numbers
//! are dropped, the rest keeps its text, and the lines each block became are
//! kept with its box (so the UI can show where a line came from). The text
//! is then tidied: LaTeX `\( \)` and `\[ \]` become `$ $` and `$$ $$`, simple
//! HTML tables become GFM tables, and a page where the model got stuck
//! repeating itself is cut short and flagged.

use image::RgbImage;

use super::BlockBox;
use super::pdf::png;

/// A line may repeat this many times in a row; one more and the page is cut off.
const MAX_REPEATS: usize = 8;

/// Most figures kept from one page; a model stuck in a loop can emit many.
const MAX_FIGURES: usize = 20;

/// The label the models give figures (each adapter in `models/` and
/// the local servers write it).
const FIGURE_LABEL: &str = "image";

/// The label of a code listing, whose text is raw unless it is fenced already.
const CODE_LABEL: &str = "code";

/// The file name of a page's figure `k` (from 1).
pub fn figure_name(k: usize) -> String {
    format!("fig{k}.png")
}

/// The `k` a `figure_name` was made from (up to four digits).
pub fn figure_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("fig")?.strip_suffix(".png")?;
    let ok = (1..=4).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| digits.parse().ok()).flatten()
}

/// Each `](figK.png)` link in `md`: where it starts (at the `]`), where it
/// ends, and `K`.
pub fn figure_links(md: &str) -> impl Iterator<Item = (usize, usize, u32)> + '_ {
    md.match_indices("](fig").filter_map(move |(at, _)| {
        let rest = &md[at + 2..];
        let end = rest.find(')')?;
        let k = figure_number(&rest[..end])?;
        Some((at, at + 2 + end + 1, k))
    })
}

/// One page after post-processing.
pub struct Processed {
    pub md: String,
    /// The cropped figures: a file name (`fig1.png`) and its PNG bytes.
    pub figures: Vec<(String, Vec<u8>)>,
    /// Where each block's lines of `md` came from on the page.
    pub boxes: Vec<BlockBox>,
    /// The model ran away (repeated itself) or ran out of tokens, so the page is
    /// probably incomplete.
    pub truncated: bool,
}

/// Figures are cropped out of `page_image`, which may be None when
/// `needs_image` says it isn't needed. `hit_max_tokens` says the model was
/// stopped for length.
pub fn process(raw: &str, page_image: Option<&RgbImage>, hit_max_tokens: bool) -> Processed {
    let mut figures = Vec::new();
    let (pieces, runaway_figures) = assemble(raw, page_image, &mut figures);
    let (text, mut boxes) = join(&pieces);
    let (md, repeated) = cut_repeats(text);
    if repeated {
        // A figure whose embed was cut off with the rest of the text isn't
        // wanted, nor a box whose lines went with it.
        figures.retain(|(name, _)| md.contains(&format!("]({name})")));
        keep_within(&mut boxes, line_count(&md));
    }
    Processed {
        md,
        figures,
        boxes,
        truncated: repeated || runaway_figures || hit_max_tokens,
    }
}

/// Whether `process` will need the page image at all: only a reply with a
/// figure block crops figures out of it. Decoding the page PNG back from
/// memory is one of the more expensive parts of a page and most pages are
/// pure text, so the runner loads the image only when this is true.
pub fn needs_image(raw: &str) -> bool {
    raw.lines()
        .any(|line| parse_header(line).is_some_and(|h| h.label == FIGURE_LABEL))
}

// ---- grounding blocks ----

struct Header<'a> {
    label: &'a str,
    bbox: [u32; 4],
    rest: &'a str,
}

/// `![label](x1,y1,x2,y2) rest` if `line` starts like that. The label must be
/// lowercase letters and underscores (and `+`, which the model puts on a text
/// block that carries on from the one before, as `text+`) and the box four whole
/// numbers, so that an ordinary markdown image inside a block's text isn't taken
/// for a new block.
fn parse_header(line: &str) -> Option<Header<'_>> {
    let after = line.strip_prefix("![")?;
    let (label, after) = after.split_once("](")?;
    if label.is_empty()
        || !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'+')
    {
        return None;
    }
    let (coords, rest) = after.split_once(')')?;
    let mut bbox = [0u32; 4];
    let mut parts = coords.split(',');
    for slot in &mut bbox {
        let part = parts.next()?.trim();
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Header { label, bbox, rest })
}

/// A block's label, box (none for text before the first header) and text.
struct Block<'a> {
    label: &'a str,
    bbox: Option<[u32; 4]>,
    text: String,
}

/// Cut `raw` into blocks. A block runs until the next header line or the end.
/// Text before the first header (a model that forgot one) becomes a text block.
fn parse_blocks(raw: &str) -> Vec<Block<'_>> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in raw.lines() {
        if let Some(h) = parse_header(line) {
            blocks.push(Block {
                label: h.label,
                bbox: Some(h.bbox),
                text: h.rest.to_string(),
            });
        } else if let Some(last) = blocks.last_mut() {
            last.text.push('\n');
            last.text.push_str(line);
        } else {
            blocks.push(Block {
                label: "text",
                bbox: None,
                text: line.to_string(),
            });
        }
    }
    blocks
}

/// A code listing in a fence, which keeps its lines and shows its symbols as
/// they are. An algorithm set with maths keeps its lines with hard breaks and
/// no-break spaces instead, since maths doesn't render in a fence.
fn listing(text: &str) -> String {
    let text = text.trim_end().trim_start_matches(['\r', '\n']);
    let text = text.strip_prefix(' ').unwrap_or(text);
    if text.contains("```") {
        return text.trim().to_string();
    }
    if !has_maths(text) {
        return format!("```\n{text}\n```");
    }
    let lines: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let code = line.trim_start();
            // Twice: a space is narrow in a text font.
            "\u{a0}".repeat((line.len() - code.len()) * 2) + code.trim_end()
        })
        .collect();
    lines.join("  \n")
}

/// Whether `text` has inline maths with a command, script or relation in it
/// (`$x_1$`, `\(a \le b\)`), unlike a shell's `$HOME:$PATH`.
fn has_maths(text: &str) -> bool {
    text.contains("\\(")
        || text.match_indices('$').any(|(i, _)| {
            inline_dollar_len(&text[i..]).is_some_and(|n| {
                let maths = &text[i + 1..i + n - 1];
                !maths.contains('\n') && maths.contains(['\\', '^', '_', '=', '<', '>'])
            })
        })
}

/// Each equation number that is a block of its own, beside a display equation
/// without one, moved into it as its `\tag`.
fn number_equations(blocks: Vec<Block<'_>>) -> Vec<Block<'_>> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    let mut blocks = blocks.into_iter().peekable();
    while let Some(block) = blocks.next() {
        let Some(number) = equation_number(&block) else {
            out.push(block);
            continue;
        };
        if out.last_mut().is_some_and(|b| tag(b, number, block.bbox))
            || blocks
                .peek_mut()
                .is_some_and(|b| tag(b, number, block.bbox))
        {
            continue;
        }
        out.push(block);
    }
    out
}

/// `3.2a` when the block is just the equation number `(3.2a)`.
fn equation_number<'b>(block: &'b Block) -> Option<&'b str> {
    if block.label != "text" {
        return None;
    }
    let number = block.text.trim().strip_prefix('(')?.strip_suffix(')')?;
    (number.len() <= 10
        && number.starts_with(|c: char| c.is_ascii_alphanumeric())
        && number.contains(|c: char| c.is_ascii_digit())
        && number
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
    .then_some(number)
}

/// Give the display equation `block` the `number` whose box is `at`, if they
/// are on the same line and it can take one.
fn tag(block: &mut Block, number: &str, at: Option<[u32; 4]>) -> bool {
    // Environments that number their own lines take no tag after them.
    const NUMBERED: [&str; 5] = [
        "\\tag",
        "\\begin{align}",
        "\\begin{align*}",
        "\\begin{equation",
        "\\begin{gather",
    ];
    let (Some(formula), Some(at)) = (block.bbox, at) else {
        return false;
    };
    let middle = u32::midpoint(at[1], at[3]);
    let beside =
        (formula[1]..=formula[3]).contains(&middle) && (at[0] >= formula[2] || at[2] <= formula[0]);
    let text = block.text.trim();
    let Some(body) = text.strip_prefix("$$").and_then(|t| t.strip_suffix("$$")) else {
        return false;
    };
    if block.label != "formula"
        || !beside
        || body.contains("$$")
        || NUMBERED.iter().any(|n| body.contains(n))
    {
        return false;
    }
    let end = if body.ends_with('\n') { "\n" } else { "" };
    block.text = format!("$${} \\tag{{{number}}}{end}$$", body.trim_end());
    block.bbox = Some(union(formula, at));
    true
}

/// One piece of the page's text (a block, or blocks run together) and the box
/// it came from, if the model gave one.
struct Piece {
    text: String,
    bbox: Option<[u32; 4]>,
}

/// The page's pieces in order: figures cropped and replaced by an embed, page
/// numbers and empty blocks dropped. The flag says the figures ran away: one
/// repeated more than `MAX_REPEATS` times in a row, or more than `MAX_FIGURES`.
///
/// Figure blocks that repeat the one before (same description, or same box if
/// it has none) are cropped once: the repetition guard can't see a figure loop,
/// as each copy would otherwise be a different file.
fn assemble(
    raw: &str,
    page: Option<&RgbImage>,
    figures: &mut Vec<(String, Vec<u8>)>,
) -> (Vec<Piece>, bool) {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut runaway = false;
    // The previous block if it was a figure, and how many times in a row it came.
    let mut prev_figure: Option<(String, [u32; 4])> = None;
    let mut run = 0;
    // Whether the last piece is running text that a `text+` block can carry on.
    let mut last_is_text = false;
    for block in number_equations(parse_blocks(raw)) {
        let text = block.text.trim();
        if block.label == "page_number" {
            continue;
        }
        if block.label == FIGURE_LABEL {
            let bbox = block.bbox.unwrap_or_default();
            let key = (
                text.to_string(),
                if text.is_empty() { bbox } else { [0; 4] },
            );
            if prev_figure.as_ref() == Some(&key) {
                run += 1;
                runaway |= run > MAX_REPEATS;
                continue;
            }
            let Some(page) = page else {
                continue;
            };
            let Some(crop) = crop(page, bbox) else {
                continue;
            };
            if figures.len() >= MAX_FIGURES {
                runaway = true;
                continue;
            }
            prev_figure = Some(key);
            run = 1;
            let name = figure_name(figures.len() + 1);
            // The model's description of the figure is its alt text.
            let alt = text.split_whitespace().collect::<Vec<_>>().join(" ");
            // Backslashes first, so a `\` before a `]` (or at the end) can't
            // undo the `]`'s escape.
            let alt = alt.replace('\\', "\\\\").replace(']', "\\]");
            pieces.push(Piece {
                text: format!("![{alt}]({name})"),
                bbox: block.bbox,
            });
            figures.push((name, png(&crop)));
            last_is_text = false;
        } else if text.is_empty() {
            continue;
        } else if block.label == "text+" && last_is_text {
            prev_figure = None;
            // A sentence that runs on into the next column: no paragraph break.
            if let Some(last) = pieces.last_mut() {
                last.text.push(' ');
                last.text.push_str(text);
                last.bbox = last.bbox.zip(block.bbox).map(|(a, b)| union(a, b));
            }
        } else {
            prev_figure = None;
            let text = if block.label == CODE_LABEL {
                listing(&block.text)
            } else {
                text.to_string()
            };
            pieces.push(Piece {
                text,
                bbox: block.bbox,
            });
            last_is_text = block.label.starts_with("text");
        }
    }
    (pieces, runaway)
}

/// The smallest box holding both `a` and `b`.
fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let ordered = |[x1, y1, x2, y2]: [u32; 4]| [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)];
    let (a, b) = (ordered(a), ordered(b));
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// The pieces, each tidied on its own, a blank line apart, and the lines each
/// one with a box became. Tidying a piece alone keeps its lines its own, so the
/// ranges are exact.
fn join(pieces: &[Piece]) -> (String, Vec<BlockBox>) {
    let mut md = String::new();
    let mut boxes = Vec::new();
    let mut next = 0;
    for piece in pieces {
        let text = tidy(&piece.text);
        if text.is_empty() {
            continue;
        }
        if !md.is_empty() {
            md.push_str("\n\n");
        }
        md.push_str(&text);
        let line = next;
        let end = line + line_count(&text);
        if let Some(bbox) = piece.bbox {
            boxes.push(BlockBox {
                line,
                end,
                r#box: bbox,
            });
        }
        // The blank line between pieces.
        next = end + 1;
    }
    (md, boxes)
}

/// The number of lines in `text`, split on `\n` (none if it is empty).
fn line_count(text: &str) -> u32 {
    if text.is_empty() {
        0
    } else {
        u32::try_from(text.split('\n').count()).unwrap_or(u32::MAX)
    }
}

fn keep_within(boxes: &mut Vec<BlockBox>, lines: u32) {
    boxes.retain(|b| b.line < lines);
    for b in boxes {
        b.end = b.end.min(lines);
    }
}

/// The part of `page` inside `bbox` (x1, y1, x2, y2 on a 0 to 1000 scale), kept
/// within the image. `None` if nothing is left.
fn crop(page: &RgbImage, bbox: [u32; 4]) -> Option<RgbImage> {
    let (w, h) = page.dimensions();
    let scale = |v: u32, size: u32| {
        let px = (u64::from(v.min(1000)) * u64::from(size) + 500) / 1000;
        u32::try_from(px).unwrap_or(size)
    };
    let [a, b, c, d] = bbox;
    let (x1, x2) = (scale(a.min(c), w), scale(a.max(c), w));
    let (y1, y2) = (scale(b.min(d), h), scale(b.max(d), h));
    if x2 <= x1 || y2 <= y1 {
        return None;
    }
    Some(image::imageops::crop_imm(page, x1, y1, x2 - x1, y2 - y1).to_image())
}

// ---- maths and tables ----

/// Maths delimiters and tables, left alone inside fenced code.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (is_code, part) in split_fences(text) {
        if is_code {
            out.push_str(part);
        } else {
            let norm = normalise_math(part);
            if has_table_tag(&norm) {
                out.push_str(&convert_tables(&norm));
            } else {
                out.push_str(&norm);
            }
        }
    }
    out
}

/// Normalise maths delimiters outside fenced code blocks. Idempotent, so it can
/// also clean up pages cached before a maths-tidying rule existed.
pub fn tidy_math(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (is_code, part) in split_fences(text) {
        if is_code {
            out.push_str(part);
        } else {
            out.push_str(&normalise_math(part));
        }
    }
    out
}

fn has_table_tag(s: &str) -> bool {
    s.as_bytes()
        .windows(6)
        .any(|w| w.eq_ignore_ascii_case(b"<table"))
}

/// `text` as consecutive parts, each marked as inside a fenced code block (the
/// fence lines included) or not.
fn split_fences(text: &str) -> Vec<(bool, &str)> {
    let mut parts = Vec::new();
    let (mut start, mut pos, mut in_code) = (0, 0, false);
    for line in text.split_inclusive('\n') {
        let line_end = pos + line.len();
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            if in_code {
                parts.push((true, &text[start..line_end]));
                start = line_end;
            } else {
                if start < pos {
                    parts.push((false, &text[start..pos]));
                }
                start = pos;
            }
            in_code = !in_code;
        }
        pos = line_end;
    }
    if start < text.len() {
        parts.push((in_code, &text[start..]));
    }
    parts
}

/// Where `pat` first occurs in `hay` outside a backslash escape.
fn find_unescaped(hay: &str, pat: &str) -> Option<usize> {
    let bytes = hay.as_bytes();
    let pat_bytes = pat.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + hay[i + 1..].chars().next().map_or(0, char::len_utf8);
        } else if bytes[i..].starts_with(pat_bytes) {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

/// The length of the single-dollar maths that `s` (which starts with `$`) opens,
/// delimiters included. Like pandoc: no space just inside the dollars, and the
/// closing one isn't followed by a digit, so "$5 and $6" isn't maths. Maths
/// doesn't run across a blank line.
fn inline_dollar_len(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.len() < 2 || s[1..].starts_with(char::is_whitespace) {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'\n' if bytes.get(i + 1) == Some(&b'\n') => return None,
            b'$' => {
                let after_space = s[..i].ends_with(char::is_whitespace);
                let before_digit = bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
                if !after_space && !before_digit {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The length of the code span that `s` opens with a run of `run` backticks,
/// closing run included. The closing run has to be exactly as long.
fn code_span_len(s: &str, run: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = run;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if len == run {
                return Some(i + len);
            }
            i += len;
        } else {
            i += 1;
        }
    }
    None
}

/// If `s` starts with `\( … \)` or `\[ … \]`: the dollar form and how many bytes
/// of `s` it replaces. Empty maths and maths over a blank line are left.
fn convert_bracketed(s: &str) -> Option<(String, usize)> {
    let (close, dollars) = if s.starts_with("\\(") {
        ("\\)", "$")
    } else if s.starts_with("\\[") {
        ("\\]", "$$")
    } else {
        return None;
    };
    let end = s[2..].find(close)?;
    let inner = &s[2..2 + end];
    if inner.trim().is_empty() || inner.contains("\n\n") {
        return None;
    }
    // A citation marker such as `\[1\]` or `\[12, 13\]` isn't maths.
    if inner
        .chars()
        .all(|c| c.is_ascii_digit() || " ,-\u{2013}\u{2014}".contains(c))
    {
        return None;
    }
    // Inline dollars may not have a space inside them; display ones don't care.
    let inner = if dollars == "$" { inner.trim() } else { inner };
    Some((format!("{dollars}{inner}{dollars}"), end + 4))
}

/// If `s` starts with `\$x\$` where `x` looks like maths: the `$x$` form and how
/// many bytes of `s` it replaces. The model sometimes escapes the dollars of its
/// own maths. A LaTeX command, script, brace, single symbol or coordinate tuple
/// can identify maths. Money (`\$5`, `\$1.50`) stays escaped.
fn repair_escaped_dollars(s: &str) -> Option<(String, usize)> {
    let body = s.strip_prefix("\\$")?;
    let bytes = body.as_bytes();
    let mut end = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if bytes.get(i + 1) == Some(&b'$') => {
                end = Some(i);
                break;
            }
            b'\\' => i += 1,
            b'$' => return None,
            b'\n' if bytes.get(i + 1) == Some(&b'\n') => return None,
            _ => {}
        }
        i += 1;
    }
    let inner = &body[..end?];
    let first = inner.chars().next()?;
    let last = inner.chars().next_back()?;
    if first.is_whitespace() || last.is_whitespace() {
        return None;
    }
    let single = inner.chars().count() == 1 && !first.is_ascii_digit();
    let command = inner
        .split('\\')
        .skip(1)
        .any(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()));
    if !(single || command || inner.contains(['^', '_', '{']) || is_coordinate_tuple(inner)) {
        return None;
    }
    Some((format!("${inner}$"), inner.len() + 4))
}

fn is_coordinate_tuple(s: &str) -> bool {
    let Some(items) = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    items.contains(',')
        && items.split(',').all(|item| {
            let item = item.trim();
            let mut chars = item.chars();
            let variable = chars.next().is_some_and(char::is_alphabetic) && chars.next().is_none();
            variable || item.parse::<f64>().is_ok_and(f64::is_finite)
        })
}

/// Whether `c` is a non-ASCII Greek letter or mathematical symbol.
fn is_math_unicode(c: char) -> bool {
    matches!(
        c,
        '\u{00B1}'
            | '\u{00B7}'
            | '\u{00D7}'
            | '\u{00F7}'
            | '\u{0370}'..='\u{03FF}'
            | '\u{2100}'..='\u{214F}'
            | '\u{2190}'..='\u{22FF}'
            | '\u{27C0}'..='\u{27EF}'
            | '\u{2980}'..='\u{2AFF}'
    )
}

/// Whether `s` (already trimmed, non-empty) looks like an inline maths
/// expression rather than prose or currency between two stray `$` signs.
fn looks_like_math(s: &str) -> bool {
    if s.chars().count() == 1 {
        return true;
    }
    let has_command = s.split('\\').skip(1).any(|rest| {
        rest.chars().next().is_some_and(|c| {
            c.is_ascii_alphabetic() || matches!(c, '{' | '}' | '|' | ',' | ';' | '!' | ' ')
        })
    });
    if has_command {
        return true;
    }
    if s.contains(['^', '_', '{', '}', '=', '+', '<', '>', '|']) {
        return true;
    }
    if s.chars().any(is_math_unicode) {
        return true;
    }
    if (s.contains('(') && s.contains(')')) || (s.contains('[') && s.contains(']')) {
        return true;
    }
    if s.ends_with(['-', '*', '/', ',', ';', ':']) {
        return false;
    }
    let mut alpha_run = 0usize;
    for c in s.chars() {
        if c.is_ascii_alphabetic() {
            alpha_run += 1;
            if alpha_run > 1 {
                return false;
            }
        } else {
            alpha_run = 0;
        }
    }
    true
}

/// If `s` starts with `$ x $` (or `$ x$` / `$x $`) where `x` looks like maths:
/// the tight `$x$` form and how many bytes of `s` it replaces. Models sometimes
/// put spaces just inside inline dollars, which breaks Pandoc/KaTeX/Obsidian
/// rendering. Currency (`$ 5 and $ 6`, `$ 5 - $ 10`) and prose between stray
/// dollars (`$ and $`) are left alone.
fn tighten_spaced_dollars(s: &str) -> Option<(String, usize)> {
    let body = s.strip_prefix('$')?;
    if body.starts_with('$') {
        return None;
    }
    let bytes = body.as_bytes();
    let mut end = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'\n' if bytes.get(i + 1) == Some(&b'\n') => return None,
            b'$' => {
                if bytes.get(i + 1) == Some(&b'$') {
                    return None;
                }
                end = Some(i);
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let end = end?;
    if bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let inner = &body[..end];
    let trimmed = inner.trim();
    if trimmed.is_empty() || trimmed.len() == inner.len() || !looks_like_math(trimmed) {
        return None;
    }
    Some((format!("${trimmed}$"), end + 2))
}

/// `\( x \)` becomes `$x$` and `\[ x \]` becomes `$$ x $$`. Escapes (`\$`, `\\`),
/// code spans and tight dollar maths are copied as they are. Spaced inline
/// dollars (`$ x $`) and escaped dollars around something that is plainly maths
/// are repaired.
fn normalise_math(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = bytes[i..]
            .iter()
            .position(|&b| matches!(b, b'\\' | b'`' | b'$'))
        else {
            out.push_str(&s[i..]);
            break;
        };
        if rel > 0 {
            out.push_str(&s[i..i + rel]);
            i += rel;
        }
        let rest = &s[i..];
        let b = bytes[i];
        if b == b'\\'
            && let Some((converted, used)) =
                convert_bracketed(rest).or_else(|| repair_escaped_dollars(rest))
        {
            out.push_str(&converted);
            i += used;
            continue;
        }
        if b == b'$'
            && !rest.starts_with("$$")
            && let Some((tightened, used)) = tighten_spaced_dollars(rest)
        {
            out.push_str(&tightened);
            i += used;
            continue;
        }
        let used = match b {
            // A backslash keeps the character it escapes.
            b'\\' => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
            b'`' => {
                let run = rest.bytes().take_while(|&x| x == b'`').count();
                code_span_len(rest, run).unwrap_or(run)
            }
            b'$' if rest.starts_with("$$") => {
                find_unescaped(&rest[2..], "$$").map_or(2, |end| end + 4)
            }
            b'$' => inline_dollar_len(rest).unwrap_or(1),
            _ => unreachable!(),
        };
        out.push_str(&rest[..used]);
        i += used;
    }
    out
}

/// Replace every simple HTML table in `s` with a GFM one. A table with a span,
/// attributes, other tags inside it or no end is left as it is.
fn convert_tables(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    // The last thing written was a table, so the next text needs a blank line.
    let mut after_table = false;
    while let Some(rel) = lower[pos..].find("<table") {
        let start = pos + rel;
        let Some(close) = lower[start..].find("</table>") else {
            break;
        };
        let end = start + close + "</table>".len();
        push_text(&mut out, &s[pos..start], after_table);
        let gfm = if lower[start + 6..start + close].contains("<table") {
            None
        } else {
            table_to_gfm(&s[start..end])
        };
        match gfm {
            Some(table) => {
                out.truncate(out.trim_end_matches('\n').len());
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(&table);
                after_table = true;
            }
            None => {
                out.push_str(&s[start..end]);
                after_table = false;
            }
        }
        pos = end;
    }
    push_text(&mut out, &s[pos..], after_table);
    out
}

fn push_text(out: &mut String, text: &str, after_table: bool) {
    let trimmed = text.trim_start_matches('\n');
    if after_table && !trimmed.is_empty() {
        out.push_str("\n\n");
        out.push_str(trimmed);
    } else {
        out.push_str(text);
    }
}

/// `cell` made safe for a GFM table cell, where a `|` has to be escaped. Outside
/// maths that is `\|`. Inside `$…$` it is `\vert{}`, because GFM drops the
/// backslash before the maths is read and a bare `\|` in maths is a norm sign.
fn escape_pipes(cell: &str) -> String {
    if !cell.contains('|') {
        return cell.to_string();
    }
    // Escaped characters (`\|` included) stay as they are.
    let push_escaped = |out: &mut String, part: &str, with: &str| {
        let mut chars = part.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    out.push(c);
                    out.extend(chars.next());
                }
                '|' => out.push_str(with),
                _ => out.push(c),
            }
        }
    };
    let mut out = String::with_capacity(cell.len() + 8);
    let bytes = cell.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = bytes[i..]
            .iter()
            .position(|&b| matches!(b, b'\\' | b'$' | b'|'))
        else {
            out.push_str(&cell[i..]);
            break;
        };
        if rel > 0 {
            out.push_str(&cell[i..i + rel]);
            i += rel;
        }
        let rest = &cell[i..];
        let (used, in_maths) = match bytes[i] {
            b'\\' => (
                1 + rest[1..].chars().next().map_or(0, char::len_utf8),
                false,
            ),
            b'$' if rest.starts_with("$$") => match find_unescaped(&rest[2..], "$$") {
                Some(end) => (end + 4, true),
                None => (2, false),
            },
            b'$' => inline_dollar_len(rest).map_or((1, false), |n| (n, true)),
            b'|' => {
                out.push_str("\\|");
                i += 1;
                continue;
            }
            _ => unreachable!(),
        };
        push_escaped(
            &mut out,
            &rest[..used],
            if in_maths { "\\vert{}" } else { "\\|" },
        );
        i += used;
    }
    out
}

/// The `<table>…</table>` in `html` as a GFM table, if it is a plain grid: only
/// `table`, `thead`, `tbody`, `tr`, `th` and `td` tags, none with attributes
/// (so no `colspan` or `rowspan`), and no tags inside a cell. The first row is
/// the header, as GFM wants one.
fn table_to_gfm(html: &str) -> Option<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Option<Vec<String>> = None;
    let mut cell: Option<(String, &str)> = None;
    let mut rest = html;
    while !rest.is_empty() {
        let (text, tag, after) = match rest.find('<') {
            Some(lt) => {
                let gt = rest[lt..].find('>')? + lt;
                (&rest[..lt], &rest[lt + 1..gt], &rest[gt + 1..])
            }
            None => (rest, "", ""),
        };
        match &mut cell {
            Some((content, _)) => content.push_str(text),
            None if text.trim().is_empty() => {}
            None => return None,
        }
        rest = after;
        if tag.is_empty()
            || tag.eq_ignore_ascii_case("table")
            || tag.eq_ignore_ascii_case("/table")
            || tag.eq_ignore_ascii_case("thead")
            || tag.eq_ignore_ascii_case("/thead")
            || tag.eq_ignore_ascii_case("tbody")
            || tag.eq_ignore_ascii_case("/tbody")
        {
        } else if tag.eq_ignore_ascii_case("tr") && row.is_none() && cell.is_none() {
            row = Some(Vec::new());
        } else if tag.eq_ignore_ascii_case("/tr") && cell.is_none() {
            rows.push(row.take()?);
        } else if (tag.eq_ignore_ascii_case("td") || tag.eq_ignore_ascii_case("th"))
            && cell.is_none()
            && row.is_some()
        {
            cell = Some((
                String::new(),
                if tag.eq_ignore_ascii_case("td") {
                    "td"
                } else {
                    "th"
                },
            ));
        } else if tag.eq_ignore_ascii_case("/td") || tag.eq_ignore_ascii_case("/th") {
            let (content, kind) = cell.take()?;
            if !tag[1..].eq_ignore_ascii_case(kind) {
                return None;
            }
            let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
            row.as_mut()?.push(escape_pipes(&flat));
        } else {
            return None;
        }
    }
    if row.is_some() || cell.is_some() || rows.is_empty() || rows.iter().any(Vec::is_empty) {
        return None;
    }
    let width = rows.iter().map(Vec::len).max()?;
    let line = |cells: &[String]| {
        let mut cells = cells.to_vec();
        cells.resize(width, String::new());
        format!("| {} |", cells.join(" | "))
    };
    let mut out = vec![line(&rows[0]), line(&vec!["---".to_string(); width])];
    out.extend(rows[1..].iter().map(|r| line(r)));
    Some(out.join("\n"))
}

// ---- runaway output ----

/// Cut `text` after a non-empty line has been seen `MAX_REPEATS` times in a row
/// (blank lines between don't break the run). The flag says whether it was cut.
fn cut_repeats(text: String) -> (String, bool) {
    let mut seen: Option<&str> = None;
    let mut count = 0;
    let mut kept = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if !t.is_empty() {
            if seen == Some(t) {
                count += 1;
            } else {
                seen = Some(t);
                count = 1;
            }
            if count > MAX_REPEATS {
                return (text[..kept].trim_end().to_string(), true);
            }
        }
        kept += line.len();
    }
    (text, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::pdf::Pdf;
    use std::path::{Path, PathBuf};

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(fixtures().join(name)).unwrap()
    }

    /// A white page, made once: filling 1.4 M pixels in a debug build costs
    /// tens of milliseconds, and most tests here call this.
    fn blank() -> &'static RgbImage {
        static PAGE: std::sync::OnceLock<RgbImage> = std::sync::OnceLock::new();
        PAGE.get_or_init(|| RgbImage::from_pixel(1000, 1400, image::Rgb([255, 255, 255])))
    }

    fn processed(raw: &str) -> Processed {
        process(raw, Some(blank()), false)
    }

    /// Whether `line` still looks like the start of a grounding block.
    fn looks_like_block(line: &str) -> bool {
        line.starts_with("![")
            && line
                .find("](")
                .is_some_and(|i| line[i + 2..].starts_with(|c: char| c.is_ascii_digit()))
    }

    #[test]
    fn grounding_fixtures_leave_no_block_markup() {
        for name in [
            "cloud_grounding_p1.txt",
            "cloud_grounding_p2.txt",
            "cloud_grounding_p3.txt",
            "lighton_grounding_p3.txt",
        ] {
            let out = processed(&fixture(name));
            assert!(!out.truncated, "{name}");
            assert!(!out.md.is_empty(), "{name}");
            assert!(!out.md.contains("![page_number]"), "{name}");
            for line in out.md.lines() {
                assert!(!looks_like_block(line), "{name}: {line}");
            }
        }
        let p3 = processed(&fixture("cloud_grounding_p3.txt")).md;
        assert!(!p3.contains("<table"));
        assert!(p3.contains("| Model | Precision | Recall | F1 Score | Test Acc. | Runtime |"));
        assert!(p3.contains("| QNN-P | 0.94 | 0.96 | 0.95 | 0.95 | 1 min |"));
        // The text of a list block that starts on the line after its header.
        let p2 = processed(&fixture("cloud_grounding_p2.txt")).md;
        assert!(p2.contains("\n\n1) *RealAmplitudes*: The RealAmplitudes ansatz"));
        // Blocks are kept in the order given, a blank line apart.
        let first = p2.find("Fig. 2: Representation").unwrap();
        let second = p2.find("To assess the model").unwrap();
        assert!(first < second);
        assert!(p2.contains("(c)\n\nFig. 2:"));
    }

    #[test]
    fn figure_block_becomes_png_and_embed() {
        let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join(crate::ocr::pdf::LIBRARY);
        let pdf = Pdf::bind(&lib).unwrap();
        let page = pdf
            .render(&fixtures().join("maths-3p.pdf"), 2, 2048)
            .unwrap();
        let out = process(&fixture("cloud_grounding_p2.txt"), Some(&page), false);
        let names: Vec<&str> = out.figures.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["fig1.png", "fig2.png", "fig3.png"]);
        assert!(out.md.contains(
            "![Quantum circuit diagram with angle embedding and RY/RX gates across 4 qubit lines.](fig1.png)"
        ));
        assert!(out.md.contains("(fig2.png)\n\n(b)"));
        assert!(out.md.contains("(fig3.png)\n\n(c)"));
        // Figure 1 is the box (86,77)-(493,162) of the page.
        let (w, h) = (f64::from(page.width()), f64::from(page.height()));
        let fig = image::load_from_memory(&out.figures[0].1)
            .unwrap()
            .to_rgb8();
        assert!((f64::from(fig.width()) - 407.0 * w / 1000.0).abs() <= 2.0);
        assert!((f64::from(fig.height()) - 85.0 * h / 1000.0).abs() <= 2.0);
        // It is a crop of the page, not a blank.
        let first = *fig.get_pixel(0, 0);
        assert!(fig.pixels().any(|p| *p != first));
    }

    #[test]
    fn code_listings_are_fenced_whichever_model_read_them() {
        let code = "def f(x):\n    # twice\n\n    return 2 * x";
        let raw = format!("![text](0,0,9,9) Before\n\n![code](0,10,9,90) {code}\n\n");
        assert_eq!(processed(&raw).md, format!("Before\n\n```\n{code}\n```"));
        let fenced = "![code](0,10,9,90) ```python\nx = 1\n```";
        assert_eq!(processed(fenced).md, "```python\nx = 1\n```");
        // A shell's dollars aren't maths.
        let shell = "PATH=$HOME/bin:$PATH\necho $PATH";
        assert_eq!(listing(shell), format!("```\n{shell}\n```"));
    }

    #[test]
    fn algorithms_with_maths_keep_their_lines_outside_a_fence() {
        let raw = "![code](0,10,9,90) 1: for $i = 1$ do\n  2: \\(x_i \\gets 0\\)";
        assert_eq!(
            processed(raw).md,
            "1: for $i = 1$ do  \n\u{a0}\u{a0}\u{a0}\u{a0}2: $x_i \\gets 0$"
        );
    }

    #[test]
    fn an_equation_number_beside_its_equation_becomes_its_tag() {
        let formula = "![formula](200,100,700,140) $$\nx = 1\n$$";
        let number = "![text](850,110,900,130) (3.2a)";
        let want = "$$\nx = 1 \\tag{3.2a}\n$$";
        for raw in [
            format!("{formula}\n\n{number}"),
            format!("{number}\n\n{formula}"),
        ] {
            let out = processed(&raw);
            assert_eq!(out.md, want);
            assert_eq!(out.boxes[0].r#box, [200, 100, 900, 140]);
        }
        // Not on its line, numbered already, or not a number.
        for raw in [
            format!("{formula}\n\n![text](850,300,900,320) (3)"),
            format!("![formula](200,100,700,140) $$x \\tag{{1}}$$\n\n{number}"),
            format!("{formula}\n\n![text](850,110,900,130) (see)"),
        ] {
            assert_eq!(processed(&raw).boxes.len(), 2, "{raw}");
        }
    }

    #[test]
    fn figure_box_is_clamped_and_empty_boxes_are_skipped() {
        let page = RgbImage::from_pixel(200, 100, image::Rgb([10, 20, 30]));
        let raw = "![image](900,900,1200,1500) edge\n\n![image](500,500,500,800) flat\n\n![text](0,0,10,10) after";
        let out = process(raw, Some(&page), false);
        assert_eq!(out.figures.len(), 1);
        let fig = image::load_from_memory(&out.figures[0].1).unwrap();
        assert_eq!((fig.width(), fig.height()), (20, 10));
        assert_eq!(out.md, "![edge](fig1.png)\n\nafter");
    }

    #[test]
    fn figure_alt_text_escapes_brackets_and_backslashes_and_may_be_empty() {
        let raw = "![image](0,0,500,500) a [b] c\n\n![image](500,500,1000,1000)\n";
        let out = processed(raw);
        assert_eq!(out.md, "![a [b\\] c](fig1.png)\n\n![](fig2.png)");
        // Backslashes first, so one before a `]` can't undo its escape.
        let raw = "![image](0,0,500,500) on [0,1] a\\b\\\n\n![image](500,500,1000,1000) x\\]\n";
        let out = processed(raw);
        assert_eq!(
            out.md,
            "![on [0,1\\] a\\\\b\\\\](fig1.png)\n\n![x\\\\\\]](fig2.png)"
        );
    }

    #[test]
    fn a_markdown_image_in_content_is_not_a_block() {
        let raw = "![text](0,0,10,10) see ![x](a.png) and\n![y](1,2,3) here\n![caption](0,0,1,1) c";
        let out = processed(raw);
        assert_eq!(out.md, "see ![x](a.png) and\n![y](1,2,3) here\n\nc");
    }

    #[test]
    fn math_delimiters_normalised() {
        assert_eq!(processed(r"a \(x\) b \[y\]").md, "a $x$ b $$y$$");
        assert_eq!(processed("\\[\nx^2\n\\]").md, "$$\nx^2\n$$");
        assert_eq!(processed(r"\( x \)").md, "$x$");
    }

    #[test]
    fn math_delimiters_inside_grounding_blocks() {
        let out = processed(r"![text](0,0,10,10) let \(n\) be odd");
        assert_eq!(out.md, "let $n$ be odd");
    }

    #[test]
    fn escaped_dollar_untouched() {
        assert_eq!(
            processed(r"costs \$5 and \(x\) costs \$6").md,
            r"costs \$5 and $x$ costs \$6"
        );
        assert_eq!(processed(r"\$ \( y \)").md, r"\$ $y$");
    }

    #[test]
    fn escaped_maths_dollars_are_repaired() {
        assert_eq!(processed(r"let \$x\$ be").md, "let $x$ be");
        assert_eq!(
            processed(r"with \$\alpha_1\$ and \$n^2\$ and \$e^{i\pi}\$").md,
            r"with $\alpha_1$ and $n^2$ and $e^{i\pi}$"
        );
        assert_eq!(processed(r"a \$+\$ b").md, "a $+$ b");
        assert_eq!(
            processed("intro\n<table><tr><td>\\$|0\\rangle\\$</td></tr></table>").md,
            "intro\n\n| $\\vert{}0\\rangle$ |\n| --- |"
        );
        // Money is not maths.
        assert_eq!(processed(r"\$5").md, r"\$5");
        assert_eq!(processed(r"\$1.50").md, r"\$1.50");
        assert_eq!(processed(r"costs \$5 and \$6").md, r"costs \$5 and \$6");
        assert_eq!(processed(r"\$5\$6 or \$1.50\$").md, r"\$5\$6 or \$1.50\$");
        // A lone escaped dollar, or one pair around prose, stays.
        assert_eq!(processed(r"only \$x here").md, r"only \$x here");
        assert_eq!(processed(r"\$ a \$").md, r"\$ a \$");
        // Code is left alone.
        assert_eq!(processed(r"`\$x\$`").md, r"`\$x\$`");
    }

    #[test]
    fn escaped_coordinate_tuples_are_repaired() {
        let input = r"Let \$(x, y)\$ and \$(-1, 2, z)\$ be points.";
        let expected = "Let $(x, y)$ and $(-1, 2, z)$ be points.";
        assert_eq!(processed(input).md, expected);
        assert_eq!(tidy_math(input), expected);
        assert_eq!(tidy_math(expected), expected);
        let literals = r"Keep \$5, \$(red, blue)\$, \$(x)\$, and `\$(x, y)\$`.";
        assert_eq!(tidy_math(literals), literals);
    }

    #[test]
    fn spaced_inline_dollars_are_tightened() {
        let input = "In analyzing this process, key roles are played by the expectation \
            $ m = \\mathbb{E}[X] = \\sum_{k=0}^{\\infty} k p_k $, which we shall assume to be \
            finite, and by the probability generating function $ f = f_X $ of $ X $, defined \
            by $ f(\\theta) = \\mathbb{E}[\\theta^X] = \\sum_{k=0}^{\\infty} p_k \\theta^k $.";
        let expected = "In analyzing this process, key roles are played by the expectation \
            $m = \\mathbb{E}[X] = \\sum_{k=0}^{\\infty} k p_k$, which we shall assume to be \
            finite, and by the probability generating function $f = f_X$ of $X$, defined \
            by $f(\\theta) = \\mathbb{E}[\\theta^X] = \\sum_{k=0}^{\\infty} p_k \\theta^k$.";
        assert_eq!(processed(input).md, expected);

        // One-sided spaces and simple expressions.
        assert_eq!(
            processed("let $ x$ and $y $ be $ f(x) $").md,
            "let $x$ and $y$ be $f(x)$"
        );
        assert_eq!(processed("$x + y $ and $z$").md, "$x + y$ and $z$");
        assert_eq!(
            processed("on $ [0, 1] $ with $ x - y $ and $ 2n $").md,
            "on $[0, 1]$ with $x - y$ and $2n$"
        );
        assert_eq!(
            processed("<table><tr><td>$ |x| $</td></tr></table>").md,
            "| $\\vert{}x\\vert{}$ |\n| --- |"
        );

        // Currency, prose between stray dollars, display maths and code stay untouched.
        assert_eq!(processed("costs $ 5 and $ 6").md, "costs $ 5 and $ 6");
        assert_eq!(processed("range $ 5 - $ 10").md, "range $ 5 - $ 10");
        assert_eq!(processed("prices $ 5, $ 10").md, "prices $ 5, $ 10");
        assert_eq!(processed("costs $5 and $6").md, "costs $5 and $6");
        assert_eq!(processed(r"\$foo()$ and $bar\$").md, r"\$foo()$ and $bar\$");
        assert_eq!(processed("`$ x $` and $$ x $$").md, "`$ x $` and $$ x $$");

        // Spaced inline maths (superscripts, expressions, commands).
        assert_eq!(
            processed(
                "in this book $ ^{2} $.\n\nTry $ Hs = (H + H^{T})/2 $, where $ (\\cdot)^{T} $."
            )
            .md,
            "in this book $^{2}$.\n\nTry $Hs = (H + H^{T})/2$, where $(\\cdot)^{T}$."
        );
    }

    #[test]
    fn find_unescaped_handles_multibyte_after_backslash() {
        assert_eq!(
            processed("$$ \\於 + x $$ and $ y $").md,
            "$$ \\於 + x $$ and $y$"
        );
    }

    #[test]
    fn math_inside_code_or_dollars_is_left_alone() {
        assert_eq!(processed(r"`\(x\)` and \(y\)").md, r"`\(x\)` and $y$");
        assert_eq!(
            processed("```\n\\(x\\)\n```\n\\(y\\)").md,
            "```\n\\(x\\)\n```\n$y$"
        );
        assert_eq!(
            processed(r"$a \(b\) c$ then \(d\)").md,
            r"$a \(b\) c$ then $d$"
        );
        assert_eq!(processed("$$\n\\[a\\]\n$$").md, "$$\n\\[a\\]\n$$");
        // A lone dollar sign doesn't swallow what follows.
        assert_eq!(processed(r"pay $5 for \(x\)").md, r"pay $5 for $x$");
        // An unclosed delimiter stays as it is.
        assert_eq!(processed(r"open \(x").md, r"open \(x");
    }

    #[test]
    fn simple_table_to_gfm() {
        let raw = "<table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>";
        assert_eq!(processed(raw).md, "| a | b |\n| --- | --- |\n| 1 | 2 |");
    }

    #[test]
    fn table_with_sections_whitespace_and_surrounding_text() {
        let raw = "Before\n<table>\n  <thead>\n    <tr>\n      <th>x</th>\n      <th>y | z</th>\n    </tr>\n  </thead>\n  <tbody>\n    <tr><td>\\(a\\)</td><td></td></tr>\n    <tr><td>c</td></tr>\n  </tbody>\n</table>\nAfter";
        assert_eq!(
            processed(raw).md,
            "Before\n\n| x | y \\| z |\n| --- | --- |\n| $a$ |  |\n| c |  |\n\nAfter"
        );
    }

    #[test]
    fn a_table_without_header_cells_uses_its_first_row() {
        let raw = "<table><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>";
        assert_eq!(processed(raw).md, "| 1 | 2 |\n| --- | --- |\n| 3 | 4 |");
    }

    #[test]
    fn ket_in_table_cell_stays_valid_latex() {
        let raw = "<table><tr><th>state</th><th>a | b</th></tr><tr><td>\\(|0\\rangle\\)</td><td>$\\langle 0|1\\rangle$ or $||v||$ | x</td></tr></table>";
        assert_eq!(
            processed(raw).md,
            "| state | a \\| b |\n| --- | --- |\n| $\\vert{}0\\rangle$ | $\\langle 0\\vert{}1\\rangle$ or $\\vert{}\\vert{}v\\vert{}\\vert{}$ \\| x |"
        );
    }

    #[test]
    fn colspan_table_kept() {
        let raw = "<table><tr><th colspan=\"2\">a</th></tr><tr><td>1</td><td>2</td></tr></table>";
        assert_eq!(processed(raw).md, raw);
        let raw = "<table><tr><td rowspan=2>a</td><td>b</td></tr><tr><td>c</td></tr></table>";
        assert_eq!(processed(raw).md, raw);
    }

    #[test]
    fn nested_markup_in_a_cell_keeps_the_table() {
        let raw = "<table><tr><td>a<br>b</td></tr></table>";
        assert_eq!(processed(raw).md, raw);
        let raw = "<table><tr><td><table><tr><td>x</td></tr></table></td></tr></table>";
        assert_eq!(processed(raw).md, raw);
        let raw = "<table><tr><td>a";
        assert_eq!(processed(raw).md, raw);
    }

    #[test]
    fn repetition_guard_truncates() {
        let mut raw = String::from("start\n");
        for _ in 0..30 {
            raw.push_str("same line\n");
        }
        raw.push_str("never seen\n");
        let out = processed(&raw);
        assert!(out.truncated);
        assert_eq!(out.md.matches("same line").count(), 8);
        assert!(!out.md.contains("never seen"));
        assert!(out.md.starts_with("start\nsame line\n"));
    }

    #[test]
    fn repetition_guard_sees_through_blank_lines_and_spares_eight() {
        let blocks = "![text](0,0,1,1) again\n\n".repeat(20);
        let out = processed(&blocks);
        assert!(out.truncated);
        assert_eq!(out.md.matches("again").count(), 8);

        let eight = "again\n".repeat(8);
        let out = processed(&eight);
        assert!(!out.truncated);
        assert_eq!(out.md, eight.trim_end());
        // Interrupted runs don't add up.
        let broken = "a\n".repeat(5) + "b\n" + &"a\n".repeat(5);
        assert!(!processed(&broken).truncated);
    }

    #[test]
    fn figures_from_cut_off_text_are_dropped() {
        let page = RgbImage::from_pixel(100, 100, image::Rgb([1, 2, 3]));
        let raw = format!(
            "![image](0,0,500,500) one\n\n{}![image](0,0,500,500) two\n",
            "![text](0,0,1,1) loop\n\n".repeat(12)
        );
        let out = process(&raw, Some(&page), false);
        assert!(out.truncated);
        assert_eq!(out.figures.len(), 1);
        assert!(!out.md.contains("fig2.png"));
    }

    #[test]
    fn repeated_figure_blocks_are_cropped_once() {
        let raw = "![image](0,0,500,500) a loop\n\n".repeat(30) + "![text](0,0,1,1) after\n";
        let out = processed(&raw);
        assert_eq!(out.figures.len(), 1);
        assert_eq!(out.md, "![a loop](fig1.png)\n\nafter");
        assert!(out.truncated);
        // A couple of equal figures in a row are not a runaway.
        let two = "![image](0,0,500,500) same\n\n![image](0,0,500,500) same\n";
        let out = processed(two);
        assert_eq!(out.figures.len(), 1);
        assert!(!out.truncated);
    }

    #[test]
    fn figures_are_capped_per_page() {
        let mut raw = String::new();
        for i in 0..25 {
            raw.push_str(&format!("![image](0,0,500,500) figure {i}\n\n"));
        }
        let out = processed(&raw);
        assert_eq!(out.figures.len(), 20);
        assert!(out.truncated);
        assert!(out.md.contains("(fig20.png)"));
        assert!(!out.md.contains("fig21.png"));
    }

    #[test]
    fn citation_markers_are_not_maths() {
        assert_eq!(
            processed(r"see \[1\] and \[12, 13\]").md,
            r"see \[1\] and \[12, 13\]"
        );
        assert_eq!(
            processed(r"refs \[3-5\] \[2–4\] \(7\)").md,
            r"refs \[3-5\] \[2–4\] \(7\)"
        );
        assert_eq!(processed(r"\[1\] \[n\]").md, r"\[1\] $$n$$");
    }

    fn bb(line: u32, end: u32, r#box: [u32; 4]) -> BlockBox {
        BlockBox { line, end, r#box }
    }

    #[test]
    fn each_block_keeps_its_lines_and_box() {
        let raw = "![text](0,0,10,10) a\n\n![page_number](900,900,910,910) 7\n\n\
                   ![title](1,2,3,4) # T\n\n![text](5,6,7,8) line1\nline2\n\n![text](9,9,9,9)   \n";
        let out = processed(raw);
        assert_eq!(out.md, "a\n\n# T\n\nline1\nline2");
        assert_eq!(
            out.boxes,
            [
                bb(0, 1, [0, 0, 10, 10]),
                bb(2, 3, [1, 2, 3, 4]),
                bb(4, 6, [5, 6, 7, 8])
            ]
        );
        // Text with no block headers has no boxes.
        assert!(processed("a\n\nb").boxes.is_empty());
    }

    #[test]
    fn a_text_plus_block_widens_the_box_it_carries_on() {
        let raw = "![text](10,10,50,20) the cat\n\n![text+](60,5,90,15) the mat.\n\n\
                   ![formula](0,30,100,40) $$x$$\n\n![text+](1,50,2,60) alone";
        let out = processed(raw);
        assert_eq!(out.md, "the cat the mat.\n\n$$x$$\n\nalone");
        assert_eq!(
            out.boxes,
            [
                bb(0, 1, [10, 5, 90, 20]),
                bb(2, 3, [0, 30, 100, 40]),
                bb(4, 5, [1, 50, 2, 60])
            ]
        );
    }

    #[test]
    fn figures_and_tables_get_their_blocks_box() {
        let raw = "![image](0,0,500,500) a plot\n\n\
                   ![table](0,600,1000,700) <table><tr><th>a</th></tr><tr><td>1</td></tr></table>\n\n\
                   ![text](0,800,1000,900) after";
        let out = processed(raw);
        assert_eq!(
            out.md,
            "![a plot](fig1.png)\n\n| a |\n| --- |\n| 1 |\n\nafter"
        );
        assert_eq!(
            out.boxes,
            [
                bb(0, 1, [0, 0, 500, 500]),
                bb(2, 5, [0, 600, 1000, 700]),
                bb(6, 7, [0, 800, 1000, 900])
            ]
        );
    }

    #[test]
    fn text_before_the_first_header_has_no_box() {
        let out = processed("loose text\nmore\n![text](1,1,2,2) b");
        assert_eq!(out.md, "loose text\nmore\n\nb");
        assert_eq!(out.boxes, [bb(3, 4, [1, 1, 2, 2])]);
    }

    #[test]
    fn boxes_past_the_repeat_cut_are_dropped_or_cut_short() {
        let blocks: String = (0..20)
            .map(|i| format!("![text](0,{i},1,{i}) again\n\n"))
            .collect();
        let out = processed(&format!("![title](0,0,9,9) intro\n\n{blocks}"));
        assert!(out.truncated);
        assert_eq!(out.boxes.len(), 9);
        assert_eq!(out.boxes[8], bb(16, 17, [0, 7, 1, 7]));
        assert_eq!(out.md.split('\n').count(), 17);

        let raw = format!("![text](0,0,1,1) start\n{}", "same\n".repeat(30));
        let out = processed(&format!("{raw}\n![text](2,2,3,3) never"));
        assert!(out.truncated);
        assert_eq!(out.boxes, [bb(0, 9, [0, 0, 1, 1])]);
    }

    #[test]
    fn fixture_boxes_cover_their_blocks_lines() {
        for name in [
            "cloud_grounding_p1.txt",
            "cloud_grounding_p2.txt",
            "cloud_grounding_p3.txt",
            "lighton_grounding_p3.txt",
        ] {
            let out = processed(&fixture(name));
            let lines: Vec<&str> = out.md.split('\n').collect();
            assert!(!out.boxes.is_empty(), "{name}");
            let mut next = 0;
            for b in &out.boxes {
                let (line, end) = (b.line as usize, b.end as usize);
                assert!(
                    line >= next && line < end && end <= lines.len(),
                    "{name}: {b:?}"
                );
                assert!(!lines[line].trim().is_empty(), "{name}: {b:?}");
                assert!(!lines[end - 1].is_empty(), "{name}: {b:?}");
                assert!(lines.get(end).is_none_or(|l| l.is_empty()), "{name}: {b:?}");
                next = end + 1;
            }
            assert_eq!(next - 1, lines.len(), "{name}: the last box ends the page");
        }
        // The first blocks of page 1: the page number is dropped.
        let p1 = processed(&fixture("cloud_grounding_p1.txt"));
        assert_eq!(
            p1.boxes[..3],
            [
                bb(0, 1, [88, 70, 239, 85]),
                bb(2, 3, [99, 88, 454, 135]),
                bb(4, 5, [99, 137, 266, 148])
            ]
        );
    }

    #[test]
    fn tidying_each_block_alone_changes_nothing_in_the_recorded_answers() {
        for name in [
            "cloud_grounding_p1.txt",
            "cloud_grounding_p2.txt",
            "cloud_grounding_p3.txt",
            "lighton_grounding_p3.txt",
        ] {
            let mut figures = Vec::new();
            let (pieces, _) = assemble(&fixture(name), Some(blank()), &mut figures);
            let whole: Vec<&str> = pieces.iter().map(|p| p.text.as_str()).collect();
            assert_eq!(join(&pieces).0, tidy(&whole.join("\n\n")), "{name}");
        }
    }

    #[test]
    fn hitting_the_token_limit_flags_the_page() {
        let out = process("short", Some(blank()), true);
        assert!(out.truncated);
        assert_eq!(out.md, "short");
    }

    #[test]
    fn plain_fixture_round_trips() {
        for name in ["lighton_plain_p1.txt", "lighton_plain_p2.txt"] {
            let raw = fixture(name);
            let out = processed(&raw);
            assert_eq!(out.md, raw, "{name}");
            assert!(!out.truncated, "{name}");
            assert!(out.figures.is_empty());
        }
    }

    #[test]
    fn the_page_image_is_needed_only_for_figures() {
        let p1 = fixture("cloud_grounding_p1.txt");
        let p2 = fixture("cloud_grounding_p2.txt");
        assert!(!needs_image(&p1));
        assert!(needs_image(&p2));
        // A text page gives the same markdown whether or not the image is there,
        // so skipping its decode changes nothing.
        let page = blank();
        let loaded = process(&p1, Some(page), false);
        let skipped = process(&p1, None, false);
        assert_eq!(loaded.md, skipped.md);
        assert!(skipped.figures.is_empty());
    }

    /// `process` must stay far inside the 300 ms a page may spend on the CPU.
    /// Run with `cargo test --release ocr::post -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing; run with --release -- --ignored --nocapture"]
    fn perf_post_page_under_50ms() {
        let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join(crate::ocr::pdf::LIBRARY);
        let pdf = Pdf::bind(&lib).unwrap();
        let render_start = std::time::Instant::now();
        let page = pdf
            .render(&fixtures().join("maths-3p.pdf"), 2, 2048)
            .unwrap();
        println!("render page 2 at 2048: {:?}", render_start.elapsed());
        let raw = fixture("cloud_grounding_p2.txt");
        let mut best = std::time::Duration::MAX;
        for _ in 0..10 {
            let start = std::time::Instant::now();
            let out = process(&raw, Some(&page), false);
            best = best.min(start.elapsed());
            assert_eq!(out.figures.len(), 3);
        }
        println!("process on cloud_grounding_p2 (best of 10): {best:?}");
        assert!(best < std::time::Duration::from_millis(50), "{best:?}");
    }
}
