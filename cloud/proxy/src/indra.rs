//! Indra layout blocks as grounding Markdown.

use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct IndraPage {
    width: f64,
    height: f64,
    #[serde(default)]
    blocks: Vec<IndraBlock>,
    #[serde(default)]
    markdown: String,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct IndraBlock {
    label: String,
    #[serde(default)]
    text: String,
    bbox: [f64; 4],
}

fn label_of(indra_label: &str) -> &'static str {
    match indra_label {
        "Section-Header" => "title",
        "List-Group" => "list",
        "Table" => "table",
        "Caption" => "caption",
        "Footnote" => "footnote",
        "Table-Of-Contents" => "table_of_contents",
        "Form" => "form",
        "Picture" => "image",
        _ => "text",
    }
}

fn is_furniture(label: &str) -> bool {
    matches!(label, "Page-Header" | "Page-Footer")
}

fn is_picture_md(part: &str) -> bool {
    part.starts_with("![](picture-") && part.ends_with(')')
}

pub(crate) fn grounded(page: &IndraPage) -> Vec<String> {
    let blocks: Vec<&IndraBlock> = page
        .blocks
        .iter()
        .filter(|b| {
            !is_furniture(&b.label)
                && (!b.text.trim().is_empty()
                    || matches!(b.label.as_str(), "Section-Header" | "Picture"))
        })
        .collect();
    let parts: Vec<&str> = page
        .markdown
        .split("\n\n")
        .filter(|p| !p.is_empty())
        .collect();
    if blocks.len() != parts.len()
        || blocks
            .iter()
            .zip(&parts)
            .any(|(b, md)| (b.label == "Picture") != is_picture_md(md))
    {
        let text: String = parts
            .into_iter()
            .filter(|p| !is_picture_md(p))
            .collect::<Vec<_>>()
            .join("\n\n");
        let fallback = if text.is_empty() {
            page.text.clone()
        } else {
            text
        };
        return if fallback.is_empty() {
            Vec::new()
        } else {
            vec![fallback]
        };
    }
    let mut out = Vec::with_capacity(blocks.len());
    let (w, h) = (page.width.max(1.0), page.height.max(1.0));
    let scale = |v: f64, size: f64| -> i64 { (1000.0 * (v / size).clamp(0.0, 1.0)).round() as i64 };
    for (b, md) in blocks.into_iter().zip(parts) {
        if md.trim_matches(['#', ' ', '\n']).is_empty() {
            continue;
        }
        let [x0, y0, x1, y1] = b.bbox;
        let label = label_of(&b.label);
        let box_str = format!(
            "{},{},{},{}",
            scale(x0, w),
            scale(y0, h),
            scale(x1, w),
            scale(y1, h)
        );
        if is_picture_md(md) {
            out.push(format!("![{label}]({box_str})"));
        } else {
            out.push(format!("![{label}]({box_str}) {md}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounded_formats_blocks_and_drops_furniture() {
        let page = IndraPage {
            width: 1000.0,
            height: 2000.0,
            blocks: vec![
                IndraBlock {
                    label: "Page-Header".into(),
                    text: "Header".into(),
                    bbox: [0.0, 0.0, 1000.0, 50.0],
                },
                IndraBlock {
                    label: "Section-Header".into(),
                    text: "Intro".into(),
                    bbox: [100.0, 200.0, 500.0, 300.0],
                },
                IndraBlock {
                    label: "Picture".into(),
                    text: "".into(),
                    bbox: [100.0, 400.0, 900.0, 1000.0],
                },
            ],
            markdown: "## Intro\n\n![](picture-1)".into(),
            text: "Intro".into(),
        };
        assert_eq!(
            grounded(&page),
            vec![
                "![title](100,100,500,150) ## Intro",
                "![image](100,200,900,500)",
            ]
        );
    }
}
