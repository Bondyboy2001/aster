//! Surya OCR 2.5 (`datalab-to/surya-ocr-2.5`) and Chandra OCR 2
//! (`datalab-to/chandra-ocr-2`) client-side support:
//! prompts, sampling/retry/stop settings, Surya 2.5 compact-format decoder,
//! merged-cell normalizer, and HTML-to-grounding-markdown converter
//! (ported from the former `cloud/datalab_server.py`, `surya-ocr==0.23.0`, and
//! `chandra-ocr==0.2.0`).

use std::fmt::Write as _;

pub const SURYA_MODEL: &str = "datalab-to/surya-ocr-2.5";
pub const CHANDRA_MODEL: &str = "datalab-to/chandra-ocr-2";

/// Surya 2.5's `HIGH_ACCURACY_BBOX_PROMPT`.
pub const SURYA_PROMPT: &str = "OCR this image to HTML. Each block is a div with data-label and data-bbox (x0 y0 x1 y1, normalized 0-1000).";

/// Chandra 2's `OCR_LAYOUT_PROMPT`.
pub const CHANDRA_PROMPT: &str = "OCR this image to HTML, arranged as layout blocks.  Each layout block should be a div with the data-bbox attribute representing the bounding box of the block in x0 y0 x1 y1 format.  Bboxes are normalized 0-1000. The data-label attribute is the label for the block.

Use the following labels:
- Caption
- Footnote
- Equation-Block
- List-Group
- Page-Header
- Page-Footer
- Image
- Section-Header
- Table
- Text
- Complex-Block
- Code-Block
- Form
- Table-Of-Contents
- Figure
- Chemical-Block
- Diagram
- Bibliography
- Blank-Page

Only use these tags ['math', 'br', 'i', 'b', 'u', 'del', 'sup', 'sub', 'table', 'tr', 'td', 'p', 'th', 'div', 'pre', 'h1', 'h2', 'h3', 'h4', 'h5', 'ul', 'ol', 'li', 'input', 'a', 'span', 'img', 'hr', 'tbody', 'small', 'caption', 'strong', 'thead', 'big', 'code', 'chem'], and these attributes ['class', 'colspan', 'rowspan', 'display', 'checked', 'type', 'border', 'value', 'style', 'href', 'alt', 'align', 'data-bbox', 'data-label'].

Guidelines:
* Inline math: Surround math with <math>...</math> tags. Math expressions should be rendered in KaTeX-compatible LaTeX. Use display for block math.
* Tables: Use colspan and rowspan attributes to match table structure.
* Formatting: Maintain consistent formatting with the image, including spacing, indentation, subscripts/superscripts, and special characters.
* Images: Include a description of any images in the alt attribute of an <img> tag. Do not fill out the src property. Describe in detail inside the div tag. Also convert charts to high fidelity data, and convert diagrams to mermaid.
* Forms: Mark checkboxes and radio buttons properly.
* Text: join lines together properly into paragraphs using <p>...</p> tags.  Use <br> tags for line breaks within paragraphs, but only when absolutely necessary to maintain meaning.
* Chemistry: Use <chem>...</chem> tags for chemical formulas with reactive SMILES.
* Lists: Preserve indents and proper list markers.
* Use the simplest possible HTML structure that accurately represents the content of the block.
* Make sure the text is accurate and easy for a human to read and interpret.  Reading order should be correct and natural.";

/// Surya 2.5 has a character vocabulary and can spell `<|im_end|>` as text.
pub const SURYA_STOP: &[&str] = &["<|im_end|>"];

pub const MAX_TOKENS: u32 = 12288;
pub const TOP_P: f32 = 0.1;
pub const RETRY_TEMPERATURE: f32 = 0.2;
pub const RETRY_TOP_P: f32 = 0.95;

/// Whether `model` uses the Datalab (Surya / Chandra) HTML layout format.
pub fn is_datalab(model: &str) -> bool {
    model == SURYA_MODEL || model == CHANDRA_MODEL
}

const COMPACT_BLOCK_LABELS: &[&str] = &[
    "Caption",
    "Footnote",
    "Equation-Block",
    "List-Group",
    "Page-Header",
    "Page-Footer",
    "Image",
    "Section-Header",
    "Table",
    "Text",
    "Complex-Block",
    "Code-Block",
    "Form",
    "Table-Of-Contents",
    "Figure",
    "Chemical-Block",
    "Diagram",
    "Bibliography",
    "Blank-Page",
    "Picture",
];

const ATTR_ORDER: &[&str] = &[
    "type",
    "checked",
    "value",
    "colspan",
    "rowspan",
    "data-cs",
    "data-rs",
    "data-kind",
    "display",
    "class",
    "align",
    "style",
    "border",
    "href",
    "alt",
    "text",
];

fn is_void_tag(name: &str) -> bool {
    matches!(name, "br" | "hr" | "img" | "input")
}

fn is_omit_end(name: &str) -> bool {
    matches!(name, "td" | "th" | "tr")
}

fn is_picture_label(label: &str) -> bool {
    matches!(label, "Image" | "Figure" | "Diagram" | "Picture")
}

fn is_left_out_label(label: &str) -> bool {
    matches!(label, "Page-Header" | "Page-Footer" | "Blank-Page")
}

fn grounding_label(label: &str) -> &'static str {
    match label {
        "Section-Header" => "title",
        "Caption" => "caption",
        "Footnote" => "footnote",
        "Equation-Block" => "formula",
        "Table" => "table",
        "Code-Block" => "code",
        _ => "text",
    }
}

/// Strip outer markdown code fences (`^```[a-zA-Z]*\n` ... `\n```\s*$`) and trim.
fn strip_fences(text: &str) -> &str {
    let mut s = text.trim();
    if let Some(after_ticks) = s.strip_prefix("```")
        && let Some(nl) = after_ticks.find('\n')
        && after_ticks[..nl].bytes().all(|b| b.is_ascii_alphabetic())
    {
        s = &after_ticks[nl + 1..];
        if let Some(pos) = s.rfind("\n```") {
            let tail = &s[pos + 4..];
            if tail.trim().is_empty() {
                s = &s[..pos];
            }
        }
    }
    s.trim()
}

fn format_block(label: &str, bbox: [f64; 4], md: Option<&str>) -> String {
    let clamp = |v: f64| -> i64 { v.clamp(0.0, 1000.0).round() as i64 };
    let (x1, y1, x2, y2) = (
        clamp(bbox[0]),
        clamp(bbox[1]),
        clamp(bbox[2]),
        clamp(bbox[3]),
    );
    match md {
        Some(body) => format!("![{label}]({x1},{y1},{x2},{y2}) {body}"),
        None => format!("![{label}]({x1},{y1},{x2},{y2})"),
    }
}

/// Convert Surya 2.5 / Chandra 2 model output into Aster grounding blocks
/// separated by `\n\n`.
pub fn grounded(raw: &str) -> String {
    let mut cleaned = strip_fences(raw).to_string();
    if cleaned.contains("<|") {
        cleaned = decode_compact(&cleaned);
    }
    if cleaned.is_empty() {
        return String::new();
    }

    let mut doc = parse_html_fragment(&cleaned);
    if cleaned.contains("data-kind") {
        convert_merged_cells(&mut doc);
    }

    let mut out = Vec::new();
    for node in doc {
        let Node::Element(mut div) = node else {
            continue;
        };
        if div.name != "div" {
            continue;
        }
        let Some(label) = div.attr("data-label").map(str::to_string) else {
            continue;
        };
        let Some(bbox_str) = div.attr("data-bbox").map(str::to_string) else {
            continue;
        };
        if label.is_empty() || bbox_str.is_empty() {
            continue;
        }
        let Some(bbox) = parse_bbox(&bbox_str) else {
            continue;
        };

        if is_left_out_label(&label) {
            continue;
        }
        if is_picture_label(&label) {
            out.push(format_block("image", bbox, None));
            continue;
        }

        strip_nested_attrs_and_imgs(&mut div.children);
        replace_table_math(&mut div.children, false);

        let md = clean_md(&markdownify_children(&div.children));
        if md.is_empty() {
            continue;
        }
        let g_label = grounding_label(&label);
        let md = if g_label == "title" && !md.starts_with('#') {
            format!("# {md}")
        } else {
            md
        };
        // Already markdown (an algorithm set with maths), so `post` must not fence it.
        let g_label = if g_label == "code" && !md.contains("```") {
            "algorithm"
        } else {
            g_label
        };
        out.push(format_block(g_label, bbox, Some(&md)));
    }
    out.join("\n\n")
}

fn parse_bbox(s: &str) -> Option<[f64; 4]> {
    let mut vals = [0.0; 4];
    let mut count = 0;
    for part in s.split_whitespace() {
        if count >= 4 {
            return None;
        }
        vals[count] = part.parse::<f64>().ok()?;
        count += 1;
    }
    (count == 4).then_some(vals)
}

// ---- Surya 2.5 compact decoder (`surya/inference/compact.py`) ----

fn parse_pipe_coords(s: &str, mut pos: usize) -> Option<([u32; 4], usize)> {
    let mut coords = [0u32; 4];
    for slot in &mut coords {
        let rest = s.get(pos..)?;
        if !rest.starts_with("<|") {
            return None;
        }
        let after = &rest[2..];
        let close = after.find("|>")?;
        let num_str = &after[..close];
        if !(1..=4).contains(&num_str.len()) || !num_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = num_str.parse::<u32>().ok()?;
        pos += 2 + close + 2;
    }
    Some((coords, pos))
}

fn match_compact_header(s: &str, pos: usize) -> Option<(&'static str, [u32; 4], usize)> {
    let rest = s.get(pos..)?;
    if !rest.starts_with("<|") {
        return None;
    }
    let after = &rest[2..];
    let close = after.find("|>")?;
    let raw_label = &after[..close];
    let label = COMPACT_BLOCK_LABELS
        .iter()
        .copied()
        .find(|&l| l == raw_label)?;
    let (coords, end) = parse_pipe_coords(s, pos + 2 + close + 2)?;
    Some((label, coords, end))
}

fn match_compact_box(s: &str, pos: usize) -> Option<([u32; 4], usize)> {
    let rest = s.get(pos..)?;
    let after = rest.strip_prefix("<|box|>")?;
    let consumed = rest.len() - after.len();
    parse_pipe_coords(s, pos + consumed)
}

fn find_tag_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => return Some(i),
            b'<' => return None,
            _ => i += 1,
        }
    }
    None
}

struct ParsedTag<'a> {
    close: bool,
    name: String,
    attrs_raw: &'a str,
    self_close: bool,
    end: usize,
}

fn match_html_tag(s: &str, pos: usize) -> Option<ParsedTag<'_>> {
    let bytes = s.as_bytes();
    if *bytes.get(pos)? != b'<' {
        return None;
    }
    let mut i = pos + 1;
    let close = if bytes.get(i) == Some(&b'/') {
        i += 1;
        true
    } else {
        false
    };
    let name_start = i;
    if !bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    i += 1;
    while bytes
        .get(i)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-')
    {
        i += 1;
    }
    let name = s[name_start..i].to_ascii_lowercase();
    let gt = find_tag_end(s, i)?;
    if !close && i < gt && !bytes[i].is_ascii_whitespace() {
        let between = &s[i..gt];
        if !between.trim().is_empty() && between.trim() != "/" {
            return None;
        }
    }
    if close && !s[i..gt].trim().is_empty() {
        return None;
    }
    let mut end_attrs = gt;
    let mut self_close = false;
    if !close {
        let trimmed = s[i..gt].trim_end();
        if let Some(before_slash) = trimmed.strip_suffix('/') {
            self_close = true;
            end_attrs = i + before_slash.len();
        }
    }
    Some(ParsedTag {
        close,
        name,
        attrs_raw: &s[i..end_attrs],
        self_close,
        end: gt + 1,
    })
}

fn parse_attrs(raw: &str) -> Vec<(String, Option<String>)> {
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        if !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b':') {
            i += 1;
            continue;
        }
        i += 1;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':' | b'.'))
        {
            i += 1;
        }
        let name = raw[name_start..i].to_ascii_lowercase();
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let val = if bytes.get(j) == Some(&b'=') {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if let Some(&q) = bytes.get(j)
                && (q == b'"' || q == b'\'')
            {
                j += 1;
                let v_start = j;
                while j < bytes.len() && bytes[j] != q {
                    j += 1;
                }
                let v = raw[v_start..j].to_string();
                if j < bytes.len() {
                    j += 1;
                }
                i = j;
                Some(v)
            } else {
                let v_start = j;
                while j < bytes.len()
                    && !bytes[j].is_ascii_whitespace()
                    && !matches!(bytes[j], b'"' | b'\'' | b'=' | b'<' | b'>' | b'`')
                {
                    j += 1;
                }
                let v = raw[v_start..j].to_string();
                i = j;
                if v.is_empty() { None } else { Some(v) }
            }
        } else {
            i = j;
            None
        };
        out.push((name, val));
    }
    out
}

fn attr_sort_key(name: &str) -> (usize, &str) {
    match ATTR_ORDER.iter().position(|&k| k == name) {
        Some(idx) => (idx, ""),
        None => (ATTR_ORDER.len(), name),
    }
}

fn canonical_tag(close: bool, name: &str, attrs_raw: &str, self_close: bool) -> String {
    if close {
        return format!("</{name}>");
    }
    let mut attrs = parse_attrs(attrs_raw);
    attrs.sort_by(|a, b| attr_sort_key(&a.0).cmp(&attr_sort_key(&b.0)));
    let mut out = String::with_capacity(name.len() + attrs_raw.len() + 4);
    out.push('<');
    out.push_str(name);
    for (k, v) in attrs {
        out.push(' ');
        if k == "checked" {
            out.push_str(&k);
        } else {
            let val = v.unwrap_or_default().replace('"', "&quot;");
            let _ = write!(out, "{k}=\"{val}\"");
        }
    }
    if is_void_tag(name) || self_close {
        out.push_str("/>");
    } else {
        out.push('>');
    }
    out
}

fn decode_compact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut stack: Vec<String> = Vec::new();
    let mut in_block = false;
    let mut pending_box: Option<String> = None;
    let mut pos = 0;

    let close_cells = |stack: &mut Vec<String>, out: &mut String, upto: &[&str]| {
        while let Some(top) = stack.last() {
            if is_omit_end(top) && !upto.contains(&top.as_str()) {
                let tag = stack.pop().unwrap();
                let _ = write!(out, "</{tag}>");
            } else {
                break;
            }
        }
    };

    let close_block = |stack: &mut Vec<String>, out: &mut String, in_block: &mut bool| {
        if *in_block {
            close_cells(stack, out, &[]);
            while let Some(top) = stack.last() {
                if is_omit_end(top) {
                    let tag = stack.pop().unwrap();
                    let _ = write!(out, "</{tag}>");
                } else {
                    break;
                }
            }
            if stack.last().is_some_and(|t| t == "div") {
                stack.pop();
            }
            out.push_str("</div>");
            *in_block = false;
        }
    };

    while let Some(rel) = text[pos..].find('<') {
        let lt = pos + rel;
        if lt > pos {
            out.push_str(&text[pos..lt]);
        }

        if let Some((coords, end)) = match_compact_box(text, lt) {
            pending_box = Some(format!(
                "{} {} {} {}",
                coords[0], coords[1], coords[2], coords[3]
            ));
            pos = end;
            continue;
        }

        if let Some((label, coords, end)) = match_compact_header(text, lt) {
            pending_box = None;
            close_block(&mut stack, &mut out, &mut in_block);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            let _ = write!(
                out,
                "<div data-bbox=\"{} {} {} {}\" data-label=\"{}\">",
                coords[0], coords[1], coords[2], coords[3], label
            );
            stack.clear();
            stack.push("div".to_string());
            in_block = true;
            pos = end;
            continue;
        }

        if let Some(tag) = match_html_tag(text, lt) {
            let raw_tag = &text[lt..tag.end];
            let rendered = if let Some(b) = pending_box.take().filter(|_| !tag.close) {
                let combined = format!("{} data-bbox=\"{b}\"", tag.attrs_raw);
                canonical_tag(false, &tag.name, &combined, tag.self_close)
            } else {
                raw_tag.to_string()
            };

            if !tag.close {
                if tag.name == "td" || tag.name == "th" {
                    if let Some(top) = stack.pop_if(|t| t == "td" || t == "th") {
                        let _ = write!(out, "</{top}>");
                    }
                } else if tag.name == "tr" {
                    close_cells(&mut stack, &mut out, &["table", "thead", "tbody"]);
                } else if tag.name == "thead" || tag.name == "tbody" {
                    close_cells(&mut stack, &mut out, &["table"]);
                }
                out.push_str(&rendered);
                if !is_void_tag(&tag.name) && !tag.self_close {
                    stack.push(tag.name);
                }
                pos = tag.end;
                continue;
            }

            if matches!(tag.name.as_str(), "table" | "thead" | "tbody") {
                let upto: &[&str] = if tag.name != "table" {
                    &["table", "thead", "tbody"]
                } else {
                    &["table"]
                };
                close_cells(&mut stack, &mut out, upto);
            }
            if tag.name == "div" && in_block && stack.len() == 1 && stack[0] == "div" {
                close_block(&mut stack, &mut out, &mut in_block);
                pos = tag.end;
                continue;
            }
            if stack.iter().any(|t| t == &tag.name) {
                while let Some(top) = stack.pop() {
                    if top == tag.name {
                        break;
                    }
                    if is_omit_end(&top) {
                        let _ = write!(out, "</{top}>");
                    }
                }
            }
            out.push_str(&rendered);
            pos = tag.end;
            continue;
        }

        // Literal '<' that wasn't a recognized token/tag.
        out.push('<');
        pos = lt + 1;
    }

    if pos < text.len() {
        out.push_str(&text[pos..]);
    }
    close_block(&mut stack, &mut out, &mut in_block);
    out
}

// ---- Lightweight HTML DOM parser ----

#[derive(Debug, Clone)]
enum Node {
    Element(Element),
    Text(String),
}

#[derive(Debug, Clone)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn set_attr(&mut self, name: &str, value: String) {
        if let Some((_, existing)) = self.attrs.iter_mut().find(|(k, _)| k == name) {
            *existing = value;
        } else {
            self.attrs.push((name.to_string(), value));
        }
    }

    fn remove_attr(&mut self, name: &str) {
        self.attrs.retain(|(k, _)| k != name);
    }
}

fn is_html_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    while let Some(rel) = s[pos..].find('&') {
        let amp = pos + rel;
        out.push_str(&s[pos..amp]);
        if let Some(semi_rel) = s[amp + 1..].find(';') {
            let entity = &s[amp + 1..amp + 1 + semi_rel];
            if let Some(ch) = decode_entity(entity) {
                out.push(ch);
                pos = amp + 1 + semi_rel + 1;
                continue;
            }
        }
        out.push('&');
        pos = amp + 1;
    }
    out.push_str(&s[pos..]);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{00A0}'),
        _ => {
            let num = entity.strip_prefix('#')?;
            let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                num.parse::<u32>().ok()?
            };
            char::from_u32(code)
        }
    }
}

fn push_text(nodes: &mut Vec<Node>, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(Node::Text(prev)) = nodes.last_mut() {
        prev.push_str(&text);
    } else {
        nodes.push(Node::Text(text));
    }
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let n = needle.len();
    if haystack.len() < n {
        return None;
    }
    for (idx, _) in haystack.char_indices() {
        if let Some(slice) = haystack.get(idx..idx + n)
            && slice.eq_ignore_ascii_case(needle)
        {
            return Some(idx);
        }
    }
    None
}

fn parse_html_fragment(html: &str) -> Vec<Node> {
    let mut stack: Vec<Element> = vec![Element {
        name: String::new(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut pos = 0;

    let close_top = |stack: &mut Vec<Element>| {
        if stack.len() > 1 {
            let elem = stack.pop().unwrap();
            stack.last_mut().unwrap().children.push(Node::Element(elem));
        }
    };

    let close_until = |stack: &mut Vec<Element>, target: &str| {
        if let Some(idx) = stack.iter().rposition(|e| e.name == target)
            && idx > 0
        {
            while stack.len() > idx {
                let elem = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(Node::Element(elem));
            }
        }
    };

    while let Some(rel) = html[pos..].find('<') {
        let lt = pos + rel;
        if lt > pos {
            push_text(
                &mut stack.last_mut().unwrap().children,
                decode_entities(&html[pos..lt]),
            );
        }

        // Skip HTML comments
        if html[lt..].starts_with("<!--") {
            if let Some(end_rel) = html[lt + 4..].find("-->") {
                pos = lt + 4 + end_rel + 3;
            } else {
                pos = html.len();
            }
            continue;
        }

        if let Some(tag) = match_html_tag(html, lt) {
            if !tag.close {
                // Implicitly close sibling table/list items as BeautifulSoup's html.parser does.
                match tag.name.as_str() {
                    "td" | "th" => {
                        if matches!(stack.last().map(|e| e.name.as_str()), Some("td" | "th")) {
                            close_top(&mut stack);
                        }
                    }
                    "tr" => {
                        while matches!(
                            stack.last().map(|e| e.name.as_str()),
                            Some("td" | "th" | "tr")
                        ) {
                            close_top(&mut stack);
                        }
                    }
                    "li" if stack.last().is_some_and(|e| e.name == "li") => {
                        close_top(&mut stack);
                    }
                    _ => {}
                }

                let attrs = parse_attrs(tag.attrs_raw)
                    .into_iter()
                    .map(|(k, v)| {
                        let decoded = v.map(|s| decode_entities(&s)).unwrap_or_default();
                        (k, decoded)
                    })
                    .collect();

                if tag.name == "math" && !tag.self_close {
                    // Math tags may contain bare `<` / `>` (e.g. `x < y`), so read until `</math>`.
                    let body_start = tag.end;
                    let (body_end, next_pos) =
                        if let Some(rel_end) = find_ci(&html[body_start..], "</math>") {
                            (body_start + rel_end, body_start + rel_end + "</math>".len())
                        } else {
                            (html.len(), html.len())
                        };
                    let math_text = decode_entities(&html[body_start..body_end]);
                    let mut elem = Element {
                        name: tag.name,
                        attrs,
                        children: Vec::new(),
                    };
                    if !math_text.is_empty() {
                        elem.children.push(Node::Text(math_text));
                    }
                    stack.last_mut().unwrap().children.push(Node::Element(elem));
                    pos = next_pos;
                    continue;
                }

                let elem = Element {
                    name: tag.name.clone(),
                    attrs,
                    children: Vec::new(),
                };
                if tag.self_close || is_html_void(&tag.name) {
                    stack.last_mut().unwrap().children.push(Node::Element(elem));
                } else {
                    stack.push(elem);
                }
            } else {
                close_until(&mut stack, &tag.name);
            }
            pos = tag.end;
            continue;
        }

        push_text(&mut stack.last_mut().unwrap().children, "<".to_string());
        pos = lt + 1;
    }

    if pos < html.len() {
        push_text(
            &mut stack.last_mut().unwrap().children,
            decode_entities(&html[pos..]),
        );
    }

    while stack.len() > 1 {
        close_top(&mut stack);
    }
    stack.pop().unwrap().children
}

// ---- Merged cells (`surya/inference/merged_cells.py`) ----

fn convert_merged_cells(nodes: &mut [Node]) {
    for node in nodes {
        let Node::Element(el) = node else {
            continue;
        };
        if el.name == "table" {
            convert_table_merged_cells(el);
        } else {
            convert_merged_cells(&mut el.children);
        }
    }
}

fn collect_rows<'a>(node: &'a Element, out: &mut Vec<&'a Element>) {
    for child in &node.children {
        if let Node::Element(el) = child {
            if el.name == "tr" {
                out.push(el);
            } else if el.name != "table" {
                collect_rows(el, out);
            }
        }
    }
}

fn convert_table_merged_cells(table: &mut Element) {
    // Recursively process any nested tables inside cells first.
    for child in &mut table.children {
        if let Node::Element(el) = child {
            convert_merged_cells(&mut el.children);
        }
    }

    // Collect row paths so we can inspect the grid and then mutate cells.
    let mut row_refs = Vec::new();
    collect_rows(table, &mut row_refs);
    if row_refs.is_empty() {
        return;
    }
    let num_rows = row_refs.len();
    let max_cols = row_refs
        .iter()
        .map(|tr| {
            tr.children
                .iter()
                .filter(|c| matches!(c, Node::Element(e) if e.name == "td" || e.name == "th"))
                .count()
        })
        .max()
        .unwrap_or(0);
    if max_cols == 0 {
        return;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CellKind {
        Normal,
        Parent,
        Ghost,
    }

    let mut kinds: Vec<Vec<Option<CellKind>>> = vec![vec![None; max_cols]; num_rows];
    for (r_idx, tr) in row_refs.iter().enumerate() {
        let mut c_idx = 0;
        for child in &tr.children {
            if let Node::Element(cell) = child
                && (cell.name == "td" || cell.name == "th")
            {
                if c_idx < max_cols {
                    kinds[r_idx][c_idx] = Some(match cell.attr("data-kind") {
                        Some("parent") => CellKind::Parent,
                        Some("ghost") => CellKind::Ghost,
                        _ => CellKind::Normal,
                    });
                }
                c_idx += 1;
            }
        }
    }

    let mut processed = vec![vec![false; max_cols]; num_rows];
    let mut spans: Vec<Vec<(usize, usize)>> = vec![vec![(1, 1); max_cols]; num_rows];

    for r_idx in 0..num_rows {
        for c_idx in 0..max_cols {
            if processed[r_idx][c_idx] {
                continue;
            }
            let Some(kind) = kinds[r_idx][c_idx] else {
                continue;
            };
            if kind != CellKind::Parent {
                processed[r_idx][c_idx] = true;
                continue;
            }

            let mut colspan = 1;
            let mut c = c_idx + 1;
            while c < max_cols && kinds[r_idx][c] == Some(CellKind::Ghost) {
                colspan += 1;
                c += 1;
            }

            let mut rowspan = 1;
            let mut r = r_idx + 1;
            while r < num_rows {
                let all_ghosts =
                    (0..colspan).all(|dc| kinds[r][c_idx + dc] == Some(CellKind::Ghost));
                if all_ghosts {
                    rowspan += 1;
                    r += 1;
                } else {
                    break;
                }
            }

            spans[r_idx][c_idx] = (colspan, rowspan);
            for dr in 0..rowspan {
                for dc in 0..colspan {
                    if r_idx + dr < num_rows && c_idx + dc < max_cols {
                        processed[r_idx + dr][c_idx + dc] = true;
                    }
                }
            }
        }
    }

    let mut r_idx = 0;
    apply_table_cell_updates(&mut table.children, &mut r_idx, &spans);
}

fn apply_table_cell_updates(nodes: &mut [Node], r_idx: &mut usize, spans: &[Vec<(usize, usize)>]) {
    for node in nodes {
        let Node::Element(el) = node else {
            continue;
        };
        if el.name == "tr" {
            let row = *r_idx;
            *r_idx += 1;
            let mut c_idx = 0;
            let mut kept = Vec::with_capacity(el.children.len());
            for child in std::mem::take(&mut el.children) {
                match child {
                    Node::Element(mut cell) if cell.name == "td" || cell.name == "th" => {
                        let col = c_idx;
                        c_idx += 1;
                        if cell.attr("data-kind") == Some("ghost") {
                            continue;
                        }
                        if cell.attr("data-kind") == Some("parent")
                            && let Some(&(cs, rs)) = spans.get(row).and_then(|r| r.get(col))
                        {
                            if cs > 1 {
                                cell.set_attr("colspan", cs.to_string());
                            }
                            if rs > 1 {
                                cell.set_attr("rowspan", rs.to_string());
                            }
                            cell.remove_attr("data-cs");
                            cell.remove_attr("data-rs");
                            cell.remove_attr("data-kind");
                        }
                        kept.push(Node::Element(cell));
                    }
                    other => kept.push(other),
                }
            }
            el.children = kept;
        } else if el.name != "table" {
            apply_table_cell_updates(&mut el.children, r_idx, spans);
        }
    }
}

// ---- `datalab_server.grounded` DOM transforms ----

fn strip_nested_attrs_and_imgs(nodes: &mut Vec<Node>) {
    let mut kept = Vec::with_capacity(nodes.len());
    for node in std::mem::take(nodes) {
        match node {
            Node::Element(mut el) => {
                if el.name == "img" {
                    continue;
                }
                el.remove_attr("data-bbox");
                el.remove_attr("data-label");
                strip_nested_attrs_and_imgs(&mut el.children);
                kept.push(Node::Element(el));
            }
            other => kept.push(other),
        }
    }
    *nodes = kept;
}

fn node_text(node: &Node, out: &mut String) {
    match node {
        Node::Text(t) => out.push_str(t),
        Node::Element(el) => {
            for child in &el.children {
                node_text(child, out);
            }
        }
    }
}

fn replace_table_math(nodes: &mut [Node], in_table: bool) {
    for node in nodes {
        let Node::Element(el) = node else {
            continue;
        };
        if in_table && el.name == "math" {
            let mut text = String::new();
            for c in &el.children {
                node_text(c, &mut text);
            }
            *node = Node::Text(format!("${}$", text.trim()));
        } else {
            let now_in_table = in_table || el.name == "table";
            replace_table_math(&mut el.children, now_in_table);
        }
    }
}

fn serialize_html(node: &Node, out: &mut String) {
    match node {
        Node::Text(t) => {
            for ch in t.chars() {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    _ => out.push(ch),
                }
            }
        }
        Node::Element(el) => {
            out.push('<');
            out.push_str(&el.name);
            for (k, v) in &el.attrs {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                for ch in v.chars() {
                    match ch {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        '"' => out.push_str("&quot;"),
                        _ => out.push(ch),
                    }
                }
                out.push('"');
            }
            if is_html_void(&el.name) {
                out.push_str("/>");
            } else {
                out.push('>');
                for child in &el.children {
                    serialize_html(child, out);
                }
                let _ = write!(out, "</{}>", el.name);
            }
        }
    }
}

// ---- `chandra.output.Markdownify` ----

fn heading_level(name: &str) -> Option<usize> {
    let rest = name.strip_prefix('h')?;
    if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
        rest.parse::<usize>().ok()
    } else {
        None
    }
}

fn is_block_tag_name(name: &str) -> bool {
    if heading_level(name).is_some() {
        return true;
    }
    matches!(
        name,
        "p" | "blockquote"
            | "article"
            | "div"
            | "section"
            | "ol"
            | "ul"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
    )
}

fn should_remove_ws_outside(node: Option<&Node>) -> bool {
    match node {
        Some(Node::Element(el)) => is_block_tag_name(&el.name) || el.name == "pre",
        _ => false,
    }
}

fn is_block_content(node: &Node) -> bool {
    match node {
        Node::Element(_) => true,
        Node::Text(t) => !t.trim().is_empty(),
    }
}

fn chomp(text: &str) -> (&'static str, &'static str, &str) {
    let prefix = if text.starts_with(' ') { " " } else { "" };
    let suffix = if text.ends_with(' ') { " " } else { "" };
    (prefix, suffix, text.trim())
}

fn escape_md_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '*' => out.push_str(r"\*"),
            '_' => out.push_str(r"\_"),
            '$' => out.push_str(r"\$"),
            _ => out.push(ch),
        }
    }
    out
}

fn normalize_newlines_and_spaces(s: &str) -> String {
    // Equivalent to:
    //   text = re.sub(r'[\t \r\n]*[\r\n][\t \r\n]*', '\n', text)
    //   text = re.sub(r'[\t ]+', ' ', text)
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], '\t' | ' ' | '\r' | '\n') {
            let mut has_nl = false;
            while i < chars.len() && matches!(chars[i], '\t' | ' ' | '\r' | '\n') {
                if chars[i] == '\r' || chars[i] == '\n' {
                    has_nl = true;
                }
                i += 1;
            }
            out.push(if has_nl { '\n' } else { ' ' });
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Context<'a> {
    in_pre: bool,
    in_noformat: bool,
    in_inline: bool,
    in_li: bool,
    ul_depth: usize,
    parent_name: Option<&'a str>,
    li_index: usize,
    ol_start: Option<usize>,
    next_block_sibling_non_list: bool,
    /// How the items of the list around it are numbered in their own text.
    label: Label,
}

fn markdownify_children(children: &[Node]) -> String {
    let ctx = Context {
        in_pre: false,
        in_noformat: false,
        in_inline: false,
        in_li: false,
        ul_depth: 0,
        parent_name: None,
        li_index: 0,
        ol_start: None,
        next_block_sibling_non_list: false,
        label: Label::None,
    };
    let s = process_children(children, false, ctx);
    s.trim_matches('\n').to_string()
}

fn process_children(children: &[Node], remove_ws_inside: bool, ctx: Context<'_>) -> String {
    let mut kept_indices = Vec::with_capacity(children.len());
    for (idx, child) in children.iter().enumerate() {
        if let Node::Text(t) = child
            && t.trim().is_empty()
        {
            let prev = idx.checked_sub(1).and_then(|i| children.get(i));
            let next = children.get(idx + 1);
            if (remove_ws_inside && (prev.is_none() || next.is_none()))
                || should_remove_ws_outside(prev)
                || should_remove_ws_outside(next)
            {
                continue;
            }
        }
        kept_indices.push(idx);
    }

    let mut li_counter = 0usize;
    let mut parts = Vec::new();
    for idx in kept_indices {
        let child = &children[idx];
        let prev = idx.checked_sub(1).and_then(|i| children.get(i));
        let next = children.get(idx + 1);
        let rendered = match child {
            Node::Text(t) => process_text_node(t, prev, next, remove_ws_inside, ctx),
            Node::Element(el) => {
                let li_index = if el.name == "li" {
                    let cur = li_counter;
                    li_counter += 1;
                    cur
                } else {
                    0
                };
                let next_block = children[idx + 1..]
                    .iter()
                    .find(|n| is_block_content(n))
                    .is_some_and(
                        |n| !matches!(n, Node::Element(e) if e.name == "ul" || e.name == "ol"),
                    );
                let child_ctx = Context {
                    li_index,
                    next_block_sibling_non_list: next_block,
                    ..ctx
                };
                process_element(el, child_ctx)
            }
        };
        if !rendered.is_empty() {
            parts.push(rendered);
        }
    }

    if ctx.in_pre {
        return parts.concat();
    }

    // Collapse newlines at child element boundaries (max 2).
    let mut out = String::new();
    let mut trailing_nl = 0usize;
    for part in parts {
        let lead_nl = part.bytes().take_while(|&b| b == b'\n').count();
        let rest = &part[lead_nl..];
        let trail_nl = rest.bytes().rev().take_while(|&b| b == b'\n').count();
        let body = &rest[..rest.len() - trail_nl];

        let joined_nl = if !out.is_empty() && lead_nl > 0 {
            trailing_nl.max(lead_nl).min(2)
        } else {
            trailing_nl + lead_nl
        };
        for _ in 0..joined_nl {
            out.push('\n');
        }
        out.push_str(body);
        trailing_nl = trail_nl;
    }
    for _ in 0..trailing_nl {
        out.push('\n');
    }
    out
}

fn process_text_node(
    raw: &str,
    prev: Option<&Node>,
    next: Option<&Node>,
    remove_ws_inside: bool,
    ctx: Context<'_>,
) -> String {
    let mut text = if ctx.in_pre {
        raw.to_string()
    } else {
        normalize_newlines_and_spaces(raw)
    };
    if !ctx.in_noformat {
        text = escape_md_text(&text);
    }
    if should_remove_ws_outside(prev) || (remove_ws_inside && prev.is_none()) {
        text = text.trim_start_matches([' ', '\t', '\r', '\n']).to_string();
    }
    if should_remove_ws_outside(next) || (remove_ws_inside && next.is_none()) {
        text = text.trim_end().to_string();
    }
    if ctx.parent_name == Some("li")
        && (next.is_none()
            || matches!(next, Some(Node::Element(e)) if e.name == "ul" || e.name == "ol"))
    {
        text = text.trim_end().to_string();
    }
    text
}

fn process_element(el: &Element, ctx: Context<'_>) -> String {
    let name = el.name.as_str();
    if name == "table" {
        let mut s = String::from("\n\n");
        serialize_html(&Node::Element(el.clone()), &mut s);
        s.push_str("\n\n");
        return s;
    }
    if name == "math" {
        let mut raw = String::new();
        for c in &el.children {
            node_text(c, &mut raw);
        }
        let body = raw.trim();
        return if el.attr("display") == Some("block") {
            format!("\n$${body}$$\n")
        } else if ctx.in_pre {
            format!("${body}$")
        } else {
            format!(" ${body}$ ")
        };
    }
    if matches!(name, "script" | "style") {
        return String::new();
    }

    let remove_ws_inside = is_block_tag_name(name);
    let ol_start = if name == "ol" {
        el.attr("start")
            .and_then(|s| s.parse::<usize>().ok())
            .or(Some(1))
    } else {
        None
    };

    let child_ctx = Context {
        in_pre: ctx.in_pre || name == "pre",
        in_noformat: ctx.in_noformat || matches!(name, "pre" | "code" | "kbd" | "samp"),
        in_inline: ctx.in_inline || heading_level(name).is_some() || matches!(name, "td" | "th"),
        in_li: ctx.in_li || name == "li",
        ul_depth: ctx.ul_depth + usize::from(name == "ul"),
        parent_name: Some(name),
        li_index: 0,
        ol_start,
        next_block_sibling_non_list: false,
        label: if matches!(name, "ul" | "ol") {
            list_label(el)
        } else {
            Label::None
        },
    };
    if child_ctx.label == Label::Step && !ctx.in_inline {
        let mut steps = Steps::default();
        steps.list(el, 0, child_ctx);
        return steps.markdown();
    }
    if name == "pre" && !ctx.in_inline && is_algorithm(el) {
        return pre_steps(el, child_ctx).markdown();
    }

    let text = process_children(&el.children, remove_ws_inside, child_ctx);

    if let Some(level) = heading_level(name) {
        if ctx.in_inline {
            return text;
        }
        let level = level.clamp(1, 6);
        let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        return format!("\n\n{} {}\n\n", "#".repeat(level), collapsed);
    }

    match name {
        "p" => {
            if ctx.in_inline {
                return format!(" {} ", text.trim_matches([' ', '\t', '\r', '\n']));
            }
            let trimmed = text.trim_matches([' ', '\t', '\r', '\n']);
            if trimmed.is_empty() {
                String::new()
            } else {
                format!("\n\n{trimmed}\n\n")
            }
        }
        "div" | "article" | "section" | "dl" => {
            if ctx.in_inline {
                return format!(" {} ", text.trim());
            }
            let trimmed = text.trim();
            if trimmed.is_empty() {
                String::new()
            } else {
                format!("\n\n{trimmed}\n\n")
            }
        }
        "br" => {
            if ctx.in_inline {
                " ".to_string()
            } else {
                "  \n".to_string()
            }
        }
        "hr" => "\n\n---\n\n".to_string(),
        "b" | "strong" => wrap_inline("**", "**", &text, ctx.in_noformat),
        "i" | "em" => wrap_inline("*", "*", &text, ctx.in_noformat),
        "del" | "s" => wrap_inline("~~", "~~", &text, ctx.in_noformat),
        "sub" => wrap_inline("<sub>", "</sub>", &text, ctx.in_noformat),
        "sup" => wrap_inline("<sup>", "</sup>", &text, ctx.in_noformat),
        "code" | "kbd" | "samp" => {
            if ctx.in_pre {
                text
            } else {
                wrap_inline("`", "`", &text, ctx.in_noformat)
            }
        }
        "pre" => {
            if text.is_empty() {
                String::new()
            } else {
                format!("\n\n```\n{text}\n```\n\n")
            }
        }
        "blockquote" => {
            let trimmed = text.trim_matches([' ', '\t', '\r', '\n']);
            if ctx.in_inline {
                return format!(" {trimmed} ");
            }
            if trimmed.is_empty() {
                return "\n".to_string();
            }
            let quoted: Vec<String> = trimmed
                .split('\n')
                .map(|line| {
                    if line.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {line}")
                    }
                })
                .collect();
            format!("\n{}\n\n", quoted.join("\n"))
        }
        "a" => convert_a(el, &text, ctx.in_noformat),
        "ul" | "ol" => {
            if ctx.in_li {
                format!("\n{}", text.trim_end())
            } else if ctx.next_block_sibling_non_list {
                format!("\n\n{text}\n")
            } else {
                format!("\n\n{text}")
            }
        }
        "li" => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return "\n".to_string();
            }
            // An item that has its number in its text doesn't get another one.
            let bullet = match ctx.label {
                Label::Number => String::new(),
                Label::None if ctx.parent_name == Some("ol") => {
                    format!("{}. ", ctx.ol_start.unwrap_or(1) + ctx.li_index)
                }
                _ => "- ".to_string(),
            };
            let indent = " ".repeat(if ctx.label == Label::Number {
                trimmed.find(' ').unwrap_or(1) + 1
            } else {
                bullet.len()
            });
            let lines: Vec<String> = trimmed
                .split('\n')
                .enumerate()
                .map(|(i, line)| {
                    if i == 0 {
                        format!("{bullet}{line}")
                    } else if line.is_empty() {
                        String::new()
                    } else {
                        format!("{indent}{line}")
                    }
                })
                .collect();
            format!("{}\n", lines.join("\n"))
        }
        "img" => {
            let alt = el.attr("alt").unwrap_or("");
            let src = el.attr("src").unwrap_or("");
            if ctx.in_inline {
                alt.to_string()
            } else {
                format!("![{alt}]({src})")
            }
        }
        "dt" => {
            let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if ctx.in_inline {
                format!(" {collapsed} ")
            } else if collapsed.is_empty() {
                "\n".to_string()
            } else {
                format!("\n\n{collapsed}\n")
            }
        }
        "dd" => {
            let trimmed = text.trim();
            if ctx.in_inline {
                format!(" {trimmed} ")
            } else if trimmed.is_empty() {
                "\n".to_string()
            } else {
                let lines: Vec<String> = trimmed
                    .split('\n')
                    .enumerate()
                    .map(|(i, line)| {
                        if i == 0 {
                            format!(":   {line}")
                        } else if line.is_empty() {
                            String::new()
                        } else {
                            format!("    {line}")
                        }
                    })
                    .collect();
                format!("{}\n", lines.join("\n"))
            }
        }
        _ => text,
    }
}

// ---- numbered lists and algorithms ----

/// The number the items of a list have in their own text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Label {
    /// Not every item has one.
    None,
    /// `1.` or `1)`: markdown's own numbers.
    Number,
    /// `1:`, the lines of an algorithm.
    Step,
    /// `(1)`, `(iv)` or `[1]`.
    Bracket,
}

fn label_of(text: &str) -> Label {
    let text = text.trim_start();
    let (first, rest) = text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()));
    let within = |open: char, close: char| {
        first
            .strip_prefix(open)
            .and_then(|f| f.strip_suffix(close))
            .is_some_and(|f| {
                (1..=5).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_alphanumeric())
            })
    };
    if step_number(text).is_some() {
        Label::Step
    } else if first
        .strip_suffix(['.', ')'])
        .is_some_and(|n| (1..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
        && !rest.trim().is_empty()
    {
        Label::Number
    } else if within('(', ')') || within('[', ']') {
        Label::Bracket
    } else {
        Label::None
    }
}

/// `12:` at the start of an algorithm's line: its length.
fn step_number(line: &str) -> Option<usize> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let after = line[digits..].strip_prefix(':')?;
    ((1..=3).contains(&digits) && after.chars().next().is_none_or(char::is_whitespace))
        .then_some(digits + 1)
}

fn list_label(list: &Element) -> Label {
    let mut labels = list.children.iter().filter_map(|n| match n {
        Node::Element(li) if li.name == "li" => {
            let mut text = String::new();
            for c in &li.children {
                node_text(c, &mut text);
            }
            (!text.trim().is_empty()).then(|| label_of(&text))
        }
        _ => None,
    });
    let first = labels.next().unwrap_or(Label::None);
    if labels.all(|l| l == first) {
        first
    } else {
        Label::None
    }
}

/// Whether preformatted text is an algorithm set with maths rather than code:
/// a code block would show its maths as LaTeX. Programs can have maths symbols
/// too (Lean, say), but their lines aren't numbered `1:`.
fn is_algorithm(pre: &Element) -> bool {
    fn mark(nodes: &[Node], out: &mut String) {
        for node in nodes {
            match node {
                Node::Element(el) if el.name == "math" => out.push('\u{0}'),
                Node::Element(el) if el.name == "br" => out.push('\n'),
                Node::Element(el) => mark(&el.children, out),
                Node::Text(t) => out.push_str(t),
            }
        }
    }
    let mut text = String::new();
    mark(&pre.children, &mut text);
    let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    let maths = text.lines().filter(|l| l.contains('\u{0}')).count();
    let steps = text
        .lines()
        .filter(|l| step_number(l.trim_start()).is_some())
        .count();
    maths * 4 >= lines && steps * 2 > lines
}

/// An algorithm's lines: a paragraph of them, each ending in a hard break and
/// indented with no-break spaces, which markdown keeps.
#[derive(Default)]
struct Steps {
    out: String,
    /// The indent of the last line.
    indent: usize,
}

impl Steps {
    /// One line, whose own indent is `indent`.
    fn line(&mut self, number: &str, indent: usize, text: &str) {
        let text = text.trim();
        if text.is_empty() && number.is_empty() {
            return;
        }
        if text.starts_with("$$") && text.ends_with("$$") && number.is_empty() {
            self.out.push_str("\n\n");
            self.out.push_str(text);
            self.out.push_str("\n\n");
            return;
        }
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push_str("  \n");
        }
        self.out.push_str(number);
        if !number.is_empty() {
            self.out.push(' ');
        }
        // Twice: a space is narrow in a text font.
        self.out.extend(std::iter::repeat_n('\u{a0}', indent * 2));
        // Without a number a line could start a list, a quote or a heading.
        if number.is_empty() && indent == 0 && starts_a_block(text) {
            self.out.push('\\');
        }
        self.out.push_str(text);
        self.indent = indent;
    }

    /// A list of `1:` lines, `depth` in, and the lists inside its items.
    fn list(&mut self, list: &Element, depth: usize, ctx: Context<'_>) {
        for node in &list.children {
            let Node::Element(li) = node else { continue };
            let ctx = Context {
                in_li: true,
                parent_name: Some("li"),
                ..ctx
            };
            let mut rest = &li.children[..];
            let mut first = true;
            while !rest.is_empty() {
                let nested =
                    |n: &Node| matches!(n, Node::Element(e) if e.name == "ul" || e.name == "ol");
                let at = rest.iter().position(nested).unwrap_or(rest.len());
                for line in process_children(&rest[..at], true, ctx).split('\n') {
                    let line = line.trim_matches([' ', '\t']);
                    let number = step_number(line).unwrap_or(0);
                    let (number, text) = line.split_at(number);
                    let own = text
                        .chars()
                        .take_while(|c| c.is_whitespace())
                        .filter(|&c| c == '\u{a0}')
                        .count();
                    if text.trim().is_empty() && number.is_empty() {
                        continue;
                    }
                    // A line that carries on goes under the text it is part of.
                    let base = if first || !number.is_empty() {
                        depth
                    } else {
                        self.indent.max(depth) + 2
                    };
                    let keep = self.indent;
                    self.line(number, if own > 0 { own } else { base }, text);
                    if !first && number.is_empty() {
                        self.indent = keep;
                    }
                    first = false;
                }
                if let Some(Node::Element(inner)) = rest.get(at) {
                    let indent = self.indent;
                    self.list(inner, indent + 2, ctx);
                    self.indent = indent;
                }
                rest = rest.get(at + 1..).unwrap_or_default();
            }
        }
    }

    fn markdown(&self) -> String {
        format!("\n\n{}\n\n", self.out.trim_matches('\n'))
    }
}

fn starts_a_block(text: &str) -> bool {
    text.starts_with(['#', '>']) || ["- ", "+ "].iter().any(|b| text.starts_with(b))
}

/// The lines of preformatted text that is an algorithm (`is_algorithm`).
fn pre_steps(pre: &Element, ctx: Context<'_>) -> Steps {
    let ctx = Context {
        in_noformat: false,
        ..ctx
    };
    let text = process_children(&pre.children, false, ctx);
    let lines: Vec<(&str, usize, &str)> = text
        .lines()
        .map(|line| {
            let line = if step_number(line.trim_start()).is_some() {
                line.trim_start()
            } else {
                line
            };
            let (number, rest) = line.split_at(step_number(line).unwrap_or(0));
            let text = rest.trim();
            let mut indent = rest.chars().take_while(|c| c.is_whitespace()).count();
            // One space parts it from the number.
            indent = indent.saturating_sub(usize::from(!number.is_empty()));
            (number, indent, text)
        })
        .collect();
    // From line 10 on the number is a digit longer, and some algorithms take
    // that digit out of the indent.
    let unit = lines
        .iter()
        .filter(|(number, ..)| number.len() == 2)
        .fold(0, |unit, &(_, indent, _)| gcd(unit, indent));
    let mut steps = Steps::default();
    for (number, indent, text) in lines {
        let short = number.len() > 2 && unit > 1 && indent % unit != 0;
        let indent = if short && (indent + 1) % unit == 0 {
            indent + 1
        } else {
            indent
        };
        steps.line(number, indent, text);
    }
    steps
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn wrap_inline(open: &str, close: &str, text: &str, in_noformat: bool) -> String {
    if in_noformat {
        return text.to_string();
    }
    let (prefix, suffix, inner) = chomp(text);
    if inner.is_empty() {
        return String::new();
    }
    format!("{prefix}{open}{inner}{close}{suffix}")
}

fn convert_a(el: &Element, text: &str, in_noformat: bool) -> String {
    if in_noformat {
        return text.to_string();
    }
    let escaped = escape_brackets_and_parens(text);
    let (prefix, suffix, inner) = chomp(&escaped);
    if inner.is_empty() {
        return String::new();
    }
    let Some(href) = el.attr("href").filter(|h| !h.is_empty()) else {
        return inner.to_string();
    };
    let title = el.attr("title").filter(|t| !t.is_empty());
    if inner.replace(r"\_", "_") == href && title.is_none() {
        return format!("<{href}>");
    }
    match title {
        Some(t) => format!(
            "{prefix}[{inner}]({href} \"{}\"){suffix}",
            t.replace('"', r#"\""#)
        ),
        None => format!("{prefix}[{inner}]({href}){suffix}"),
    }
}

fn escape_brackets_and_parens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '[' | ']' | '(' | ')') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Clean up spaces that `Markdownify` puts around inline `$...$` math and
/// collapse multi-space runs between non-whitespace characters.
fn clean_md(md: &str) -> String {
    // Code keeps its spaces, which can be its indents.
    let mut out = String::with_capacity(md.len());
    for (i, part) in md.trim().split("```").enumerate() {
        if i > 0 {
            out.push_str("```");
        }
        if i % 2 == 0 {
            out.push_str(&clean_text(part));
        } else {
            out.push_str(part);
        }
    }
    out
}

fn clean_text(text: &str) -> String {
    // 1. `\$ +(?=[.,;:!?)\]])` -> `$`
    let step1 = collapse_math_close_spaces(text);
    // 2. `(?<=[(\[]) +\$` -> `$`
    let step2 = collapse_math_open_spaces(&step1);
    // 3. `(?<=\S) {2,}(?=\S)` -> ` `
    collapse_mid_spaces(&step2)
}

fn collapse_math_close_spaces(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && bytes.get(i + 1) == Some(&b' ') {
            let mut j = i + 1;
            while bytes.get(j) == Some(&b' ') {
                j += 1;
            }
            if bytes
                .get(j)
                .is_some_and(|b| matches!(b, b'.' | b',' | b';' | b':' | b'!' | b'?' | b')' | b']'))
            {
                out.push('$');
                i = j;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn collapse_math_open_spaces(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'(' | b'[') && bytes.get(i + 1) == Some(&b' ') {
            let mut j = i + 1;
            while bytes.get(j) == Some(&b' ') {
                j += 1;
            }
            if bytes.get(j) == Some(&b'$') {
                out.push(bytes[i] as char);
                i = j;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn collapse_mid_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut prev_non_ws = false;
    while let Some(ch) = chars.next() {
        if ch == ' ' && prev_non_ws {
            let mut count = 1usize;
            while chars.peek() == Some(&' ') {
                chars.next();
                count += 1;
            }
            if count >= 2 && chars.peek().is_some_and(|c| !c.is_whitespace()) {
                out.push(' ');
            } else {
                for _ in 0..count {
                    out.push(' ');
                }
            }
            prev_non_ws = false;
        } else {
            out.push(ch);
            prev_non_ws = !ch.is_whitespace();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_chandra_basic() {
        let input = concat!(
            "<div data-bbox=\"50 60 400 90\" data-label=\"Section-Header\"><h1>1. Introduction</h1></div>\n",
            "<div data-bbox=\"50 100 950 220\" data-label=\"Text\"><p>Here is <b>bold</b>, <i>italic</i>, <em>emph</em>, <strong>strong</strong>, <del>struck</del>, H<sub>2</sub>O, x<sup>2</sup>, a link <a href=\"https://example.com\">click [here] (now)</a>, price $5 and x_1 * y.</p><p>Inline math <math>x &lt; y + z</math>, followed by punctuation (<math>a_n</math>).</p></div>\n",
            "<div data-bbox=\"50 240 950 310\" data-label=\"Equation-Block\"><math display=\"block\">\\int_0^1 x^2 \\, dx = \\frac{1}{3}</math></div>\n",
            "<div data-bbox=\"50 330 950 480\" data-label=\"Table\"><table><thead><tr><th>Item</th><th>Value</th></tr></thead><tbody><tr><td><math>\\alpha</math></td><td colspan=\"2\">100</td></tr></tbody></table></div>\n",
            "<div data-bbox=\"50 500 950 620\" data-label=\"List-Group\"><ul><li>First item<ul><li>Nested bullet</li></ul></li><li>Second item</li></ul><ol><li>One</li><li>Two</li></ol></div>\n",
            "<div data-bbox=\"50 640 950 720\" data-label=\"Code-Block\"><pre><code>def f(x):\n    return x * x_1 + $a\n</code></pre></div>\n",
            "<div data-bbox=\"50 740 950 780\" data-label=\"Caption\">Figure 1: A caption with <math>E=mc^2</math>.</div>\n",
            "<div data-bbox=\"50 790 950 830\" data-label=\"Footnote\">1. Footnote text.</div>\n",
            "<div data-bbox=\"100 840 500 920\" data-label=\"Image\"><img alt=\"diagram\"/></div>\n",
            "<div data-bbox=\"100 840 500 920\" data-label=\"Figure\">ignored inner text</div>\n",
            "<div data-bbox=\"100 840 500 920\" data-label=\"Diagram\"></div>\n",
            "<div data-bbox=\"100 840 500 920\" data-label=\"Picture\"></div>\n",
            "<div data-bbox=\"0 0 1000 40\" data-label=\"Page-Header\">Header</div>\n",
            "<div data-bbox=\"0 960 1000 1000\" data-label=\"Page-Footer\">Footer</div>\n",
            "<div data-bbox=\"0 0 1000 1000\" data-label=\"Blank-Page\"></div>\n",
            "<div data-bbox=\"50 930 950 955\" data-label=\"Text\"><p>No hallucinated <img alt=\"fake\"/> image here.</p></div>"
        );
        let expected = [
            "![title](50,60,400,90) # 1. Introduction",
            "![text](50,100,950,220) Here is **bold**, *italic*, *emph*, **strong**, ~~struck~~, H<sub>2</sub>O, x<sup>2</sup>, a link [click \\[here\\] \\(now\\)](https://example.com), price \\$5 and x\\_1 \\* y.\n\nInline math $x < y + z$, followed by punctuation ($a_n$).",
            "![formula](50,240,950,310) $$\\int_0^1 x^2 \\, dx = \\frac{1}{3}$$",
            "![table](50,330,950,480) <table><thead><tr><th>Item</th><th>Value</th></tr></thead><tbody><tr><td>$\\alpha$</td><td colspan=\"2\">100</td></tr></tbody></table>",
            "![text](50,500,950,620) - First item\n  - Nested bullet\n- Second item\n\n1. One\n2. Two",
            "![code](50,640,950,720) ```\ndef f(x):\n    return x * x_1 + $a\n\n```",
            "![caption](50,740,950,780) Figure 1: A caption with $E=mc^2$.",
            "![footnote](50,790,950,830) 1. Footnote text.",
            "![image](100,840,500,920)",
            "![image](100,840,500,920)",
            "![image](100,840,500,920)",
            "![image](100,840,500,920)",
            "![text](50,930,950,955) No hallucinated image here.",
        ]
        .join("\n\n");
        assert_eq!(grounded(input), expected);
    }

    fn text_block(html: &str) -> String {
        let raw = format!("<div data-bbox=\"0 0 9 9\" data-label=\"Text\">{html}</div>");
        let md = grounded(&raw);
        md.strip_prefix("![text](0,0,9,9) ")
            .unwrap()
            .replace('\u{a0}', "·")
    }

    #[test]
    fn an_algorithm_in_a_list_has_one_set_of_numbers() {
        let html = "<ol><li>1: Set <math>x</math></li><li>2: <b>for</b> <math>i</math> <b>do</b></li>\
            <li>3: &nbsp;&nbsp;Step</li><li>4: <b>end for</b></li></ol>";
        assert_eq!(
            text_block(html),
            "1: Set $x$  \n2: **for** $i$ **do**  \n3: ····Step  \n4: **end for**"
        );
        // Lists in the items indent as well, whether or not spaces do too.
        let html = "<ol><li>1: repeat<ol><li>2: A</li><li>3: if<ul><li>4: B</li></ul></li></ol></li>\
            <li>5: until</li></ol>";
        assert_eq!(
            text_block(html),
            "1: repeat  \n2: ····A  \n3: ····if  \n4: ········B  \n5: until"
        );
    }

    #[test]
    fn an_algorithms_step_can_go_on_over_several_lines() {
        let html = "<ol><li>1: Pick one of<ol><li>(1) Compute <math>y</math></li></ol></li>\
            <li>2: Let<br/>- more<math display=\"block\">z</math></li><li>3: End</li></ol>";
        assert_eq!(
            text_block(html),
            "1: Pick one of  \n····(1) Compute $y$  \n2: Let  \n····- more\n\n$$z$$\n\n3: End"
        );
    }

    #[test]
    fn an_algorithm_set_as_code_keeps_its_indents_and_maths() {
        let html = "<pre>\n8: <b>while</b> <math>x_1</math> <b>do</b>\n9:   <math>x</math> := a_b\n\
            10:    <math>y</math>\n11:  end\n12: end while\n</pre>";
        assert_eq!(
            text_block(html),
            "8: **while** $x_1$ **do**  \n9: ····$x$:= a\\_b  \n10: ········$y$  \n11: ····end  \n12: end while"
        );
    }

    #[test]
    fn code_keeps_its_spaces() {
        let code = "1:   if x:  # a\n2:       y = $a ;";
        assert_eq!(
            text_block(&format!("<pre>{code}</pre>")),
            format!("```\n{code}\n```")
        );
        // Nor does maths make a program an algorithm, or a bit of it a listing.
        let html = "<pre>theorem a :\n  <math>x</math> = 1</pre>";
        assert_eq!(text_block(html), "```\ntheorem a :\n  $x$ = 1\n```");
        let html = "<pre>1: # <math>x</math>\n2: a = 1\n3: b = 2\n4: c = 3\n5: d = 4</pre>";
        assert!(text_block(html).starts_with("```\n"));
    }

    #[test]
    fn list_items_are_not_numbered_twice() {
        let list =
            |items: &[&str]| text_block(&format!("<ol><li>{}</li></ol>", items.join("</li><li>")));
        assert_eq!(list(&["2. Two", "3. Three"]), "2. Two\n3. Three");
        assert_eq!(list(&["1) One", "2) Two"]), "1) One\n2) Two");
        assert_eq!(list(&["[9] A", "[10] B"]), "- [9] A\n- [10] B");
        assert_eq!(list(&["(i) A", "(ii) B"]), "- (i) A\n- (ii) B");
        assert_eq!(list(&["2 cats", "1.5 dogs"]), "1. 2 cats\n2. 1.5 dogs");
        assert_eq!(list(&["1. One", "Other"]), "1. 1. One\n2. Other");
    }

    #[test]
    fn golden_chandra_heading_plain() {
        let input =
            r#"<div data-bbox="10 20 300 50" data-label="Section-Header"><p>Plain Title</p></div>"#;
        assert_eq!(grounded(input), "![title](10,20,300,50) # Plain Title");
    }

    #[test]
    fn golden_surya_compact() {
        let input = "<|Section-Header|><|50|><|60|><|400|><|90|>Introduction<|Text|><|50|><|100|><|950|><|200|><p>Nested <span data-bbox=\"60 110 200 130\">span</span> <|box|><|10|><|20|><|30|><|40|><span data-label=\"x\">text</span> with <math>a + b</math>.</p><|Table|><|50|><|220|><|950|><|450|><table><tr><td data-kind=\"parent\" data-cs=\"2\" data-rs=\"2\">Merged<td data-kind=\"ghost\"><td>C3<tr><td data-kind=\"ghost\"><td data-kind=\"ghost\"><td>C6<tr><td>R3C1<td>R3C2<td>R3C3</table><|Image|><|100|><|500|><|500|><|800|><img alt=\"pic\"/><|Page-Header|><|0|><|0|><|1000|><|30|>Running head";
        let expected = [
            "![title](50,60,400,90) # Introduction",
            "![text](50,100,950,200) Nested span text with $a + b$.",
            "![table](50,220,950,450) <table><tr><td colspan=\"2\" rowspan=\"2\">Merged</td><td>C3</td></tr><tr><td>C6</td></tr><tr><td>R3C1</td><td>R3C2</td><td>R3C3</td></tr></table>",
            "![image](100,500,500,800)",
        ]
        .join("\n\n");
        assert_eq!(grounded(input), expected);
    }

    #[test]
    fn golden_surya_fenced_truncated() {
        let input = "```html\n<|Text|><|10|><|20|><|900|><|100|><p>Hello <math>x^2</math> world</p><|Text|><|10|><|110|><|900|><|200|><p>Cut off mid\n```";
        let expected = [
            "![text](10,20,900,100) Hello $x^2$ world",
            "![text](10,110,900,200) Cut off mid",
        ]
        .join("\n\n");
        assert_eq!(grounded(input), expected);
    }

    #[test]
    fn golden_surya_boxes_clamp_and_nested() {
        let input = r#"<div data-bbox="-10 20 1050 999.6" data-label="Text"><p data-bbox="1 2 3 4" data-label="inner">Clamped <br> line<hr/><blockquote>Quote</blockquote><input type="checkbox" checked> Done</p></div>"#;
        assert_eq!(
            grounded(input),
            "![text](0,20,1000,1000) Clamped   \n line\n\n---\n\n> Quote\n\n Done"
        );
    }

    #[test]
    fn skips_empty_or_invalid_blocks() {
        assert_eq!(grounded(""), "");
        assert_eq!(grounded("   "), "");
        assert_eq!(
            grounded(r#"<div data-bbox="bad" data-label="Text">hi</div>"#),
            ""
        );
        assert_eq!(
            grounded(r#"<div data-bbox="0 0 100 100" data-label="Text">   </div>"#),
            ""
        );
    }
}
