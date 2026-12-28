//! Misread characters in code, corrected from the PDF.
//!
//! A model takes a `0` for an `O` or drops a bracket; a digital PDF has the
//! characters themselves. But a PDF can be wrong too: a font may store the
//! wrong characters, or leave some out. So a difference is taken from the PDF
//! only when the two normally agree, in this document, on every character in
//! it. A font stored wrongly disagrees everywhere, and is never trusted. A line
//! is corrected whole or not at all. There are no rules for a language, a font
//! or a book.

use std::collections::HashMap;
use std::ops::Range;

use super::indent::{fences, key, shared};

/// How alike a line and the PDF's must be to be the same line.
const ALIKE: f32 = 0.85;
/// The longest misread. More than this is a wrapped or a neighbouring line.
const LONGEST: usize = 3;
/// A character is trusted once it has agreed this often, and in this share of
/// the places it was compared.
const AGREED: u32 = 3;
const SHARE: f32 = 0.8;

/// How often each character agreed and differed: the model's, and the PDF's.
#[derive(Debug, Default)]
pub struct Evidence {
    model: HashMap<char, (u32, u32)>,
    pdf: HashMap<char, (u32, u32)>,
}

impl Evidence {
    fn add(&mut self, ours: &[char], theirs: &[char]) {
        let mut count = |a: &[char], b: &[char], same: bool| {
            for (seen, chars) in [(&mut self.model, a), (&mut self.pdf, b)] {
                for &c in chars {
                    let n = seen.entry(c).or_default();
                    if same { n.0 += 1 } else { n.1 += 1 }
                }
            }
        };
        let (mut a, mut b) = (0, 0);
        for (i, j, n) in ends(ours, theirs) {
            count(&ours[a..i], &theirs[b..j], false);
            count(&ours[i..i + n], &theirs[j..j + n], true);
            (a, b) = (i + n, j + n);
        }
    }

    fn trusts(&self, ours: &[char], theirs: &[char]) -> bool {
        let ok = |seen: &HashMap<char, (u32, u32)>, c: &char| {
            seen.get(c).is_some_and(|&(same, not)| {
                same >= AGREED && same as f32 >= SHARE * (same + not) as f32
            })
        };
        ours.iter().all(|c| ok(&self.model, c)) && theirs.iter().all(|c| ok(&self.pdf, c))
    }
}

/// `shared`, closed by an empty run at the end of both.
fn ends(a: &[char], b: &[char]) -> Vec<(usize, usize, usize)> {
    let mut runs = shared(a, b);
    runs.push((a.len(), b.len(), 0));
    runs
}

/// `line` as it is compared: `key`, and one spelling for the marks that LaTeX
/// sets in place of the ones on a keyboard.
fn fold(line: &str) -> Vec<char> {
    key(line)
        .chars()
        .map(|c| match c {
            '`' | '´' => '\'',
            '∗' => '*',
            '∼' | '˜' => '~',
            'ˆ' => '^',
            c => c,
        })
        .collect()
}

fn ratio(a: &[char], b: &[char]) -> f32 {
    let all = (a.len() + b.len()) as f32;
    // The most they could share, before the slow part.
    if 2.0 * (a.len().min(b.len()) as f32) < ALIKE * all {
        return 0.0;
    }
    2.0 * shared(a, b).iter().map(|r| r.2).sum::<usize>() as f32 / all
}

/// The fenced lines of `md` that are clearly on the PDF page: `(line, line of
/// code)`.
fn pairs(lines: &[&str], code: &[String]) -> Vec<(usize, usize)> {
    let at: Vec<usize> = fences(lines)
        .into_iter()
        .flat_map(|(open, close)| open + 1..close)
        .filter(|&k| !lines[k].trim().is_empty())
        .collect();
    let ours: Vec<Vec<char>> = at.iter().map(|&k| fold(lines[k])).collect();
    let theirs: Vec<Vec<char>> = code.iter().map(|l| fold(l)).collect();
    let mut runs = shared(&ours, &theirs);
    runs.push((ours.len(), theirs.len(), 0));
    let mut out = Vec::new();
    let (mut a, mut b) = (0, 0);
    for (i, j, n) in runs {
        for k in a..i {
            let best = (b..j)
                .map(|m| (ratio(&ours[k], &theirs[m]), m))
                .filter(|&(r, _)| r >= ALIKE)
                .max_by(|x, y| x.0.total_cmp(&y.0).then(y.1.cmp(&x.1)));
            if let Some((_, m)) = best {
                out.push((at[k], m));
                b = m + 1;
            }
        }
        out.extend((0..n).map(|m| (at[i + m], j + m)));
        (a, b) = (i + n, j + n);
    }
    out
}

/// Where each compared character of `line` is in it; a ligature is several.
fn places(line: &str) -> Vec<(usize, usize)> {
    line.char_indices()
        .flat_map(|(at, c)| {
            let many = fold(c.encode_utf8(&mut [0; 4])).len();
            std::iter::repeat_n((at, at + c.len_utf8()), many)
        })
        .collect()
}

/// From the character before `from..to` to the one after it, spaces included.
fn around(places: &[(usize, usize)], from: usize, to: usize) -> Range<usize> {
    let start = if from == 0 {
        places[0].0
    } else {
        places[from - 1].1
    };
    let end = places.get(to).map_or(places[places.len() - 1].1, |p| p.0);
    start..end.max(start)
}

/// `line` as the PDF's `drawn` has it, or None if `seen` doesn't trust all of
/// their differences: half of them could make a line that is neither.
fn repair(line: &str, drawn: &str, seen: &Evidence) -> Option<String> {
    let (ours, theirs) = (fold(line), fold(drawn));
    let mut edits = Vec::new();
    let (mut a, mut b) = (0, 0);
    for (i, j, n) in ends(&ours, &theirs) {
        let (was, now) = (&ours[a..i], &theirs[b..j]);
        if !was.is_empty() || !now.is_empty() {
            let end = a == 0 || b == 0 || i == ours.len() || j == theirs.len();
            let one_sided = was.is_empty() || now.is_empty();
            let mut chars = was.iter().chain(now);
            // At a line's ends, a line number or a word cut by the margin; and
            // which kind of quote it is can't be told from the PDF.
            let unsure = chars.any(|&c| c == '\'' || (end && one_sided && c.is_alphanumeric()));
            if was.len().max(now.len()) > LONGEST || unsure || !seen.trusts(was, now) {
                return None;
            }
            edits.push((a..i, b..j));
        }
        (a, b) = (i + n, j + n);
    }
    let (here, there) = (places(line), places(drawn));
    let mut out = line.to_string();
    for (was, now) in edits.into_iter().rev() {
        let text: String = drawn[around(&there, now.start, now.end)]
            .split(' ')
            .map(|word| fold(word).into_iter().collect::<String>())
            .collect::<Vec<_>>()
            .join(" ");
        out.replace_range(around(&here, was.start, was.end), &text);
    }
    Some(out)
}

/// The fenced lines of `md` that the PDF corrects, whole. `code` is the page's
/// code lines, and `seen` what the document's other pages have shown so far.
pub fn corrections(md: &str, code: &[String], seen: &mut Evidence) -> Vec<(u32, String)> {
    let lines: Vec<&str> = md.split('\n').collect();
    let pairs = pairs(&lines, code);
    for &(k, m) in &pairs {
        seen.add(&fold(lines[k]), &fold(&code[m]));
    }
    pairs
        .into_iter()
        .filter(|&(k, m)| fold(lines[k]) != fold(&code[m]))
        .filter_map(|(k, m)| Some((k as u32, repair(lines[k], &code[m], seen)?)))
        .collect()
}

/// `md` with each `(line, text)` of `fixes` in place.
pub fn apply(md: &str, fixes: &[(u32, String)]) -> String {
    if fixes.is_empty() {
        return md.to_string();
    }
    let mut lines: Vec<&str> = md.split('\n').collect();
    for (k, text) in fixes {
        if let Some(line) = lines.get_mut(*k as usize) {
            *line = text;
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: [&str; 6] = [
        "let first = text.search(/\\S/);",
        "let Second = Sum(list[0], list[1], 0, 0);",
        "if (Size > 0) { return Second[Size]; }",
        "for (let k = 0; k < Size; k++) {",
        "  O.push(OUT[k], ONE[k] * TOOL(k));",
        "}",
    ];

    /// What comes of `read` when the PDF has `pdf`.
    fn fixed(read: &[&str], pdf: &[&str]) -> Vec<String> {
        let md = format!("Prose.\n\n```js\n{}\n```", read.join("\n"));
        let code: Vec<String> = pdf.iter().map(|l| l.trim().to_string()).collect();
        let got = apply(&md, &corrections(&md, &code, &mut Evidence::default()));
        let lines: Vec<String> = got.split('\n').map(str::to_string).collect();
        lines[3..lines.len() - 1].to_vec()
    }

    fn with(at: usize, line: &'static str) -> Vec<&'static str> {
        let mut out = CODE.to_vec();
        out[at] = line;
        out
    }

    #[test]
    fn misread_characters_are_put_right_and_spaces_stay() {
        for (at, read) in [
            (0, "let first = text.search(/\\s/);"),
            (1, "let Second = Sum(list[0], list[1, 0, 0);"),
            (2, "if (Size > 0) { return Second[[Size]; }"),
            (4, "  0.push(OUT[k], ONE[k] * TOOL(k));"),
        ] {
            assert_eq!(fixed(&with(at, read), &CODE), CODE, "{read}");
        }
    }

    #[test]
    fn a_line_is_corrected_whole_or_not_at_all() {
        // `~` is never seen to agree, so the bracket is not put right either.
        let read = with(1, "let Second = Sum(list[0], list[1, 0, 0);");
        let pdf = with(1, "let Second = ~Sum(list[0], list[1], 0, 0);");
        assert_eq!(fixed(&read, &pdf), read);
    }

    #[test]
    fn a_correction_is_spaced_as_it_is_drawn() {
        let more = [
            "say(\"{Size}\", k);",
            "say(\"{k}\", Size, k);",
            "say(\"{O}\", k);",
        ];
        let pdf: Vec<&str> = CODE
            .into_iter()
            .chain(more)
            .chain(["say(\"now: {Size}\");"])
            .collect();
        let mut read = pdf.clone();
        read[9] = "say(\"now: {}\", Size);";
        assert_eq!(fixed(&read, &pdf), pdf);
    }

    #[test]
    fn a_pdf_that_leaves_a_character_out_is_not_believed() {
        let read = ["a = b * c;", "d = e * f * a;", "g = d * b;", "h = g * a;"];
        let pdf = read.map(|l| l.replace('*', ""));
        assert_eq!(fixed(&read, &pdf.each_ref().map(|l| l.as_str())), read);
    }

    #[test]
    fn a_font_stored_wrongly_is_not_believed() {
        let pdf = CODE.map(|l| l.replace('S', "5").replace('k', "x"));
        assert_eq!(fixed(&CODE, &pdf.each_ref().map(|l| l.as_str())), CODE);
    }

    #[test]
    fn line_numbers_and_cut_words_are_left_out() {
        let pdf = with(3, "10 for (let k = 0; k < Size; k++) {");
        assert_eq!(fixed(&CODE, &pdf), CODE);
        let read = with(2, "if (Size > 0) { return Second[Size]; } first");
        assert_eq!(fixed(&read, &CODE), read);
    }

    #[test]
    fn a_line_with_a_large_difference_is_another_line() {
        let read = with(4, "  0.push(OUT[k], ONE[k] * TOOL(k)); // k");
        let pdf = with(4, "  O.push(OUT[k], ONE[k] * TOOL(k)); list");
        assert_eq!(fixed(&read, &pdf), read);
    }

    #[test]
    fn a_quote_keeps_its_kind() {
        let read = ["a = 'one' + 'two'", "b = 'one' + `two", "c = 'two' + 'one'"];
        let pdf = [
            "a = ’one’ + ’two’",
            "b = ’one’ + ‘two‘",
            "c = ’two’ + ’one’",
        ];
        assert_eq!(fixed(&read, &pdf), read);
    }

    #[test]
    fn evidence_grows_over_the_document() {
        let page = "```\nlet k_a = 1;\n```";
        let code = ["let ka = 1;".to_string()];
        let (mut seen, more) = (Evidence::default(), CODE.map(str::to_string));
        // `_` has never agreed, so nothing says which of the two is right.
        assert!(corrections(page, &code, &mut seen).is_empty());
        let md = format!("```\n{}\n```", ["k_b = k_c;", "k_d = k_e;"].join("\n"));
        corrections(&md, &["k_b = k_c;".into(), "k_d = k_e;".into()], &mut seen);
        corrections(&format!("```\n{}\n```", CODE.join("\n")), &more, &mut seen);
        let page = "```\nlet ka = 1;\n```";
        let got = corrections(page, &["let k_a = 1;".to_string()], &mut seen);
        assert_eq!(got, [(1, "let k_a = 1;".to_string())]);
    }

    #[test]
    fn only_fenced_code_changes() {
        let code = CODE.map(str::to_string);
        for md in [CODE.join("\n"), String::new(), format!("```\n{}", CODE[0])] {
            assert!(corrections(&md, &code, &mut Evidence::default()).is_empty());
        }
    }
}
