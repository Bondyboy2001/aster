//! Display equations taken from a second reading of the page.
//!
//! Chandra is the best at a page as a whole, and Xiaomi-OCR at its equations:
//! on 975 dense ones from 47 papers, 9% of Chandra's had a real mistake and
//! 4.5% did with Xiaomi's in their place. The two readings are matched in
//! order by their symbols, so how a model spaces, splits or spells an equation
//! doesn't count, and an equation is replaced only where the two are clearly
//! the same one. Everything else on the page stays Chandra's.

use std::collections::BTreeMap;

use super::indent::{fences, shared};

/// How alike two equations must be to be the same one.
const ALIKE: f32 = 0.7;
/// An equation that would lose this many symbols in a row is left alone: that
/// is a piece of it missing, not a misreading.
const PIECE: usize = 10;
/// The most equations that one of the other reading's is split into.
const SPLIT: usize = 8;

/// Spacing, sizes, upright text and layout: not part of what is said.
const DROP: &[&str] = &[
    "\\left",
    "\\right",
    "\\middle",
    "\\big",
    "\\Big",
    "\\bigg",
    "\\Bigg",
    "\\bigl",
    "\\bigr",
    "\\Bigl",
    "\\Bigr",
    "\\biggl",
    "\\biggr",
    "\\Biggl",
    "\\Biggr",
    "\\bigm",
    "\\Bigm",
    "\\biggm",
    "\\displaystyle",
    "\\textstyle",
    "\\scriptstyle",
    "\\limits",
    "\\nolimits",
    "\\quad",
    "\\qquad",
    "\\,",
    "\\;",
    "\\:",
    "\\!",
    "\\>",
    "\\ ",
    "\\nonumber",
    "\\notag",
    "\\mathrm",
    "\\rm",
    "\\text",
    "\\textrm",
    "\\operatorname",
    "\\operatorname*",
    "\\mathit",
    "\\mathop",
    "\\mathbin",
    "\\mathrel",
    "\\mathord",
    "\\mathopen",
    "\\mathclose",
    "\\mathpunct",
    "\\hline",
    "&",
    "\\\\",
    "~",
    "\\mathstrut",
    "\\strut",
    "\\textnormal",
    "\\mbox",
    "\\hfill",
    "\\textit",
    "\\it",
    "\\substack",
    "\\boxed",
    "\\smash",
    "\\phantom",
    "\\cr",
    "\\mathsf",
    "\\sf",
];

/// Commands that draw the same thing, or nearly.
const SAME: &[(&str, &str)] = &[
    ("\\square", "\\Box"),
    ("\\le", "\\leq"),
    ("\\ge", "\\geq"),
    ("\\ne", "\\neq"),
    ("\\to", "\\rightarrow"),
    ("\\gets", "\\leftarrow"),
    ("\\mid", "|"),
    ("\\vert", "|"),
    ("\\lvert", "|"),
    ("\\rvert", "|"),
    ("\\|", "‖"),
    ("\\Vert", "‖"),
    ("\\lVert", "‖"),
    ("\\rVert", "‖"),
    ("\\parallel", "‖"),
    ("\\lbrace", "\\{"),
    ("\\rbrace", "\\}"),
    ("\\lbrack", "["),
    ("\\rbrack", "]"),
    ("\\ast", "*"),
    ("\\star", "*"),
    ("\\epsilon", "\\varepsilon"),
    ("\\phi", "\\varphi"),
    ("\\dfrac", "\\frac"),
    ("\\tfrac", "\\frac"),
    ("\\cfrac", "\\frac"),
    ("\\dotsc", "\\dots"),
    ("\\dotsb", "\\dots"),
    ("\\ldots", "\\dots"),
    ("\\cdots", "\\dots"),
    ("\\dotsm", "\\dots"),
    ("\\dotsi", "\\dots"),
    ("\\bm", "\\mathbf"),
    ("\\boldsymbol", "\\mathbf"),
    ("\\pmb", "\\mathbf"),
    ("\\bf", "\\mathbf"),
    ("\\widehat", "\\hat"),
    ("\\widetilde", "\\tilde"),
    ("\\overline", "\\bar"),
    ("\\lnot", "\\neg"),
    ("\\land", "\\wedge"),
    ("\\lor", "\\vee"),
    ("\\colon", ":"),
    ("\\emptyset", "\\varnothing"),
    ("\\backslash", "\\setminus"),
    ("\\Longrightarrow", "\\Rightarrow"),
    ("\\implies", "\\Rightarrow"),
    ("\\iff", "\\Leftrightarrow"),
    ("\\Longleftrightarrow", "\\Leftrightarrow"),
    ("\\longrightarrow", "\\rightarrow"),
    ("\\longmapsto", "\\mapsto"),
    ("\\prime", "'"),
    ("\\intop", "\\int"),
    ("\\triangle", "\\Delta"),
    ("\\mathscr", "\\mathcal"),
    ("\\varUpsilon", "\\Upsilon"),
    ("\\leqslant", "\\leq"),
    ("\\geqslant", "\\geq"),
    ("\\hslash", "\\hbar"),
    ("\\dag", "\\dagger"),
    ("\\bullet", "\\cdot"),
];

/// Functions, which some models spell out.
const NAMES: &[&str] = &[
    "log", "ln", "exp", "sin", "cos", "tan", "sinh", "cosh", "tanh", "cot", "sec", "csc", "arcsin",
    "arccos", "arctan", "max", "min", "sup", "inf", "lim", "limsup", "liminf", "det", "dim", "ker",
    "deg", "gcd", "Pr", "arg", "hom",
];

/// Commands with one argument, and with two.
const ONE: &[&str] = &[
    "\\sqrt",
    "\\hat",
    "\\bar",
    "\\tilde",
    "\\vec",
    "\\dot",
    "\\ddot",
    "\\underline",
    "\\overbrace",
    "\\underbrace",
    "\\xrightarrow",
    "\\mathbf",
    "\\mathbb",
    "\\mathcal",
    "\\mathfrak",
    "\\mathtt",
];
const TWO: &[&str] = &["\\frac", "\\binom", "\\overset", "\\underset", "\\stackrel"];

/// `tex` in pieces: a command, a character, or a run of space (as " ").
fn tokens(tex: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = tex;
    while let Some(c) = rest.chars().next() {
        let n = if c.is_whitespace() {
            let n = rest
                .find(|c: char| !c.is_whitespace())
                .unwrap_or(rest.len());
            out.push(" ");
            rest = &rest[n..];
            continue;
        } else if c == '\\' {
            let letters = rest[1..]
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(rest.len() - 1);
            if letters > 0 {
                1 + letters + usize::from(rest[1 + letters..].starts_with('*'))
            } else {
                1 + rest[1..].chars().next().map_or(0, char::len_utf8)
            }
        } else {
            c.len_utf8()
        };
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    out
}

/// Past any of `these` from `i` on.
fn past(t: &[&str], mut i: usize, these: &[&str]) -> usize {
    while t.get(i).is_some_and(|x| these.contains(x)) {
        i += 1;
    }
    i
}

/// Past the token or `{...}` that starts at `i`.
fn group(t: &[&str], i: usize) -> usize {
    if t.get(i) != Some(&"{") {
        return (i + 1).min(t.len());
    }
    let mut depth = 0;
    for (j, x) in t.iter().enumerate().skip(i) {
        match *x {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return j + 1;
        }
    }
    t.len()
}

const GAPS: &[&str] = &["\\quad", "\\qquad", "\\ ", "\\;", "&", "~"];

/// A printed equation number at `i`, such as `(3.7a)`, and what follows it.
fn number(t: &[&str], mut i: usize) -> Option<(String, usize)> {
    if ["\\text", "\\mathrm", "\\textrm"].contains(t.get(i)?) {
        i = past(t, i + 1, &[" "]);
        if t.get(i) != Some(&"{") {
            return None;
        }
        i += 1;
    }
    i = past(t, i, &[" "]);
    if t.get(i) != Some(&"(") {
        return None;
    }
    let close = i + t[i..].iter().position(|x| *x == ")")?;
    let n: String = t[i + 1..close]
        .iter()
        .filter(|x| **x != " ")
        .copied()
        .collect();
    let digits = n
        .strip_prefix(|c: char| c.is_ascii_uppercase())
        .unwrap_or(&n);
    let digits = digits
        .strip_suffix(|c: char| c.is_ascii_lowercase())
        .unwrap_or(digits);
    let numeric = digits.chars().all(|c| c.is_ascii_digit() || c == '.');
    (numeric && digits.ends_with(|c: char| c.is_ascii_digit())).then_some((n, close + 1))
}

/// `t` without the numbers printed at the starts and ends of its rows, and
/// those numbers.
fn unnumbered<'a>(t: &[&'a str]) -> (Vec<&'a str>, Vec<String>) {
    let mut out: Vec<&str> = Vec::new();
    let mut found = Vec::new();
    let mut i = 0;
    let mut row = true;
    while i < t.len() {
        if row && let Some((n, after)) = number(t, past(t, i, &[" ", "{"])) {
            let after = past(t, after, &[" ", "}"]);
            if t.get(after).is_some_and(|x| GAPS.contains(x)) {
                found.push(n);
                i = after;
                row = false;
                continue;
            }
        }
        if GAPS.contains(&t[i])
            && let Some((n, after)) = number(t, past(t, i + 1, &[" ", "{"]))
        {
            let after = past(t, after, &[" ", "}"]);
            if t.get(after).is_none_or(|x| ["\\\\", "\\end"].contains(x)) {
                found.push(n);
                i = after;
                continue;
            }
        }
        out.push(t[i]);
        // A row starts at the top, after `\\` and inside an environment.
        row = t[i] == "\\\\" || (row && t[i] == " ") || (t[i] == "}" && opens(&t[..=i]));
        i += 1;
    }
    (out, found)
}

/// Whether `t` ends in `\begin{aligned}` or `\begin{gathered}`.
fn opens(t: &[&str]) -> bool {
    t.iter()
        .rposition(|x| *x == "\\begin")
        .is_some_and(|at| ["{aligned}", "{gathered}"].contains(&t[at + 1..].concat().trim()))
}

/// The numbers given with `\tag`.
fn tags(t: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, x) in t.iter().enumerate() {
        if ["\\tag", "\\tag*"].contains(x) {
            let at = past(t, i + 1, &[" "]);
            let inner: String = t[at..group(t, at)].concat();
            out.push(
                inner
                    .chars()
                    .filter(|c| !c.is_whitespace() && !"{}()".contains(*c))
                    .collect(),
            );
        }
    }
    out
}

fn numbers(tex: &str) -> Vec<String> {
    let t = tokens(tex.trim());
    let mut out = tags(&t);
    out.extend(unnumbered(&t).1);
    out
}

/// The symbols of `tex` as they are compared.
fn symbols(tex: &str) -> Vec<String> {
    let all = tokens(tex.trim());
    let (t, _) = unnumbered(&all);
    let mut flat: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let x = t[i];
        let next = past(&t, i + 1, &[" "]);
        i = match x {
            " " => i + 1,
            "\\tag" | "\\tag*" | "\\label" | "\\hspace" | "\\hspace*" | "\\vspace"
            | "\\vspace*" => group(&t, next),
            "\\begin" | "\\end" => {
                let after = group(&t, next);
                let table = ["{array}", "{tabular}"].contains(&t[next..after].concat().as_str());
                let mut at = after;
                if table && x == "\\begin" {
                    let place = past(&t, at, &[" "]);
                    if t.get(place) == Some(&"[") {
                        at = place
                            + t[place..]
                                .iter()
                                .position(|x| *x == "]")
                                .map_or(0, |n| n + 1);
                    }
                    let columns = past(&t, at, &[" "]);
                    if t.get(columns) == Some(&"{") {
                        at = group(&t, columns);
                    }
                }
                at
            }
            "\\operatorname" if t.get(next) == Some(&"*") => next + 1,
            "\\\\" if t.get(next) == Some(&"[") => {
                next + t[next..]
                    .iter()
                    .position(|x| *x == "]")
                    .map_or(0, |n| n + 1)
            }
            "." | "," | ";"
                if t.get(past(&t, i + 1, &[" ", "&", "\\quad", "\\qquad"])) == Some(&"\\\\") =>
            {
                i + 1
            }
            x if DROP.contains(&x) => i + 1,
            "\\coloneqq" => {
                flat.extend([":", "="]);
                i + 1
            }
            x => {
                let x = SAME
                    .iter()
                    .find(|(from, _)| *from == x)
                    .map_or(x, |(_, to)| to);
                let name = x.strip_prefix('\\').map(|n| n.trim_end_matches('*'));
                match name.filter(|n| NAMES.contains(n)) {
                    Some(n) => flat.extend((0..n.len()).map(|k| &n[k..=k])),
                    None => flat.push(x),
                }
                i + 1
            }
        };
    }
    let mut out = Vec::new();
    structure(&flat, false, &mut out);
    // A number at the very end, with nothing to set it apart.
    let text: Vec<&str> = out.iter().map(String::as_str).collect();
    if let Some(open) = text.iter().rposition(|x| *x == "(")
        && open > 0
        && text.last() == Some(&")")
        && number(&text, open)
            .is_some_and(|(n, end)| end == text.len() && n.contains(|c: char| c.is_ascii_digit()))
    {
        out.truncate(open);
    }
    while out
        .last()
        .is_some_and(|x| [".", ",", ";"].contains(&x.as_str()))
    {
        out.pop();
    }
    out
}

/// One spelling for scripts (below, then above) and arguments (in braces).
fn structure(t: &[&str], script: bool, out: &mut Vec<String>) {
    let argument = |i: usize, out: &mut Vec<String>, script: bool| {
        let end = group(t, i);
        let inner = &t[i.min(end)..end];
        let inner = match inner {
            ["{", inner @ .., "}"] => inner,
            ["{", inner @ ..] => inner,
            inner => inner,
        };
        structure(inner, script, out);
        end
    };
    let mut i = 0;
    while i < t.len() {
        let x = t[i];
        if x == "_" || x == "^" || (x == "'" && !script) {
            let (mut below, mut above) = (Vec::new(), Vec::new());
            while i < t.len() && ["_", "^", "'"].contains(&t[i]) {
                if t[i] == "'" {
                    above.push("'".to_string());
                    i += 1;
                } else {
                    let to = if t[i] == "_" { &mut below } else { &mut above };
                    i = argument(i + 1, to, true);
                }
            }
            for (mark, inner) in [("_", below), ("^", above)] {
                if !inner.is_empty() {
                    out.extend([mark.to_string(), "{".to_string()]);
                    out.extend(inner);
                    out.push("}".to_string());
                }
            }
            continue;
        }
        let arguments = if ONE.contains(&x) {
            1
        } else if TWO.contains(&x) {
            2
        } else {
            0
        };
        i += 1;
        if arguments == 0 {
            if x != "{" && x != "}" {
                out.push(x.to_string());
            }
            continue;
        }
        out.push(x.to_string());
        if x == "\\sqrt"
            && t.get(i) == Some(&"[")
            && let Some(n) = t[i..].iter().position(|x| *x == "]")
        {
            out.extend(t[i..=i + n].iter().map(|x| x.to_string()));
            i += n + 1;
        }
        for _ in 0..arguments {
            out.push("{".to_string());
            i = argument(i, out, false);
            out.push("}".to_string());
        }
    }
}

/// Whether the braces, environments and `\left`s of `tex` are all closed.
fn balanced(tex: &str) -> bool {
    let t = tokens(tex);
    let mut depth = 0i32;
    let mut sides = 0i32;
    let mut open = Vec::new();
    for (i, x) in t.iter().enumerate() {
        match *x {
            "{" => depth += 1,
            "}" => depth -= 1,
            "\\left" => sides += 1,
            "\\right" => sides -= 1,
            "\\begin" | "\\end" => {
                let at = past(&t, i + 1, &[" "]);
                let name = t[at..group(&t, at)].concat();
                if *x == "\\begin" {
                    open.push(name);
                } else if open.pop() != Some(name) {
                    return false;
                }
            }
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0 && sides == 0 && open.is_empty()
}

/// A display equation: its first and last lines, and its LaTeX.
struct Equation {
    first: usize,
    last: usize,
    tex: String,
    symbols: Vec<String>,
}

/// The display equations of `md` that have their lines to themselves.
fn equations(md: &str) -> Vec<Equation> {
    let lines: Vec<&str> = md.split('\n').collect();
    let code = fences(&lines);
    let mut out = Vec::new();
    let mut k = 0;
    while k < lines.len() {
        if let Some(&(_, close)) = code.iter().find(|(open, _)| *open == k) {
            k = close + 1;
            continue;
        }
        let line = lines[k].trim();
        let marks = [("$$", "$$"), ("\\[", "\\]")];
        let Some((start, (_, end))) = marks
            .iter()
            .find_map(|m| Some((line.strip_prefix(m.0)?, *m)))
        else {
            k += 1;
            continue;
        };
        let mut tex = String::new();
        let mut last = None;
        for (j, line) in lines.iter().enumerate().skip(k) {
            let part = if j == k { start } else { line.trim() };
            // Anything after the equation, or a blank line inside it: not ours.
            if let Some(at) = part.find(end) {
                tex.push_str(&part[..at]);
                last = part[at + end.len()..].is_empty().then_some(j);
                break;
            }
            if part.is_empty() && j > k && !tex.trim().is_empty() {
                break;
            }
            tex.push_str(part);
            tex.push(' ');
        }
        if let Some(last) = last.filter(|_| !tex.trim().is_empty()) {
            let symbols = symbols(&tex);
            out.push(Equation {
                first: k,
                last,
                tex,
                symbols,
            });
            k = last;
        }
        k += 1;
    }
    out
}

fn ratio(a: &[&str], b: &[&str]) -> f32 {
    let all = (a.len() + b.len()) as f32;
    if a.is_empty() || b.is_empty() || 2.0 * (a.len().min(b.len()) as f32) < ALIKE * all {
        return 0.0;
    }
    2.0 * shared(a, b).iter().map(|r| r.2).sum::<usize>() as f32 / all
}

fn joined(of: &[Equation]) -> Vec<&str> {
    of.iter()
        .flat_map(|e| e.symbols.iter().map(String::as_str))
        .collect()
}

/// Which equations of `a` are which of `b`, in order: `(from, how many, from,
/// how many)`. A model may write several rows as one equation or as many.
fn matched(a: &[Equation], b: &[Equation]) -> Vec<(usize, usize, usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let steps: Vec<(usize, usize)> = (1..=SPLIT)
        .map(|q| (1, q))
        .chain((2..=SPLIT).map(|p| (p, 1)))
        .collect();
    // The best from each pair of places on, and the step that gives it.
    let mut best = vec![vec![(0.0f32, (0, 0)); m + 1]; n + 1];
    for i in (0..=n).rev() {
        for j in (0..=m).rev() {
            let mut top = (0.0, (0, 0));
            if i < n && best[i + 1][j].0 > top.0 {
                top = (best[i + 1][j].0, (1, 0));
            }
            if j < m && best[i][j + 1].0 > top.0 {
                top = (best[i][j + 1].0, (0, 1));
            }
            let near = i < n && j < m && (i as f32 / n as f32 - j as f32 / m as f32).abs() < 0.5;
            for &(p, q) in steps
                .iter()
                .filter(|(p, q)| near && i + p <= n && j + q <= m)
            {
                let ours = joined(&a[i..i + p]);
                let same = ratio(&ours, &joined(&b[j..j + q]));
                let score = best[i + p][j + q].0 + same * ours.len() as f32;
                if same >= ALIKE && score > top.0 {
                    top = (score, (p, q));
                }
            }
            best[i][j] = top;
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while best[i][j].1 != (0, 0) {
        let (p, q) = best[i][j].1;
        if p > 0 && q > 0 {
            out.push((i, p, j, q));
        }
        (i, j) = (i + p, j + q);
    }
    out
}

/// `tex` with each `\tag` written out, since an equation can have only one.
fn written_out(tex: &str) -> String {
    let t = tokens(tex.trim());
    let mut out = String::new();
    let mut numbers = tags(&t).into_iter();
    let mut i = 0;
    while i < t.len() {
        if ["\\tag", "\\tag*"].contains(&t[i]) {
            let n = numbers.next().unwrap_or_default();
            out.push_str(&format!("\\qquad \\text{{({n})}}"));
            i = group(&t, past(&t, i + 1, &[" "]));
        } else {
            out.push_str(t[i]);
            i += 1;
        }
    }
    out
}

/// `tex` without the spaces a model puts between every two symbols.
fn tidied(tex: &str) -> String {
    const WORDS: &[&str] = &[
        "\\text",
        "\\textrm",
        "\\textbf",
        "\\textit",
        "\\mbox",
        "\\textnormal",
    ];
    let t = tokens(tex.trim());
    let mut out = String::new();
    let mut i = 0;
    while i < t.len() {
        if t[i] == " " {
            i += 1;
            continue;
        }
        // A command runs on into a letter, and a star after it would be its own.
        let command = out.rfind('\\').is_some_and(|at| {
            at + 1 < out.len() && out[at + 1..].chars().all(|c| c.is_ascii_alphabetic())
        });
        if command && t[i].starts_with(|c: char| c.is_ascii_alphabetic()) {
            out.push(' ');
        }
        out.push_str(t[i]);
        i += 1;
        if WORDS.contains(&t[i - 1]) {
            i = past(&t, i, &[" "]);
            let end = group(&t, i);
            out.push_str(&t[i..end].concat());
            i = end;
        } else if t[i - 1] == "\\\\" || t[i - 1] == "&" {
            out.push(' ');
        }
    }
    out
}

/// `tex` with one column of rows, which `array` sets small, set in full.
fn full_size(tex: &str) -> String {
    let left = tex.strip_prefix("\\begin{array}{l}");
    let Some(rest) = left.or_else(|| tex.strip_prefix("\\begin{array}{c}")) else {
        return tex.to_string();
    };
    let Some(at) = rest.rfind("\\end{array}") else {
        return tex.to_string();
    };
    let (rows, after) = (&rest[..at], &rest[at + "\\end{array}".len()..]);
    // Only if that array is the whole of it.
    if !balanced(rows) || !(after.is_empty() || after.starts_with("\\tag")) {
        return tex.to_string();
    }
    if left.is_none() {
        return format!("\\begin{{gathered}}{rows}\\end{{gathered}}{after}");
    }
    let mut out = String::from("\\begin{aligned}& ");
    let (mut braces, mut inside) = (0, 0);
    for x in tokens(rows) {
        match x {
            "{" => braces += 1,
            "}" => braces -= 1,
            "\\begin" => inside += 1,
            "\\end" => inside -= 1,
            _ => {}
        }
        out.push_str(x);
        if x == "\\\\" && braces == 0 && inside == 0 {
            out.push_str(" &");
        }
    }
    format!("{out}\\end{{aligned}}{after}")
}

/// The other reading's equations in place of `old`, on one line; None if that
/// would lose something.
fn replacement(old: &[Equation], new: &[Equation]) -> Option<String> {
    let (a, b) = (joined(old), joined(new));
    let mut runs = shared(&a, &b);
    runs.push((a.len(), b.len(), 0));
    let (mut i, mut j) = (0, 0);
    for (x, y, n) in runs {
        if x - i >= PIECE + (y - j) {
            return None;
        }
        (i, j) = (x + n, y + n);
    }
    if !new.iter().all(|e| balanced(&e.tex)) {
        return None;
    }
    let has: Vec<String> = new.iter().flat_map(|e| numbers(&e.tex)).collect();
    let mut lost = old
        .iter()
        .flat_map(|e| numbers(&e.tex))
        .filter(|n| !has.contains(n));
    let tag = lost.next();
    if lost.next().is_some() {
        // Several numbers, and no telling whose is whose.
        return None;
    }
    let tagged = new
        .iter()
        .map(|e| tags(&tokens(&e.tex)).len())
        .sum::<usize>();
    let plain = new.len() == 1 && tagged + usize::from(tag.is_some()) < 2;
    let row = |e: &Equation| full_size(&tidied(&e.tex));
    let mut tex = if plain {
        row(&new[0])
    } else {
        let rows: Vec<String> = new.iter().map(|e| written_out(&row(e))).collect();
        if rows.len() == 1 {
            rows[0].clone()
        } else {
            format!(
                "\\begin{{gathered}} {} \\end{{gathered}}",
                rows.join(" \\\\ ")
            )
        }
    };
    if let Some(n) = tag {
        tex.push_str(&format!(" \\tag{{{n}}}"));
    }
    Some(format!("$${tex}$$"))
}

/// Whether `md` has equations for a second reading to check.
pub fn has_equations(md: &str) -> bool {
    !equations(md).is_empty()
}

/// The lines of `md` that take their equation from `other`, another reading of
/// the page: `(line, text)`. The page keeps its number of lines.
pub fn swaps(md: &str, other: &str) -> Vec<(u32, String)> {
    let (ours, theirs) = (equations(md), equations(other));
    let mut out = BTreeMap::new();
    for (i, p, j, q) in matched(&ours, &theirs) {
        let (old, new) = (&ours[i..i + p], &theirs[j..j + q]);
        if joined(old) == joined(new) {
            continue;
        }
        let Some(text) = replacement(old, new) else {
            continue;
        };
        for e in old {
            out.extend((e.first..=e.last).map(|k| (k as u32, String::new())));
        }
        out.insert(old[0].first as u32, text);
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::super::misread::apply;
    use super::*;

    fn swapped(md: &str, other: &str) -> String {
        let out = apply(md, &swaps(md, other));
        assert_eq!(out.lines().count(), md.lines().count(), "{out}");
        out
    }

    #[test]
    fn a_misread_symbol_is_taken_from_the_other_reading() {
        let md = "One\n\n$$x_i = \\alpha y + \\beta z$$\n\nTwo";
        let other = "Uno\n\n$$x_{j} = \\alpha y + \\beta z$$\n\nDos";
        assert_eq!(
            swapped(md, other),
            "One\n\n$$x_{j}=\\alpha y+\\beta z$$\n\nTwo"
        );
    }

    #[test]
    fn equations_said_differently_are_left_alone() {
        let md = "$$\\left( \\frac{a}{b} \\right) + c$$";
        assert_eq!(swaps(md, "$$(\\frac {a} {b}) + c$$"), []);
    }

    #[test]
    fn an_equation_with_no_match_is_left_alone() {
        let md = "$$a + b = c$$";
        assert_eq!(swaps(md, "$$\\int_0^1 f(x) dx$$"), []);
        assert_eq!(swaps(md, "No equations"), []);
        assert_eq!(swaps("No equations", md), []);
    }

    #[test]
    fn a_reading_that_lost_a_piece_is_not_used() {
        let md = "$$a + b + c + d + e + f = g + h + i + j + k + l + m + n + o$$";
        let other = "$$a + b + c + d + e + f = g + h + i$$";
        assert_eq!(swaps(md, other), []);
    }

    #[test]
    fn a_printed_number_is_kept() {
        let md = "$$x = a + b + c + 1 \\tag{4}$$";
        let out = swapped(md, "$$x = a + b + c + 7$$");
        assert!(out.contains('7') && out.contains("\\tag{4}"), "{out}");
    }

    #[test]
    fn broken_latex_is_not_used() {
        let md = "$$x = \\frac{a}{b} + c + 1$$";
        assert_eq!(swaps(md, "$$x = \\frac{a}{b + c + 7$$"), []);
    }

    #[test]
    fn lines_and_code_stay_where_they_are() {
        let md = "A\n\n$$\na + b + c = d + 1\n$$\n\n```\n$$a + b + c = d + 1$$\n```\nB";
        let out = swapped(md, "$$\na + b\n+ c = d + 7\n$$");
        assert!(out.contains("d+7"), "{out}");
        assert!(out.ends_with("```\n$$a + b + c = d + 1$$\n```\nB"), "{out}");
    }
}
