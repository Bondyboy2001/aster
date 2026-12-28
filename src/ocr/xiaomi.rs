//! Xiaomi-OCR-0 (`xiaomi-research/Xiaomi-OCR-0`) client-side support:
//! its whole-page prompt, sampling/retry settings, streaming loop detection,
//! and OTSL-to-HTML table converter (ported from `xiaomi-research/Xiaomi-OCR-0`
//! `postprocess/otsl.py`, Apache-2.0).

/// Xiaomi's whole-page prompt (`DOC_PROMPT` in its demo server).
pub const PROMPT: &str = "Extract all information from the main body of the document image and represent it in markdown format, ignoring headers and footers. Tables should be expressed in OTSL format, formulas in the document should be represented using LATEX format, and the parsing should be organized according to the reading order.";

pub const MODEL: &str = "xiaomi-research/Xiaomi-OCR-0";
pub const MAX_TOKENS: u32 = 8192;
pub const TOP_P: f32 = 0.8;
pub const RETRY_PRESENCE_PENALTY: f32 = 1.5;

const ROW_BREAK: &str = "<nl>";
const CELL: &str = "<fcel>";
const EMPTY: &str = "<ecel>";
const LEFT: &str = "<lcel>";
const UP: &str = "<ucel>";
const BOTH: &str = "<xcel>";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Cell,
    Empty,
    Left,
    Up,
    Both,
    RowBreak,
}

impl Tag {
    fn as_str(self) -> &'static str {
        match self {
            Tag::Cell => CELL,
            Tag::Empty => EMPTY,
            Tag::Left => LEFT,
            Tag::Up => UP,
            Tag::Both => BOTH,
            Tag::RowBreak => ROW_BREAK,
        }
    }

    fn is_origin(self) -> bool {
        matches!(self, Tag::Cell | Tag::Empty)
    }

    fn is_right_cont(self) -> bool {
        matches!(self, Tag::Left | Tag::Both)
    }

    fn is_down_cont(self) -> bool {
        matches!(self, Tag::Up | Tag::Both)
    }
}

fn match_tag_at(s: &str, pos: usize) -> Option<Tag> {
    let rest = &s[pos..];
    if rest.starts_with(CELL) {
        Some(Tag::Cell)
    } else if rest.starts_with(EMPTY) {
        Some(Tag::Empty)
    } else if rest.starts_with(LEFT) {
        Some(Tag::Left)
    } else if rest.starts_with(UP) {
        Some(Tag::Up)
    } else if rest.starts_with(BOTH) {
        Some(Tag::Both)
    } else if rest.starts_with(ROW_BREAK) {
        Some(Tag::RowBreak)
    } else {
        None
    }
}

fn has_otsl_tag(s: &str) -> bool {
    s.contains(CELL)
        || s.contains(EMPTY)
        || s.contains(ROW_BREAK)
        || s.contains(LEFT)
        || s.contains(UP)
        || s.contains(BOTH)
}

/// Split one OTSL row (no `<nl>`) into `(Tag, text_after_tag)` chunks.
fn split_chunks(line: &str) -> Vec<(Tag, &str)> {
    let mut starts: Vec<(usize, Tag)> = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(tag) = match_tag_at(line, i)
        {
            starts.push((i, tag));
            i += tag.as_str().len();
            continue;
        }
        i += 1;
    }
    let mut chunks = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (start, tag) = starts[idx];
        let end = starts.get(idx + 1).map_or(line.len(), |&(s, _)| s);
        let text = &line[start + tag.as_str().len()..end];
        chunks.push((tag, text));
    }
    chunks
}

fn required_width(chunks: &[(Tag, &str)]) -> usize {
    chunks
        .iter()
        .enumerate()
        .rev()
        .find(|(_, (tag, _))| *tag == Tag::Cell)
        .map_or(0, |(pos, _)| pos + 1)
}

fn target_width(rows: &[Vec<(Tag, &str)>]) -> usize {
    let lower = rows.iter().map(|r| required_width(r)).max().unwrap_or(0);
    let upper = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut best_width = upper;
    let mut best_cost = usize::MAX;
    for width in lower..=upper {
        let cost: usize = rows.iter().map(|r| r.len().abs_diff(width)).sum();
        if cost < best_cost {
            best_cost = cost;
            best_width = width;
        }
    }
    best_width
}

#[derive(Debug, Clone)]
struct Cell<'a> {
    text: &'a str,
    row: usize,
    col: usize,
    rowspan: usize,
    colspan: usize,
}

/// Convert an OTSL table string into an HTML `<table>…</table>` element.
pub fn convert_otsl_to_html(otsl: &str) -> String {
    let text = otsl.trim();
    let mut rows: Vec<Vec<(Tag, &str)>> = text
        .split(ROW_BREAK)
        .map(split_chunks)
        .filter(|chunks| !chunks.is_empty())
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let width = target_width(&rows);
    for row in &mut rows {
        row.truncate(width);
        while row.len() < width {
            row.push((Tag::Empty, ""));
        }
    }
    let num_rows = rows.len();
    let num_cols = width;
    if num_cols == 0 {
        return String::new();
    }

    let mut cells: Vec<Cell<'_>> = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        for (c, &(tag, raw)) in row.iter().enumerate() {
            if !tag.is_origin() {
                continue;
            }
            let mut colspan = 1;
            while c + colspan < num_cols && row[c + colspan].0.is_right_cont() {
                colspan += 1;
            }
            let mut rowspan = 1;
            while r + rowspan < num_rows && rows[r + rowspan][c].0.is_down_cont() {
                rowspan += 1;
            }
            let text = if tag == Tag::Cell { raw.trim() } else { "" };
            cells.push(Cell {
                text,
                row: r,
                col: c,
                rowspan,
                colspan,
            });
        }
    }
    if cells.is_empty() {
        return String::new();
    }

    let mut grid: Vec<Vec<Option<usize>>> = vec![vec![None; num_cols]; num_rows];
    for (idx, cell) in cells.iter().enumerate() {
        for grid_row in grid
            .iter_mut()
            .take((cell.row + cell.rowspan).min(num_rows))
            .skip(cell.row)
        {
            for slot in grid_row
                .iter_mut()
                .take((cell.col + cell.colspan).min(num_cols))
                .skip(cell.col)
            {
                *slot = Some(idx);
            }
        }
    }

    let mut covered_until = vec![0usize; num_cols];
    let mut out = String::with_capacity(otsl.len() + 64);
    out.push_str("<table>");
    for (row, grid_row) in grid.iter().enumerate() {
        out.push_str("<tr>");
        let mut col = 0;
        while col < num_cols {
            if covered_until[col] > row {
                col += 1;
                continue;
            }
            let Some(idx) = grid_row[col] else {
                out.push_str("<td></td>");
                col += 1;
                continue;
            };
            let cell = &cells[idx];
            if cell.row != row || cell.col != col {
                out.push_str("<td></td>");
                col += 1;
                continue;
            }
            let mut colspan = 1;
            while col + colspan < num_cols && grid_row[col + colspan] == Some(idx) {
                colspan += 1;
            }
            let mut rowspan = 1;
            while row + rowspan < num_rows
                && (col..col + colspan).all(|c| grid[row + rowspan][c] == Some(idx))
            {
                rowspan += 1;
            }
            out.push_str("<td");
            if rowspan > 1 {
                out.push_str(&format!(" rowspan=\"{rowspan}\""));
            }
            if colspan > 1 {
                out.push_str(&format!(" colspan=\"{colspan}\""));
            }
            out.push('>');
            out.push_str(cell.text);
            out.push_str("</td>");
            for cov in covered_until.iter_mut().skip(col).take(colspan) {
                *cov = (*cov).max(row + rowspan);
            }
            col += colspan;
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    out
}

/// Convert each non-fenced OTSL paragraph in Xiaomi's markdown into an HTML
/// table (kept as-is if it isn't one).
pub fn convert_tables(markdown: &str) -> String {
    if !has_otsl_tag(markdown) {
        return markdown.to_string();
    }
    let mut out = String::with_capacity(markdown.len());
    let mut fenced = false;
    let mut rest = markdown;
    while !rest.is_empty() {
        let (part, sep) = split_next_blank(rest);
        let trimmed = part.trim();
        let skip = fenced || trimmed.contains("```");
        if trimmed.matches("```").count() % 2 == 1 {
            fenced = !fenced;
        }
        if !skip && has_otsl_tag(trimmed) {
            let html = convert_otsl_to_html(trimmed);
            if html.is_empty() {
                out.push_str(part);
            } else {
                out.push_str(&html);
            }
        } else {
            out.push_str(part);
        }
        out.push_str(sep);
        rest = &rest[part.len() + sep.len()..];
    }
    out
}

/// Split `s` into `(paragraph, blank_line_separator)` at the first `\n[ \t\r]*\n`.
fn split_next_blank(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let mut j = i + 1;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\r') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\n' {
                let mut end = j + 1;
                while end < bytes.len() && matches!(bytes[end], b' ' | b'\t' | b'\r' | b'\n') {
                    end += 1;
                }
                return (&s[..i], &s[i..end]);
            }
        }
        i += 1;
    }
    (s, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_plain_and_spanned_otsl_tables() {
        let otsl = "<fcel>A<fcel>B<lcel><nl><fcel>1<fcel>2<fcel>3<nl><ucel><fcel>4<ecel><nl>";
        assert_eq!(
            convert_otsl_to_html(otsl),
            "<table><tr><td>A</td><td colspan=\"2\">B</td></tr><tr><td rowspan=\"2\">1</td><td>2</td><td>3</td></tr><tr><td>4</td><td></td></tr></table>"
        );
    }

    #[test]
    fn leaves_fenced_otsl_alone() {
        let md = "Intro\n\n```\n<fcel>A<fcel>B<nl>\n```\n\n<fcel>X<fcel>Y<nl>";
        assert_eq!(
            convert_tables(md),
            "Intro\n\n```\n<fcel>A<fcel>B<nl>\n```\n\n<table><tr><td>X</td><td>Y</td></tr></table>"
        );
    }
}
