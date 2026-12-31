//! Code indentation measured from the PDF.
//!
//! A model reads one page at a time, so code that carries on from the page
//! before often comes back pushed to the left margin. A digital PDF says where
//! each character sits, and code is set in a font whose characters are all one
//! width, so a line's indent is (its start - the code's margin) / that width.
//! The words are not touched here (see `misread`): only the spaces in front of a line change, and
//! only in fenced code whose lines are found on the PDF page. A scan has no
//! characters, so nothing changes there.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::rc::Rc;

/// The share of a fence's lines that must be found on the PDF page.
const MIN_MATCH: f32 = 0.8;
/// How alike two lines must be to be the same line misread.
const ALIKE: f32 = 0.85;
/// The space between code and a note beside it, in characters.
const APART: f32 = 2.0;
/// How far apart two lines of one listing can be, in lines: enough for an
/// empty line, too little for a line of prose with space around it.
const EMPTY_LINE: f32 = 2.5;
/// The same where all that is between them starts this many characters to
/// their right, as only a note does. Listings leave space for those.
const NOTE_SPACE: f32 = 4.0;
const NOTE_RIGHT: f32 = 10.0;

/// A drawn character: its origin in points (`y` downwards) and its font.
#[derive(Debug, Clone)]
pub struct Glyph {
    pub c: char,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub font: Rc<str>,
}

/// What holds for a whole PDF, from a sample of its pages.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    /// The fixed-width fonts, and a character's width at size 1.
    mono: HashMap<String, f32>,
    /// Where code starts, right of where prose does.
    offset: Option<f32>,
    /// The height of the running head.
    head: Option<f32>,
}

#[derive(Debug, Clone)]
struct Line {
    y: f32,
    x: f32,
    text: String,
    /// The text of a line of code with the spaces between its characters.
    spaced: String,
    /// The character width, for a line of code.
    code: Option<f32>,
}

/// A listing's lines of code, and whether it holds the page's first or last line.
struct Block<'a> {
    lines: Vec<&'a Line>,
    first: bool,
    last: bool,
}

/// The most common value; of equals, the first seen.
fn mode<T: Eq + Hash + Copy>(values: impl IntoIterator<Item = T>) -> Option<T> {
    let mut counts: HashMap<T, (usize, usize)> = HashMap::new();
    for (at, v) in values.into_iter().enumerate() {
        counts.entry(v).or_insert((0, at)).0 += 1;
    }
    counts
        .into_iter()
        .max_by_key(|&(_, (n, at))| (n, std::cmp::Reverse(at)))
        .map(|(v, _)| v)
}

/// `line` as it is compared: no spaces, and one spelling for the quotes,
/// dashes and ligatures that a PDF and a model write differently.
pub(super) fn key(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            c if c.is_whitespace() => {}
            '−' | '–' => out.push('-'),
            '’' | '‘' => out.push('\''),
            '“' | '”' => out.push('"'),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            '…' => out.push_str("..."),
            c => out.push(c),
        }
    }
    out
}

/// The runs `a` and `b` share, in order, longest first (Python's difflib):
/// `(start in a, start in b, length)`.
pub(super) fn shared<T: Eq + Hash>(a: &[T], b: &[T]) -> Vec<(usize, usize, usize)> {
    let mut at: HashMap<&T, Vec<usize>> = HashMap::new();
    for (j, v) in b.iter().enumerate() {
        at.entry(v).or_default().push(j);
    }
    let mut out = Vec::new();
    let mut todo = vec![(0, a.len(), 0, b.len())];
    while let Some((alo, ahi, blo, bhi)) = todo.pop() {
        let mut best = (alo, blo, 0);
        let mut runs: HashMap<usize, usize> = HashMap::new();
        for (i, v) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next = HashMap::new();
            for &j in at.get(v).into_iter().flatten() {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let n = 1 + j
                    .checked_sub(1)
                    .and_then(|p| runs.get(&p))
                    .copied()
                    .unwrap_or(0);
                next.insert(j, n);
                if n > best.2 {
                    best = (i + 1 - n, j + 1 - n, n);
                }
            }
            runs = next;
        }
        let (i, j, n) = best;
        if n > 0 {
            out.push(best);
            todo.push((alo, i, blo, j));
            todo.push((i + n, ahi, j + n, bhi));
        }
    }
    out.sort_unstable();
    out
}

fn alike(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let same: usize = shared(&a, &b).iter().map(|r| r.2).sum();
    2.0 * same as f32 > ALIKE * (a.len() + b.len()) as f32
}

/// The width all of a font's characters have, given the steps from one to the
/// next, or None if they differ.
fn fixed_width(steps: &mut Vec<f32>) -> Option<f32> {
    if steps.len() < 30 {
        return None;
    }
    steps.sort_by(f32::total_cmp);
    // Spaces are left out of the glyphs, so some steps are two characters wide.
    let usual = steps[steps.len() / 2];
    steps.retain(|s| *s < 1.5 * usual);
    // A justified line spreads its characters a little.
    let usual = steps[steps.len() / 2];
    let near: Vec<f32> = steps
        .iter()
        .copied()
        .filter(|s| (s - usual).abs() < 0.025)
        .collect();
    (near.len() * 10 >= steps.len() * 9).then(|| near.iter().sum::<f32>() / near.len() as f32)
}

impl Layout {
    /// From some of the PDF's pages.
    pub fn of(pages: &[Vec<Glyph>]) -> Layout {
        let mut advances: HashMap<&str, Vec<f32>> = HashMap::new();
        for p in pages.iter().flat_map(|p| p.windows(2)) {
            let (a, b) = (&p[0], &p[1]);
            // Digits are of one width in most fonts.
            if a.c.is_alphanumeric()
                && b.c.is_alphanumeric()
                && (a.c.is_alphabetic() || b.c.is_alphabetic())
                && a.font == b.font
                && (a.y - b.y).abs() < 0.1
                && b.x > a.x
                && a.size > 0.0
            {
                let step = (b.x - a.x) / a.size;
                advances.entry(&a.font).or_default().push(step);
            }
        }
        let mono = advances
            .into_iter()
            .filter_map(|(font, mut steps)| Some((font.to_string(), fixed_width(&mut steps)?)))
            .collect();
        let head = mode(pages.iter().filter_map(|p| {
            let top = p.iter().map(|g| g.y).reduce(f32::min)?;
            Some(top.round() as i32)
        }))
        .map(|y| y as f32);
        let mut layout = Layout {
            mono,
            offset: None,
            head,
        };
        if layout.mono.is_empty() {
            return layout;
        }
        layout.offset = mode(pages.iter().flat_map(|p| {
            let lines = layout.lines(p);
            let body = body(&lines);
            blocks(&lines)
                .iter()
                .filter(|b| !b.first)
                .filter_map(|b| Some((left(&b.lines) - body?).round() as i32))
                .collect::<Vec<_>>()
        }))
        .map(|x| x as f32);
        layout
    }

    /// Whether the PDF has code this can measure.
    pub fn has_code(&self) -> bool {
        !self.mono.is_empty()
    }

    /// A row's code and the notes beside it, left to right.
    fn parts<'a, 'g>(&self, row: &'a [&'g Glyph]) -> Vec<&'a [&'g Glyph]> {
        let width = |g: &Glyph| self.mono.get(&*g.font).map(|w| w * g.size);
        row.chunk_by(|a, b| match (width(a), width(b)) {
            (Some(w), None) | (None, Some(w)) => b.x - a.x < (1.0 + APART) * w,
            _ => true,
        })
        .collect()
    }

    /// The page's lines, top to bottom, without its running head and number.
    fn lines(&self, page: &[Glyph]) -> Vec<Line> {
        let mut rows: Vec<(f32, Vec<&Glyph>)> = Vec::new();
        for g in page {
            // Characters come in reading order, so the row is a recent one. Some
            // sit off the baseline (a code font's `*` can be a quarter of its
            // size away), and lines are at least a whole size apart.
            let near = |r: &&mut (f32, Vec<_>)| (r.0 - g.y).abs() < 0.35 * g.size;
            match rows.iter_mut().rev().find(near) {
                Some(row) => row.1.push(g),
                None => rows.push((g.y, vec![g])),
            }
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut lines: Vec<Line> = rows
            .into_iter()
            .flat_map(|(y, mut row)| {
                row.sort_by(|a, b| a.x.total_cmp(&b.x));
                self.parts(&row)
                    .into_iter()
                    .map(|part| (y, part.to_vec()))
                    .collect::<Vec<_>>()
            })
            .map(|(y, row)| {
                let mono = |g: &Glyph| self.mono.get(&*g.font).map(|w| w * g.size);
                let fixed = row.iter().filter(|g| mono(g).is_some()).count();
                let code = mono(row[0]).filter(|&w| w > 0.0 && fixed * 10 >= row.len() * 9);
                let mut spaced = String::new();
                if let Some(w) = code {
                    let mut last = row[0].x - w;
                    for g in &row {
                        let steps = ((g.x - last) / w).round() as usize;
                        spaced.extend(std::iter::repeat_n(' ', steps.saturating_sub(1)));
                        spaced.push(g.c);
                        last = g.x;
                    }
                }
                Line {
                    y,
                    x: row[0].x,
                    text: row.iter().map(|g| g.c).collect(),
                    spaced,
                    code,
                }
            })
            .collect();
        let mut gaps: Vec<f32> = lines.windows(2).map(|p| p[1].y - p[0].y).collect();
        gaps.sort_by(f32::total_cmp);
        if let Some(head) = self.head
            && lines.len() > 2
            && lines[0].code.is_none()
            && (lines[0].y - head).abs() < 3.0
            && lines[1].y - lines[0].y > 1.25 * gaps[gaps.len() / 2]
        {
            lines.remove(0);
        }
        while lines
            .last()
            .is_some_and(|l| l.code.is_none() && l.text.chars().count() < 6)
        {
            lines.pop();
        }
        lines
    }

    /// The page's lines of code, top to bottom, spaced as they are drawn.
    pub fn code_lines(&self, page: &[Glyph]) -> Vec<String> {
        let code = self.lines(page).into_iter().filter(|l| l.code.is_some());
        code.map(|l| l.spaced).collect()
    }

    /// Each code line of `page`: how it is compared, and its indent in
    /// characters (None when it can't be told). `before` is the pages ahead of
    /// it, nearest first; the second faces the same way as `page`.
    fn code(&self, page: &[Glyph], before: &[Vec<Glyph>]) -> Vec<(String, Option<usize>)> {
        let lines = self.lines(page);
        let mut out = Vec::new();
        for block in blocks(&lines) {
            let mut margin = Some(left(&block.lines));
            if block.first
                && before.first().is_some_and(|p| {
                    let lines = self.lines(p);
                    blocks(&lines).last().is_some_and(|b| b.last)
                })
            {
                // Carried on from the page before: every line here may be
                // indented, so the margin comes from where prose starts.
                let prose = body(&lines).or_else(|| body(&self.lines(before.get(1)?)));
                margin = prose.zip(self.offset).map(|(b, o)| {
                    let usual = b + o;
                    let here = left(&block.lines);
                    if usual < here + 1.0 { usual } else { here }
                });
            }
            for l in block.lines {
                let indent = margin.zip(l.code).and_then(|(m, w)| {
                    let n = (l.x - m) / w;
                    ((n - n.round()).abs() < 0.25).then(|| n.round().max(0.0) as usize)
                });
                out.push((key(&l.text), indent));
            }
        }
        out
    }

    /// The lines of `md` whose indent the PDF corrects: `(line, spaces)`.
    pub fn corrections(&self, md: &str, page: &[Glyph], before: &[Vec<Glyph>]) -> Vec<(u32, u32)> {
        let code = self.code(page, before);
        if code.is_empty() {
            return Vec::new();
        }
        let lines: Vec<&str> = md.split('\n').collect();
        let mut out = Vec::new();
        for (open, close) in fences(&lines) {
            let base = width(lines[open]);
            let at: Vec<usize> = (open + 1..close)
                .filter(|&k| !lines[k].trim().is_empty())
                .collect();
            for (k, n) in fence(&lines, &at, &code) {
                if width(lines[k]) != base + n {
                    out.push((k as u32, (base + n) as u32));
                }
            }
        }
        out
    }
}

/// The new indents of one fence's lines (`at`), or none if the PDF doesn't
/// have them.
fn fence(lines: &[&str], at: &[usize], code: &[(String, Option<usize>)]) -> Vec<(usize, usize)> {
    let ours: Vec<String> = at.iter().map(|&k| key(lines[k])).collect();
    let theirs: Vec<String> = code.iter().map(|c| c.0.clone()).collect();
    let mut runs = shared(&ours, &theirs);
    let mut found: BTreeMap<usize, Option<usize>> = BTreeMap::new();
    runs.push((ours.len(), theirs.len(), 0));
    let (mut a, mut b) = (0, 0);
    for (i, j, n) in runs {
        // Lines between two runs: the same ones misread, some perhaps missing.
        // With as many on both sides, each can only be its opposite.
        let even = i - a == j - b;
        let mut from = b;
        for k in a..i {
            let mut across = if even {
                b + k - a..b + k - a + 1
            } else {
                from..j
            };
            if let Some(m) = across.find(|&m| alike(&ours[k], &theirs[m])) {
                found.insert(at[k], code[m].1);
                from = m + 1;
            }
        }
        for k in 0..n {
            found.insert(at[i + k], code[j + k].1);
        }
        (a, b) = (i + n, j + n);
    }
    if at.is_empty() || (found.len() as f32) < MIN_MATCH * at.len() as f32 {
        return Vec::new();
    }
    let Some(found) = found
        .into_iter()
        .map(|(k, n)| Some((k, n?)))
        .collect::<Option<BTreeMap<_, _>>>()
    else {
        return Vec::new();
    };
    let mut shift = 0;
    at.iter()
        .map(|&k| {
            let was = width(lines[k]);
            let now = if let Some(&n) = found.get(&k) {
                shift = n as i64 - was as i64;
                n
            } else if let Some((_, &n)) = found
                .iter()
                .filter(|&(&j, _)| width(lines[j]) == was)
                .min_by_key(|&(&j, _)| j.abs_diff(k))
            {
                // Not on the PDF page: as the nearest line that was as deep.
                n
            } else {
                (was as i64 + shift).max(0) as usize
            };
            (k, now)
        })
        .collect()
}

/// The indent of `line` in columns, a tab stopping at every fourth.
fn width(line: &str) -> usize {
    let mut n = 0;
    for c in line.chars() {
        match c {
            ' ' => n += 1,
            '\t' => n += 4 - n % 4,
            _ => break,
        }
    }
    n
}

/// The closed code fences: the lines that open and close each.
pub(super) fn fences(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < lines.len() {
        let line = lines[k].trim_start_matches([' ', '\t']);
        if let Some(mark) = ["```", "~~~"].into_iter().find(|m| line.starts_with(m))
            && let Some(n) = lines[k + 1..].iter().position(|l| l.trim() == mark)
        {
            out.push((k, k + 1 + n));
            k += n + 1;
        }
        k += 1;
    }
    out
}

fn left(lines: &[&Line]) -> f32 {
    lines.iter().map(|l| l.x).fold(f32::INFINITY, f32::min)
}

/// Where the page's prose starts.
fn body(lines: &[Line]) -> Option<f32> {
    mode(
        lines
            .iter()
            .filter(|l| l.code.is_none() && l.text.chars().count() > 25)
            .map(|l| l.x.round() as i32),
    )
    .map(|x| x as f32)
}

/// The page's listings. A note beside one doesn't end it: there is no room
/// for prose between the lines of code above and below the note.
fn blocks(lines: &[Line]) -> Vec<Block<'_>> {
    let code: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].code.is_some())
        .collect();
    let mut steps: Vec<f32> = code
        .windows(2)
        .map(|p| lines[p[1]].y - lines[p[0]].y)
        .filter(|&s| s > 0.0)
        .collect();
    steps.sort_by(f32::total_cmp);
    let step = steps.get(steps.len() / 2).copied().unwrap_or(0.0);
    let together = |a: usize, b: usize| {
        let (above, below) = (&lines[a], &lines[b]);
        let right = above.x.max(below.x) + NOTE_RIGHT * above.code.unwrap_or(0.0);
        let most = if lines[a + 1..b].iter().all(|l| l.x > right) {
            NOTE_SPACE
        } else {
            EMPTY_LINE
        };
        b == a + 1 || below.y - above.y <= most * step
    };
    code.chunk_by(|&a, &b| together(a, b))
        .map(|run| Block {
            lines: run.iter().map(|&i| &lines[i]).collect(),
            first: run[0] == 0,
            last: run[run.len() - 1] + 1 == lines.len(),
        })
        .collect()
}

/// `md` with each `(line, spaces)` of `indents` in place. Lines keep their
/// number and everything after their leading spaces.
pub fn apply(md: &str, indents: &[(u32, u32)]) -> String {
    if indents.is_empty() {
        return md.to_string();
    }
    let mut next = indents.iter().peekable();
    let mut out = String::with_capacity(md.len() + 4 * indents.len());
    for (k, line) in md.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
        }
        match next.next_if(|&&(at, _)| at as usize == k) {
            Some(&(_, n)) => {
                out.extend(std::iter::repeat_n(' ', n as usize));
                out.push_str(line.trim_start_matches([' ', '\t']));
            }
            None => out.push_str(line),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of text at `x`, `y`: code (6 points a character) or prose.
    fn line(out: &mut Vec<Glyph>, y: f32, x: f32, text: &str, code: bool) {
        let font: Rc<str> = if code { "Mono" } else { "Serif" }.into();
        let mut at = x;
        for c in text.chars() {
            if c != ' ' {
                out.push(Glyph {
                    c,
                    x: at,
                    y,
                    size: 10.0,
                    font: font.clone(),
                });
            }
            at += if code {
                6.0
            } else {
                3.0 + (c as u32 % 5) as f32
            };
        }
    }

    const PROSE: &str = "Some prose that is long enough to show the margin of the page.";

    fn page(code: &[&str], prose_first: bool) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut y = 100.0;
        if prose_first {
            line(&mut out, y, 72.0, PROSE, false);
            y += 12.0;
        }
        for l in code {
            let n = width(l);
            line(&mut out, y, 80.0 + 6.0 * n as f32, l.trim_start(), true);
            y += 12.0;
        }
        if !prose_first {
            line(&mut out, y, 72.0, PROSE, false);
        }
        out
    }

    const START: [&str; 3] = [
        "class Markov:",
        "    def process(self, word):",
        "        run()",
    ];
    const REST: [&str; 4] = [
        "        if len(self.prefix) < order:",
        "            self.prefix += (word,)",
        "            return",
        "        self.shift(word)",
    ];

    fn book() -> (Layout, Vec<Glyph>, Vec<Vec<Glyph>>) {
        let (one, two) = (page(&START, true), page(&REST, false));
        (Layout::of(&[one.clone(), two.clone()]), two, vec![one])
    }

    fn fixed(md: &str) -> String {
        let (layout, two, before) = book();
        apply(md, &layout.corrections(md, &two, &before))
    }

    /// `code` as it should be read, set beside notes: `(x, y, text)`.
    fn noted(code: &[&str], notes: &[(f32, f32, &str)]) -> String {
        let mut p = page(code, true);
        for &(x, y, text) in notes {
            line(&mut p, y, x, text, false);
        }
        let layout = Layout::of(&[page(&START, true), page(&REST, false)]);
        let md = format!("```python\n{}\n```", code.join("\n"));
        apply(&md, &layout.corrections(&md, &p, &[]))
    }

    #[test]
    fn a_note_between_lines_of_code_does_not_end_the_listing() {
        let code = [START[0], START[1], START[2], REST[0], REST[1]];
        // The code is at y 112, 124, 136, 148 and 160.
        let notes = [(400.0, 130.0, "Runs it"), (20.0, 142.0, "Checks it")];
        let want = format!("```python\n{}\n```", code.join("\n"));
        assert_eq!(noted(&code, &notes), want);
    }

    #[test]
    fn a_note_on_the_same_row_as_code_is_not_part_of_it() {
        let code = [START[0], START[1], START[2], REST[0], REST[1]];
        let want = format!("```python\n{}\n```", code.join("\n"));
        for x in [20.0, 400.0] {
            assert_eq!(noted(&code, &[(x, 112.0, "The model")]), want);
        }
    }

    #[test]
    fn space_left_for_a_note_does_not_end_the_listing() {
        let mut p = page(&START, true);
        // The code ends at y 136.
        line(&mut p, 148.0, 300.0, "Then it goes on", false);
        line(&mut p, 160.0, 300.0, "with the prefix", false);
        line(&mut p, 172.0, 128.0, REST[0].trim(), true);
        line(&mut p, 184.0, 152.0, REST[1].trim(), true);
        let layout = Layout::of(&[page(&START, true), page(&REST, false)]);
        let md = format!("```\n{}\n{}\n{}\n```", START.join("\n"), REST[0], REST[1]);
        assert_eq!(layout.corrections(&md, &p, &[]), []);
    }

    #[test]
    fn a_page_number_in_digits_of_one_width_is_not_code() {
        let digits = |page: &mut Vec<Glyph>| {
            let from = page.len();
            line(page, 40.0, 20.0, "1234567890", true);
            for g in &mut page[from..] {
                g.font = "Digits".into();
            }
            line(page, 40.0, 200.0, "The running head", false);
        };
        let (mut one, mut two) = (page(&START, true), page(&REST, false));
        digits(&mut one);
        digits(&mut two);
        let layout = Layout::of(&[one.clone(), two.clone(), one.clone(), two.clone()]);
        let md = format!("```\n{}\n```", REST.join("\n"));
        assert_eq!(layout.corrections(&md, &two, &[one]), []);
    }

    #[test]
    fn code_after_a_line_of_prose_has_its_own_margin() {
        let mut p = page(&["one_call()", "two_calls()"], true);
        line(&mut p, 154.0, 90.0, "Then, in a list:", false);
        line(&mut p, 178.0, 104.0, "nested_call()", true);
        line(&mut p, 190.0, 104.0, "nested_again()", true);
        let layout = Layout::of(&[page(&START, true), page(&REST, false)]);
        let md = "```\nnested_call()\nnested_again()\n```";
        assert_eq!(layout.corrections(md, &p, &[]), []);
    }

    #[test]
    fn code_carried_over_a_page_gets_its_indent_back() {
        let md = "```python\nif len(self.prefix) < order:\n    self.prefix += (word,)\nreturn\nself.shift(word)\n```\n\nSome prose.";
        assert_eq!(
            fixed(md),
            format!("```python\n{}\n```\n\nSome prose.", REST.join("\n"))
        );
    }

    #[test]
    fn a_misread_line_keeps_its_words_and_an_unknown_one_follows_its_fellows() {
        let md = "```\nif len(self.prefix) < 0rder:\n    self.prefix += (word,)\n    return\n    print(1)\nself.shift(word)\n```";
        let want = "```\n        if len(self.prefix) < 0rder:\n            self.prefix += (word,)\n            return\n            print(1)\n        self.shift(word)\n```";
        assert_eq!(fixed(md), want);
    }

    #[test]
    fn a_misread_line_next_to_a_skipped_one_is_still_found() {
        let md = "```\nself.prefix += (word,}\nreturn\nself.shift(word)\n```";
        let want = "```\n            self.prefix += (word,}\n            return\n        self.shift(word)\n```";
        let (layout, two, before) = book();
        // Two of three lines are found as they are, so without the misread one
        // the fence would be left alone.
        assert_eq!(apply(md, &layout.corrections(md, &two, &before)), want);
    }

    #[test]
    fn code_the_pdf_does_not_have_is_left_alone() {
        for md in [
            "```\nsomething else\n  entirely\n```",
            "if len(self.prefix) < order:\n    return",
            "```\nif len(self.prefix) < order:",
            "",
        ] {
            assert_eq!(fixed(md), md);
        }
    }

    #[test]
    fn a_character_off_the_baseline_stays_in_its_line() {
        let (layout, mut two, before) = book();
        for g in two.iter_mut().filter(|g| g.c == '+') {
            g.y -= 2.5;
        }
        let md = "```\nif len(self.prefix) < order:\nself.prefix += (word,)\nreturn\nself.shift(word)\n```";
        let got = apply(md, &layout.corrections(md, &two, &before));
        assert_eq!(got, format!("```\n{}\n```", REST.join("\n")));
    }

    #[test]
    fn a_page_without_characters_changes_nothing() {
        let layout = Layout::of(&[Vec::new()]);
        assert!(!layout.has_code());
        assert!(layout.corrections("```\na\n```", &[], &[]).is_empty());
    }

    #[test]
    fn a_fence_in_a_list_keeps_the_lists_indent() {
        let md = "- a\n\n  ```\n  if len(self.prefix) < order:\n      self.prefix += (word,)\n      return\n  self.shift(word)\n  ```";
        let got = fixed(md);
        assert!(got.contains("\n          if len(self.prefix) < order:\n"));
        assert!(got.ends_with("\n  ```"));
    }

    #[test]
    fn a_spread_code_font_between_spaces_is_fixed_width() {
        // Gaps across spaces, and steps that vary by 2% of the size.
        let mut p = Vec::new();
        line(&mut p, 100.0, 80.0, &"let x = value in ".repeat(6), true);
        for (k, g) in p.iter_mut().enumerate() {
            g.x += if k % 2 == 0 { 0.05 } else { -0.05 };
        }
        let width = Layout::of(&[p]).mono["Mono"];
        assert!((width - 0.6).abs() < 0.01, "{width}");
    }

    #[test]
    fn proportional_fonts_are_not_code() {
        let mut p = Vec::new();
        line(&mut p, 100.0, 72.0, PROSE, false);
        assert!(!Layout::of(&[p]).has_code());
    }
}
