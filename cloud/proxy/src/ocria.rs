//! LiteParse layout blocks as grounding Markdown.

use serde_json::Value;

fn collapse(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ends_open_hyphen(text: &str) -> bool {
    let t = text.trim_end();
    if let Some(before) = t.strip_suffix('-') {
        before
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    } else {
        false
    }
}

fn join_pair(prev: &str, line: &str) -> String {
    let line = collapse(line);
    if prev.is_empty() {
        return line;
    }
    if line.is_empty() {
        return prev.to_string();
    }
    let first = line.trim_start();
    if ends_open_hyphen(prev) {
        let mut head = prev.trim_end().to_string();
        let starts_lower = first.chars().next().is_some_and(char::is_lowercase);
        let prev_alpha = head
            .strip_suffix('-')
            .and_then(|s| s.chars().next_back())
            .is_some_and(char::is_alphabetic);
        if starts_lower && prev_alpha {
            head.pop();
        }
        return format!("{head}{first}");
    }
    format!("{prev} {line}")
}

pub fn join_lines<S: AsRef<str>>(lines: &[S]) -> String {
    let mut out = String::new();
    for line in lines {
        out = join_pair(&out, line.as_ref());
    }
    out
}

fn math_runs(s: &str) -> Vec<(bool, &str)> {
    let mut runs = Vec::new();
    let bytes = s.as_bytes();
    let mut lit = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let opens = bytes[i] == b'$'
            && (i == 0 || bytes[i - 1] != b'\\')
            && i + 1 < bytes.len()
            && !s[i + 1..].chars().next().is_some_and(char::is_whitespace)
            && bytes[i + 1] != b'$';
        let mut close = None;
        if opens && let Some(rel) = s[i + 1..].find('$') {
            let j = i + 1 + rel;
            let inner = &s[i + 1..j];
            let latex = inner.chars().any(|c| matches!(c, '\\' | '^' | '_' | '{'));
            let prev_char = inner.chars().next_back();
            let next_digit = s[j + 1..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit());
            if j > i + 1
                && !prev_char.is_some_and(char::is_whitespace)
                && prev_char != Some('\\')
                && (latex || !next_digit)
            {
                close = Some(j);
            }
        }
        let Some(c_idx) = close else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        if lit < i {
            runs.push((false, &s[lit..i]));
        }
        runs.push((true, &s[i..=c_idx]));
        i = c_idx + 1;
        lit = i;
    }
    if lit < s.len() {
        runs.push((false, &s[lit..]));
    }
    runs
}

fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (is_math, run) in math_runs(text) {
        if is_math {
            out.push_str(run);
            continue;
        }
        let chars: Vec<char> = run.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            let intraword = c == '_'
                && i > 0
                && chars[i - 1].is_alphanumeric()
                && i + 1 < chars.len()
                && chars[i + 1].is_alphanumeric();
            if matches!(c, '\\' | '*' | '_') && !intraword {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

fn escape_table_cell(text: &str) -> String {
    let mut out = String::new();
    for (is_math, run) in math_runs(text) {
        let s = if is_math {
            run.to_string()
        } else {
            run.replace('\\', "\\\\")
        };
        out.push_str(&s.replace('|', "\\|").replace('\n', " "));
    }
    out
}

fn escape_html_cell(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', " ")
}

fn wrap_emphasis(text: &str, bold: bool, italic: bool) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    match (bold, italic) {
        (true, true) => format!("***{text}***"),
        (true, false) => format!("**{text}**"),
        (false, true) => format!("*{text}*"),
        (false, false) => text.to_string(),
    }
}

/// Matches a leading list marker, returning `(marker, byte_end_after_ws)`.
fn match_list_marker(line: &str) -> Option<(&str, usize)> {
    let trimmed = line.trim_start();
    let lead = line.len() - trimmed.len();
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    let (marker_len, after_marker) =
        if matches!(first, '•' | '◦' | '▪' | '‣' | '·' | '∙' | '*' | '+' | '-') {
            let mlen = first.len_utf8();
            (mlen, &trimmed[mlen..])
        } else {
            let mut end = 0;
            if first.is_ascii_digit() {
                while end < trimmed.len() && end < 4 && trimmed.as_bytes()[end].is_ascii_digit() {
                    end += 1;
                }
            } else if first.is_ascii_alphabetic() {
                let is_roman = |b: u8| {
                    matches!(
                        b,
                        b'i' | b'v'
                            | b'x'
                            | b'l'
                            | b'c'
                            | b'd'
                            | b'm'
                            | b'I'
                            | b'V'
                            | b'X'
                            | b'L'
                            | b'C'
                            | b'D'
                            | b'M'
                    )
                };
                let mut r_end = 0;
                while r_end < trimmed.len() && is_roman(trimmed.as_bytes()[r_end]) {
                    r_end += 1;
                }
                end = r_end.max(1);
            } else {
                return None;
            }
            let rest = &trimmed[end..];
            if rest.starts_with('.') || rest.starts_with(')') {
                (end + 1, &rest[1..])
            } else {
                return None;
            }
        };
    if !after_marker.is_empty() && !after_marker.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let ws = after_marker.len() - after_marker.trim_start().len();
    let marker = &trimmed[..marker_len];
    Some((marker, lead + marker_len + ws))
}

fn source_lines(page: &Value, block: &Value) -> Vec<String> {
    let items = page
        .get("text_items")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut lines = Vec::new();
    if let Some(indices) = block.get("text_item_indices").and_then(|v| v.as_array()) {
        for idx in indices {
            if let Some(i) = idx.as_u64().map(|v| v as usize)
                && i < items.len()
            {
                let t = items[i].get("text").and_then(|v| v.as_str()).unwrap_or("");
                lines.push(t.to_string());
            }
        }
    }
    if !lines.is_empty() {
        return lines;
    }
    let text = block.get("text").and_then(|v| v.as_str()).unwrap_or("");
    if text.is_empty() {
        Vec::new()
    } else {
        vec![text.to_string()]
    }
}

fn list_markdown(lines: &[String], level: usize) -> Option<String> {
    let matches: Vec<Option<(&str, usize)>> = lines.iter().map(|l| match_list_marker(l)).collect();
    if matches.iter().filter(|m| m.is_some()).count() < 2 {
        return None;
    }
    let indent = "  ".repeat(level.min(6));
    let mut items = Vec::new();
    let mut current = String::new();
    let mut saw_plain_first = false;
    for (raw, m) in lines.iter().zip(matches) {
        let collapsed = collapse(raw);
        if collapsed.is_empty() {
            continue;
        }
        if let Some((marker, end)) = m {
            if !current.is_empty() {
                items.push(current);
            }
            let rest = collapse(raw.get(end..).unwrap_or(""));
            let prefix = if marker.ends_with('.') || marker.ends_with(')') {
                format!("{marker} ")
            } else {
                "- ".to_string()
            };
            current = format!("{indent}{prefix}{}", escape_inline(&rest));
        } else if !current.is_empty() {
            current = join_pair(&current, &escape_inline(&collapsed));
        } else {
            saw_plain_first = true;
        }
    }
    if !current.is_empty() {
        items.push(current);
    }
    if saw_plain_first || items.is_empty() {
        None
    } else {
        Some(items.join("\n"))
    }
}

fn strip_list_marker(line: &str, marker: Option<&str>) -> String {
    let stripped = line.trim_start();
    if let Some(m) = marker
        && let Some(rest) = stripped.strip_prefix(m)
    {
        return rest.trim_start().to_string();
    }
    if let Some((_, end)) = match_list_marker(line) {
        return line[end..].trim_start().to_string();
    }
    line.to_string()
}

fn render_list_item(page: &Value, block: &Value) -> String {
    let lines = source_lines(page, block);
    let text = if !lines.is_empty() {
        let mut adjusted = Vec::with_capacity(lines.len());
        adjusted.push(strip_list_marker(
            &lines[0],
            block.get("marker").and_then(|v| v.as_str()),
        ));
        adjusted.extend_from_slice(&lines[1..]);
        escape_inline(&join_lines(&adjusted))
    } else {
        block
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let bold = block.get("bold").and_then(|v| v.as_bool()).unwrap_or(false);
    let italic = block
        .get("italic")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let text = wrap_emphasis(&text, bold, italic);
    if text.trim().is_empty() {
        return String::new();
    }
    let level = block.get("level").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let indent = "  ".repeat(level.min(6));
    let ordered = block
        .get("ordered")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let marker = if !ordered {
        "-"
    } else {
        block.get("marker").and_then(|v| v.as_str()).unwrap_or("1.")
    };
    format!("{indent}{marker} {text}")
}

fn render_pipe_table(head: &[Value], body: &[Vec<Value>]) -> String {
    if head.is_empty() {
        return String::new();
    }
    let h_cells: Vec<String> = head
        .iter()
        .map(|c| escape_table_cell(c.get("text").and_then(|v| v.as_str()).unwrap_or("")))
        .collect();
    let mut out = format!(
        "| {} |\n|{}",
        h_cells.join(" | "),
        "---|".repeat(head.len())
    );
    for row in body {
        let cells: Vec<String> = row
            .iter()
            .map(|c| escape_table_cell(c.get("text").and_then(|v| v.as_str()).unwrap_or("")))
            .collect();
        out.push_str(&format!("\n| {} |", cells.join(" | ")));
    }
    out
}

fn plain_grid(rows: &[Vec<Value>], header_rows: usize) -> bool {
    if header_rows > 1 || rows.is_empty() {
        return false;
    }
    let width = rows[0].len();
    rows.iter().all(|row| {
        row.len() == width
            && row.iter().all(|cell| {
                cell.get("colspan").and_then(|v| v.as_u64()).unwrap_or(1) <= 1
                    && cell.get("rowspan").and_then(|v| v.as_u64()).unwrap_or(1) <= 1
            })
    })
}

fn render_html_table(rows: &[Vec<Value>], header_rows: usize) -> String {
    let mut out = String::from("<table>");
    for (r, row) in rows.iter().enumerate() {
        out.push_str("\n<tr>");
        let tag = if r < header_rows { "th" } else { "td" };
        for cell in row {
            let mut attrs = String::new();
            let cs = cell.get("colspan").and_then(|v| v.as_u64()).unwrap_or(1);
            let rs = cell.get("rowspan").and_then(|v| v.as_u64()).unwrap_or(1);
            if cs > 1 {
                attrs.push_str(&format!(" colspan=\"{cs}\""));
            }
            if rs > 1 {
                attrs.push_str(&format!(" rowspan=\"{rs}\""));
            }
            let txt = escape_html_cell(cell.get("text").and_then(|v| v.as_str()).unwrap_or(""));
            out.push_str(&format!("\n<{tag}{attrs}>{txt}</{tag}>"));
        }
        out.push_str("\n</tr>");
    }
    out.push_str("\n</table>");
    out
}

fn render_table(block: &Value) -> String {
    let rows: Vec<Vec<Value>> = block
        .get("rows")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|r| r.as_array().cloned()).collect())
        .unwrap_or_default();
    if block.get("kind").and_then(|v| v.as_str()) == Some("merged_table") {
        let header_rows = block
            .get("header_rows")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        if rows.is_empty() {
            return String::new();
        }
        if plain_grid(&rows, header_rows) {
            return render_pipe_table(&rows[0], &rows[1..]);
        }
        return render_html_table(&rows, header_rows);
    }
    if let Some(head) = block.get("header").and_then(|v| v.as_array()) {
        return render_pipe_table(head, &rows);
    }
    if !rows.is_empty() {
        return render_pipe_table(&rows[0], &rows[1..]);
    }
    String::new()
}

fn fenced(lines: &[String], lang: Option<&str>, fallback: bool) -> String {
    let fence = if lines.iter().any(|l| l.contains("```")) {
        "~~~"
    } else {
        "```"
    };
    let info = if fallback { "" } else { lang.unwrap_or("") };
    let body: Vec<&str> = lines.iter().map(|l| l.trim_end()).collect();
    format!("{fence}{info}\n{}\n{fence}", body.join("\n"))
}

fn render_block(page: &Value, block: &Value) -> String {
    let kind = block
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("paragraph");
    let lines = source_lines(page, block);
    let fallback_text = || {
        let joined = join_lines(&lines);
        if joined.is_empty() {
            block
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        } else {
            joined
        }
    };
    match kind {
        "heading" => {
            let level =
                (block.get("level").and_then(|v| v.as_u64()).unwrap_or(2) as usize).clamp(1, 6);
            let text = escape_inline(&fallback_text());
            if text.is_empty() {
                String::new()
            } else {
                format!("{} {text}", "#".repeat(level))
            }
        }
        "list_item" => render_list_item(page, block),
        "paragraph" => {
            if let Some(listed) = list_markdown(&lines, 0) {
                return listed;
            }
            let text = escape_inline(&fallback_text());
            let bold = block.get("bold").and_then(|v| v.as_bool()).unwrap_or(false);
            let italic = block
                .get("italic")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            wrap_emphasis(&text, bold, italic)
        }
        "code" => {
            let code_lines = if !lines.is_empty() {
                lines
            } else {
                block
                    .get("lines")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            fenced(
                &code_lines,
                block.get("lang").and_then(|v| v.as_str()),
                false,
            )
        }
        "grid_fallback" => {
            let grid_lines = block
                .get("lines")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or(lines);
            fenced(&grid_lines, None, true)
        }
        "table" | "merged_table" => render_table(block),
        "rule" => "---".to_string(),
        "figure" => String::new(),
        _ => escape_inline(&fallback_text()),
    }
}

fn box1000(bbox: Option<&Value>, width: f64, height: f64) -> Option<[i64; 4]> {
    let b = bbox?.as_object()?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x1 = b.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let y1 = b.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let x2 = x1 + b.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let y2 = y1 + b.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let norm = |v: f64, size: f64| ((v / size).clamp(0.0, 1.0) * 1000.0 + 0.5) as i64;
    Some([
        norm(x1, width),
        norm(y1, height),
        norm(x2, width),
        norm(y2, height),
    ])
}

fn label_for(kind: &str) -> &'static str {
    match kind {
        "heading" => "title",
        "paragraph" => "text",
        "list_item" => "list",
        "code" => "code",
        "table" | "merged_table" | "grid_fallback" => "table",
        "rule" => "rule",
        "figure" => "image",
        "caption" => "caption",
        "footnote" => "footnote",
        _ => "text",
    }
}

pub fn grounded(page: &Value) -> Vec<String> {
    let width = page.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let height = page.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let mut out = Vec::new();
    if let Some(blocks) = page.get("blocks").and_then(|v| v.as_array()) {
        for block in blocks {
            let kind = block
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("paragraph");
            if matches!(kind, "page_header" | "page_footer") {
                continue;
            }
            let text = render_block(page, block);
            if text.trim().is_empty() && kind != "figure" {
                continue;
            }
            let label = label_for(kind);
            if let Some([x1, y1, x2, y2]) = box1000(block.get("bbox"), width, height) {
                if text.is_empty() {
                    out.push(format!("![{label}]({x1},{y1},{x2},{y2})"));
                } else {
                    out.push(format!("![{label}]({x1},{y1},{x2},{y2}) {text}"));
                }
            } else {
                out.push(text);
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    let fallback: Vec<String> = page
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .lines()
        .map(collapse)
        .filter(|l| !l.is_empty())
        .collect();
    vec![fallback.join("\n")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(blocks: Value, items: Value) -> Value {
        json!({
            "width": 200.0,
            "height": 100.0,
            "text": "",
            "text_items": items,
            "blocks": blocks,
        })
    }

    #[test]
    fn wrapped_lines_dehyphenate() {
        assert_eq!(
            join_lines(&["a gradual de-", "crease in accuracy"]),
            "a gradual decrease in accuracy"
        );
        assert_eq!(
            join_lines(&["pyridine-3-", "carbonitrile"]),
            "pyridine-3-carbonitrile"
        );
        assert_eq!(join_lines(&["one line", "the next"]), "one line the next");
    }

    #[test]
    fn list_lines_keep_their_items() {
        let items = json!([
            {"text": "• First item"},
            {"text": "• Second item"},
            {"text": "1. Numbered"},
            {"text": "2. Another"},
        ]);
        let blocks = json!([
            {
                "kind": "paragraph",
                "text_item_indices": [0, 1],
                "bbox": {"x": 20, "y": 10, "width": 100, "height": 20},
            },
            {
                "kind": "paragraph",
                "text_item_indices": [2, 3],
                "bbox": {"x": 20, "y": 40, "width": 100, "height": 20},
            },
        ]);
        assert_eq!(
            grounded(&page(blocks, items)),
            vec![
                "![text](100,100,600,300) - First item\n- Second item",
                "![text](100,400,600,600) 1. Numbered\n2. Another",
            ]
        );
    }

    #[test]
    fn headings_and_furniture() {
        let blocks = json!([
            {
                "kind": "page_header",
                "text": "6",
                "bbox": {"x": 180, "y": 2, "width": 10, "height": 5},
            },
            {
                "kind": "heading",
                "level": 1,
                "text_item_indices": [0],
                "bbox": {"x": 20, "y": 10, "width": 100, "height": 10},
            },
        ]);
        assert_eq!(
            grounded(&page(blocks, json!([{"text": "The title"}]))),
            vec!["![title](100,100,600,200) # The title"]
        );
    }

    #[test]
    fn a_list_item_uses_liteparses_marker_and_joins_its_wrap() {
        let items = json!([
            {"text": "138. A footnote that is de-"},
            {"text": "hyphenated across lines"},
        ]);
        let block = json!({
            "kind": "list_item",
            "ordered": true,
            "marker": "138.",
            "level": 1,
            "text_item_indices": [0, 1],
            "bbox": {"x": 20, "y": 10, "width": 100, "height": 20},
        });
        assert_eq!(
            grounded(&page(json!([block]), items)),
            vec!["![list](100,100,600,300)   138. A footnote that is dehyphenated across lines"]
        );
    }

    #[test]
    fn merged_tables_keep_their_spans() {
        let table = json!({
            "kind": "merged_table",
            "header_rows": 1,
            "rows": [
                [
                    {"text": "Name", "rowspan": 2},
                    {"text": "Values", "colspan": 2},
                ],
                [{"text": "a"}, {"text": "b"}],
            ],
            "bbox": {"x": 0, "y": 0, "width": 200, "height": 50},
        });
        let out = &grounded(&page(json!([table]), json!([])))[0];
        assert!(out.starts_with("![table](0,0,1000,500) <table>"));
        assert!(out.contains("<th rowspan=\"2\">Name</th>"));
        assert!(out.contains("<th colspan=\"2\">Values</th>"));
        assert!(out.contains("<td>a</td>"));
    }

    #[test]
    fn plain_tables_render_as_pipes_and_figures_as_image_blocks() {
        let table = json!({
            "kind": "table",
            "header": [{"text": "a|b"}],
            "rows": [[{"text": "c"}]],
            "bbox": {"x": 0, "y": 0, "width": 100, "height": 20},
        });
        let figure = json!({
            "kind": "figure",
            "bbox": {"x": 100, "y": 40, "width": 50, "height": 30},
        });
        assert_eq!(
            grounded(&page(json!([table, figure]), json!([]))),
            vec![
                "![table](0,0,500,200) | a\\|b |\n|---|\n| c |",
                "![image](500,400,750,700)",
            ]
        );
    }
}
