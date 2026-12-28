//! Native Rust ports of hot pure-Python scoring functions in `benchmark/evaluate.py`.
//!
//! Designed as a small `cdylib` loaded via `ctypes` with zero PyO3 dependency.
//! Every function preserves exact Python semantics (Unicode code points, NFKC,
//! Python `str.isspace()` / `\s`, Python `\w`, regex flags, and lookbehinds).

use std::cell::RefCell;
use std::collections::HashMap;
use std::slice;
use unicode_normalization::UnicodeNormalization;

// Thread-local scratch buffer to avoid malloc/free per ctypes call.
thread_local! {
    static SCRATCH: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(4096));
}

/// Sentinel returned by string-transform FFI calls meaning "output is byte-identical to input".
const UNCHANGED: usize = usize::MAX;

/// Exact Python `str.isspace()` / regex `\s` (all 29 Unicode code points).
#[inline]
fn py_is_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | '\u{001C}'..='\u{0020}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

#[inline]
fn py_is_space_byte(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | 0x1C..=0x20)
}

/// Exact Python regex `\w` (`ch.isalnum() || ch == '_'`).
#[inline]
fn py_is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

#[inline]
fn prev_char(s: &str, idx: usize) -> Option<char> {
    s[..idx].chars().next_back()
}

#[inline]
fn next_char(s: &str, idx: usize) -> Option<char> {
    s[idx..].chars().next()
}

#[inline]
fn char_at(s: &str, idx: usize) -> char {
    s[idx..].chars().next().unwrap()
}

#[inline]
fn find_two_bytes(bytes: &[u8], start: usize, a: u8, b: u8) -> Option<usize> {
    let mut q = start;
    while q + 1 < bytes.len() {
        if bytes[q] == a && bytes[q + 1] == b {
            return Some(q + 2);
        }
        q += 1;
    }
    None
}

/// Translate `−’‘“”` -> `-''""`.
#[inline]
fn translate_punct(c: char) -> char {
    match c {
        '\u{2212}' => '-',
        '\u{2019}' | '\u{2018}' => '\'',
        '\u{201C}' | '\u{201D}' => '"',
        _ => c,
    }
}

/// Exact port of Python `evaluate.compact(s)`.
pub fn compact(s: &str) -> String {
    if s.is_ascii() {
        let mut out = String::with_capacity(s.len());
        let mut need_space = false;
        let mut in_word = false;
        for &b in s.as_bytes() {
            if py_is_space_byte(b) {
                if in_word {
                    need_space = true;
                    in_word = false;
                }
            } else {
                if need_space {
                    out.push(' ');
                    need_space = false;
                }
                out.push(b as char);
                in_word = true;
            }
        }
        return out;
    }

    let mut out = String::with_capacity(s.len());
    let mut need_space = false;
    let mut in_word = false;
    for raw in s.nfkc() {
        let c = translate_punct(raw);
        if py_is_space(c) {
            if in_word {
                need_space = true;
                in_word = false;
            }
        } else {
            if need_space {
                out.push(' ');
                need_space = false;
            }
            out.push(c);
            in_word = true;
        }
    }
    out
}

/// Check if ASCII compact changes nothing (fast zero-alloc path).
#[inline]
fn compact_is_unchanged(s: &str) -> bool {
    if !s.is_ascii() {
        return false;
    }
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return true;
    }
    let mut prev_space = true; // disallow leading space
    for &b in bytes {
        if b == b' ' {
            if prev_space {
                return false;
            }
            prev_space = true;
        } else if py_is_space_byte(b) {
            return false;
        } else {
            prev_space = false;
        }
    }
    !prev_space // disallow trailing space
}

/// Exact port of Python `evaluate.normalize_eq(eq)`.
///
/// Mirrors:
/// ```python
/// s = re.sub(r"(?<!\\)\\(?:left|right|quad|qquad|displaystyle|[,;! ])", "", eq)
/// s = re.sub(r"\s+", "", s).replace("−", "-").replace(r"\dfrac", r"\frac")
/// s = s.replace(r"^{\prime\prime}", "''").replace(r"^{\prime}", "'").replace(r"\prime", "'")
/// s = s.replace(r"\operatorname{atan}", r"\arctan")
/// s = re.sub(r"([_^])\{([a-zA-Z0-9])\}", r"\1\2", s)
/// return re.sub(r"\{(\([^{}]*\))\}", r"\1", s)
/// ```
pub fn normalize_eq(eq: &str) -> String {
    const CMDS: &[&[u8]] = &[
        b"displaystyle",
        b"qquad",
        b"right",
        b"left",
        b"quad",
        b",",
        b";",
        b"!",
        b" ",
    ];

    // Step 1: strip unescaped commands + all \s + translate `−` -> `-` in one pass.
    let bytes = eq.as_bytes();
    let mut s1 = String::with_capacity(eq.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && (i == 0 || bytes[i - 1] != b'\\') {
            let rest = &bytes[i + 1..];
            let mut matched = 0;
            for cmd in CMDS {
                if rest.starts_with(cmd) {
                    matched = cmd.len();
                    break;
                }
            }
            if matched > 0 {
                i += 1 + matched;
                continue;
            }
        }
        if b < 128 {
            if !py_is_space_byte(b) {
                s1.push(b as char);
            }
            i += 1;
        } else {
            let ch = char_at(eq, i);
            let clen = ch.len_utf8();
            if ch == '\u{2212}' {
                s1.push('-');
            } else if !py_is_space(ch) {
                s1.push(ch);
            }
            i += clen;
        }
    }

    let s2 = if s1.contains("\\dfrac") {
        s1.replace("\\dfrac", "\\frac")
    } else {
        s1
    };
    let s3 = if s2.contains("\\prime") {
        s2.replace("^{\\prime\\prime}", "''")
            .replace("^{\\prime}", "'")
            .replace("\\prime", "'")
    } else {
        s2
    };
    let s4 = if s3.contains("\\operatorname{atan}") {
        s3.replace("\\operatorname{atan}", "\\arctan")
    } else {
        s3
    };

    let b4 = s4.as_bytes();
    let s5 = if s4.contains('{') && (s4.contains('_') || s4.contains('^')) {
        let mut out = String::with_capacity(b4.len());
        let mut j = 0;
        while j < b4.len() {
            if j + 3 < b4.len()
                && (b4[j] == b'_' || b4[j] == b'^')
                && b4[j + 1] == b'{'
                && b4[j + 2].is_ascii_alphanumeric()
                && b4[j + 3] == b'}'
            {
                out.push(b4[j] as char);
                out.push(b4[j + 2] as char);
                j += 4;
            } else {
                let ch = char_at(&s4, j);
                out.push(ch);
                j += ch.len_utf8();
            }
        }
        out
    } else {
        s4
    };

    let b5 = s5.as_bytes();
    if !s5.contains("{(") {
        return s5;
    }
    let mut out = String::with_capacity(b5.len());
    let mut j = 0;
    while j < b5.len() {
        if let Some(end) = match_braced_parens(b5, j) {
            out.push_str(&s5[j + 1..end - 1]);
            j = end;
            continue;
        }
        let ch = char_at(&s5, j);
        out.push(ch);
        j += ch.len_utf8();
    }
    out
}

/// Match `\{(\([^{}]*\))\}` at byte offset `j`, returning the exclusive end offset.
fn match_braced_parens(bytes: &[u8], j: usize) -> Option<usize> {
    if j + 3 >= bytes.len() || bytes[j] != b'{' || bytes[j + 1] != b'(' {
        return None;
    }
    let mut k = j + 2;
    while k < bytes.len() {
        match bytes[k] {
            b'{' | b'}' => return None,
            b')' if k + 1 < bytes.len() && bytes[k + 1] == b'}' => return Some(k + 2),
            _ => k += 1,
        }
    }
    None
}

/// Exact port of `bool(re.search(r"(.{60,}?)\s*\1", s))`.
///
/// Any match has `s[i..i+L] == s[k..k+L]` for some `L >= 60` with `k >= i + L`,
/// no `\n` in `s[i..i+L]`, and `s[i+L..k]` consisting only of Python `\s`.
/// Thus `s[i..i+60] == s[k..k+60]`, and letting `nw` be the index right after
/// the last non-whitespace char before `k` (or `0`), a valid `L` exists iff
/// `lcp_no_nl(i, k) >= 60 && nw <= i + lcp_no_nl(i, k)`.
///
/// Indexes 60-char substrings using a rolling hash for near-linear runtime.
pub fn has_repeated_passage(s: &str) -> bool {
    const MIN_LEN: usize = 60;
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    if n < MIN_LEN * 2 {
        return false;
    }

    // `last_non_ws_end[k]` = index immediately after the last non-whitespace char strictly before `k`.
    let mut nw = vec![0usize; n];
    let mut cur_nw = 0usize;
    for (idx, &ch) in chars.iter().enumerate() {
        nw[idx] = cur_nw;
        if !py_is_space(ch) {
            cur_nw = idx + 1;
        }
    }

    // `next_nl[i]` = index of the first '\n' at or after `i`, or `n`.
    let mut next_nl = vec![n; n + 1];
    let mut nl = n;
    for idx in (0..n).rev() {
        if chars[idx] == '\n' {
            nl = idx;
        }
        next_nl[idx] = nl;
    }

    // Fast rolling hash over 60-char windows that contain no '\n'.
    const BASE: u64 = 0x9E37_79B9_7F4A_7C15;
    let pow_top = BASE.wrapping_pow((MIN_LEN - 1) as u32);
    let mut hash = 0u64;
    let mut run = 0usize;
    let mut buckets: HashMap<u64, Vec<usize>> = HashMap::with_capacity(n.saturating_sub(MIN_LEN));
    let mut pending: Vec<Option<u64>> = vec![None; n];
    let mut next_insert = 0usize;

    for end in 0..n {
        let ch = chars[end];
        if ch == '\n' {
            hash = 0;
            run = 0;
            continue;
        }
        let val = (ch as u64).wrapping_add(1);
        if run < MIN_LEN {
            hash = hash.wrapping_mul(BASE).wrapping_add(val);
            run += 1;
            if run < MIN_LEN {
                continue;
            }
        } else {
            let old = (chars[end - MIN_LEN] as u64).wrapping_add(1);
            hash = hash
                .wrapping_sub(old.wrapping_mul(pow_top))
                .wrapping_mul(BASE)
                .wrapping_add(val);
        }
        let k = end + 1 - MIN_LEN;
        pending[k] = Some(hash);

        while next_insert + MIN_LEN <= k {
            if let Some(hi) = pending[next_insert] {
                buckets.entry(hi).or_default().push(next_insert);
            }
            next_insert += 1;
        }

        // Check earlier starts `i <= k - MIN_LEN` with matching 60-char hash.
        if let Some(candidates) = buckets.get(&hash) {
            let max_no_nl_k = next_nl[k] - k;
            let k_nw = nw[k];
            for &i in candidates {
                let limit = (k - i).min(max_no_nl_k).min(next_nl[i] - i);
                if limit < MIN_LEN {
                    continue;
                }
                // Check first 60 chars first (usually rejects hash collisions).
                if chars[i..i + MIN_LEN] != chars[k..k + MIN_LEN] {
                    continue;
                }
                // Extend LCP up to `limit`.
                let mut lcp = MIN_LEN;
                while lcp < limit && chars[i + lcp] == chars[k + lcp] {
                    lcp += 1;
                }
                if k_nw <= i + lcp {
                    return true;
                }
            }
        }
    }
    false
}

/// Match `FENCE = r"(?ms)^[ \t]*(```|~~~)([^\n]*)\n(.*?)^[ \t]*\1[ \t]*$"` starting at line start `pos`.
/// Returns `Some((end_of_match, fence_marker, lang, body))`.
fn match_fence_at(s: &str, pos: usize) -> Option<(usize, &str, &str, &str)> {
    let bytes = s.as_bytes();
    if pos > 0 && bytes[pos - 1] != b'\n' {
        return None;
    }
    let mut p = pos;
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') {
        p += 1;
    }
    if p + 3 > bytes.len() {
        return None;
    }
    let marker = &bytes[p..p + 3];
    if marker != b"```" && marker != b"~~~" {
        return None;
    }
    let marker_str = &s[p..p + 3];
    let lang_start = p + 3;
    let nl = memchr_byte(&bytes[lang_start..], b'\n')?;
    let lang = &s[lang_start..lang_start + nl];
    let body_start = lang_start + nl + 1;

    // Scan lines starting at body_start for `^[ \t]*<marker>[ \t]*$` (before '\n' or EOF).
    let mut line_start = body_start;
    loop {
        let mut q = line_start;
        while q < bytes.len() && (bytes[q] == b' ' || bytes[q] == b'\t') {
            q += 1;
        }
        if q + 3 <= bytes.len() && &bytes[q..q + 3] == marker {
            let mut r = q + 3;
            while r < bytes.len() && (bytes[r] == b' ' || bytes[r] == b'\t') {
                r += 1;
            }
            if r == bytes.len() || bytes[r] == b'\n' {
                return Some((r, marker_str, lang, &s[body_start..line_start]));
            }
        }
        let off = memchr_byte(&bytes[line_start..], b'\n')?;
        line_start += off + 1;
    }
}

#[inline]
fn memchr_byte(hay: &[u8], needle: u8) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

/// Replace all `FENCE` matches with `repl`.
fn sub_fence(s: &str, repl: &str) -> String {
    let bytes = s.as_bytes();
    if !s.contains("```") && !s.contains("~~~") {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut pos = 0;
    while pos <= bytes.len() {
        if let Some((end, _, _, _)) = match_fence_at(s, pos) {
            out.push_str(&s[last..pos]);
            out.push_str(repl);
            last = end;
            pos = end;
            if pos >= bytes.len() {
                break;
            }
            // Advance to next line start.
            match memchr_byte(&bytes[pos..], b'\n') {
                Some(off) => pos += off + 1,
                None => break,
            }
        } else {
            match memchr_byte(&bytes[pos..], b'\n') {
                Some(off) => pos += off + 1,
                None => break,
            }
        }
    }
    if last == 0 {
        return s.to_owned();
    }
    out.push_str(&s[last..]);
    out
}

#[inline]
fn eq_ignore_ascii_case(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// Match `<table\b.*?</table>` (ASCII case-insensitive) starting at `pos`.
fn match_html_table_at(s: &str, pos: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if pos + 6 > bytes.len() || !eq_ignore_ascii_case(&bytes[pos..pos + 6], b"<table") {
        return None;
    }
    // Check `\b` after `<table` (next char must NOT be `\w`).
    if let Some(ch) = next_char(s, pos + 6)
        && py_is_word(ch)
    {
        return None;
    }
    // Find first case-insensitive `</table>` at or after `pos + 6`.
    let mut q = pos + 6;
    while q + 8 <= bytes.len() {
        if bytes[q] == b'<' && eq_ignore_ascii_case(&bytes[q..q + 8], b"</table>") {
            return Some(q + 8);
        }
        q += 1;
    }
    None
}

/// Match one line `^[ \t]*\|[^\n]+\|[ \t]*(?:\n|$)` starting at line start `pos`.
fn match_md_table_line(bytes: &[u8], pos: usize) -> Option<usize> {
    if pos > 0 && bytes[pos - 1] != b'\n' {
        return None;
    }
    let mut p = pos;
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') {
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b'|' {
        return None;
    }
    let line_end = memchr_byte(&bytes[p..], b'\n')
        .map(|off| p + off)
        .unwrap_or(bytes.len());
    // Trim trailing [ \t] from line_end backwards.
    let mut r = line_end;
    while r > p && (bytes[r - 1] == b' ' || bytes[r - 1] == b'\t') {
        r -= 1;
    }
    // Need `|`, at least 1 char, then `|` (so r - p >= 3 and bytes[r - 1] == b'|').
    if r - p >= 3 && bytes[r - 1] == b'|' {
        let end = if line_end < bytes.len() {
            line_end + 1
        } else {
            line_end
        };
        Some(end)
    } else {
        None
    }
}

/// Replace all `TABLE` matches with `"\n"`.
fn sub_table(s: &str, repl: &str) -> String {
    let bytes = s.as_bytes();
    let has_lt = bytes.contains(&b'<');
    let has_pipe = bytes.contains(&b'|');
    if !has_lt && !has_pipe {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let mut matched = if has_lt && b == b'<' {
            match_html_table_at(s, i)
        } else {
            None
        };
        if matched.is_none()
            && has_pipe
            && (i == 0 || bytes[i - 1] == b'\n')
            && let Some(mut end) = match_md_table_line(bytes, i)
        {
            while end < bytes.len() {
                if let Some(next_end) = match_md_table_line(bytes, end) {
                    end = next_end;
                } else {
                    break;
                }
            }
            matched = Some(end);
        }
        if let Some(end) = matched {
            if last == 0 {
                out.reserve(s.len());
            }
            out.push_str(&s[last..i]);
            out.push_str(repl);
            last = end;
            i = end;
        } else {
            i += 1;
        }
    }
    if last == 0 {
        return s.to_owned();
    }
    out.push_str(&s[last..]);
    out
}

/// Replace all `IMG = r"!\[[^\]]*\]\([^)]+\)"` matches with `repl`.
fn sub_img(s: &str, repl: &str) -> String {
    let bytes = s.as_bytes();
    if !s.contains("![") {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'!' && bytes[i + 1] == b'[' {
            let mut p = i + 2;
            while p < bytes.len() && bytes[p] != b']' {
                p += 1;
            }
            if p + 2 < bytes.len() && bytes[p] == b']' && bytes[p + 1] == b'(' {
                let mut q = p + 2;
                while q < bytes.len() && bytes[q] != b')' {
                    q += 1;
                }
                if q > p + 2 && q < bytes.len() && bytes[q] == b')' {
                    if last == 0 {
                        out.reserve(s.len());
                    }
                    out.push_str(&s[last..i]);
                    out.push_str(repl);
                    last = q + 1;
                    i = q + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    if last == 0 {
        return s.to_owned();
    }
    out.push_str(&s[last..]);
    out
}

/// Replace all `DISPLAY = r"(?s)\$\$(.*?)\$\$|\\\[(.*?)\\\]"` matches with `repl`.
fn sub_display(s: &str, repl: &str) -> String {
    let bytes = s.as_bytes();
    if !s.contains("$$") && !s.contains("\\[") {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i + 1 < bytes.len() {
        let end = if bytes[i] == b'$' && bytes[i + 1] == b'$' {
            find_two_bytes(bytes, i + 2, b'$', b'$')
        } else if bytes[i] == b'\\' && bytes[i + 1] == b'[' {
            find_two_bytes(bytes, i + 2, b'\\', b']')
        } else {
            None
        };
        if let Some(e) = end {
            if last == 0 {
                out.reserve(s.len());
            }
            out.push_str(&s[last..i]);
            out.push_str(repl);
            last = e;
            i = e;
        } else {
            i += 1;
        }
    }
    if last == 0 {
        return s.to_owned();
    }
    out.push_str(&s[last..]);
    out
}

/// Exact port of `INLINE.sub(lambda m: m[1] or m[2], s)` where
/// `INLINE = re.compile(r"(?<![\\$])\$([^$\n]+?)\$|\\\((.+?)\\\)")`.
fn sub_inline_unwrap(s: &str) -> String {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'$') && !s.contains("\\(") {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'$' && (i == 0 || (bytes[i - 1] != b'\\' && bytes[i - 1] != b'$')) {
            let mut q = i + 1;
            while q < bytes.len() && bytes[q] != b'$' && bytes[q] != b'\n' {
                q += 1;
            }
            if q > i + 1 && q < bytes.len() && bytes[q] == b'$' {
                if last == 0 {
                    out.reserve(s.len());
                }
                out.push_str(&s[last..i]);
                out.push_str(&s[i + 1..q]);
                last = q + 1;
                i = q + 1;
                continue;
            }
        } else if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            // Non-DOTALL: cannot cross `\n`, must have at least 1 char inside.
            let mut q = i + 2;
            let mut matched = false;
            while q < bytes.len() && bytes[q] != b'\n' {
                if q > i + 2 && bytes[q] == b'\\' && q + 1 < bytes.len() && bytes[q + 1] == b')' {
                    if last == 0 {
                        out.reserve(s.len());
                    }
                    out.push_str(&s[last..i]);
                    out.push_str(&s[i + 2..q]);
                    last = q + 2;
                    i = q + 2;
                    matched = true;
                    break;
                }
                q += 1;
            }
            if matched {
                continue;
            }
        }
        i += 1;
    }
    if last == 0 {
        return s.to_owned();
    }
    out.push_str(&s[last..]);
    out
}

/// Exact port of Python `re.sub(r"(?m)^#{1,6}\s+|\*\*|`|</?p>", "", s)`.
fn strip_prose_markup(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut changed = false;
    while i < bytes.len() {
        let b = bytes[i];
        // ^#{1,6}\s+
        if b == b'#' && (i == 0 || bytes[i - 1] == b'\n') {
            let mut h = i;
            while h < bytes.len() && bytes[h] == b'#' && h - i < 6 {
                h += 1;
            }
            let mut q = h;
            let mut had_space = false;
            while q < bytes.len() {
                if bytes[q] < 128 {
                    if py_is_space_byte(bytes[q]) {
                        had_space = true;
                        q += 1;
                    } else {
                        break;
                    }
                } else {
                    let ch = s[q..].chars().next().unwrap();
                    if py_is_space(ch) {
                        had_space = true;
                        q += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            if had_space {
                i = q;
                changed = true;
                continue;
            }
        }
        // \*\*
        if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            changed = true;
            continue;
        }
        // `
        if b == b'`' {
            i += 1;
            changed = true;
            continue;
        }
        // </?p>
        if b == b'<' {
            if i + 3 <= bytes.len() && &bytes[i..i + 3] == b"<p>" {
                i += 3;
                changed = true;
                continue;
            }
            if i + 4 <= bytes.len() && &bytes[i..i + 4] == b"</p>" {
                i += 4;
                changed = true;
                continue;
            }
        }
        if b < 128 {
            out.push(b as char);
            i += 1;
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    if changed { out } else { s.to_owned() }
}

/// Exact port of `re.sub(r"(?<=\w)-\n(?=[a-z])", "", s)`.
fn strip_soft_hyphens(s: &str) -> String {
    if !s.contains("-\n") {
        return s.to_owned();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 1;
    while i + 2 < bytes.len() {
        if bytes[i] == b'-'
            && bytes[i + 1] == b'\n'
            && bytes[i + 2].is_ascii_lowercase()
            && prev_char(s, i).is_some_and(py_is_word)
        {
            out.push_str(&s[last..i]);
            last = i + 2;
            i += 2;
        } else {
            i += 1;
        }
    }
    if last == 0 {
        return s.to_owned();
    }
    out.push_str(&s[last..]);
    out
}

/// Exact port of Python `evaluate.prose(s)`.
pub fn prose(s: &str) -> String {
    let s = sub_fence(s, "\n");
    let s = sub_table(&s, "\n");
    let s = sub_img(&s, "\n");
    let s = sub_display(&s, "\n");
    let s = sub_inline_unwrap(&s);
    let s = strip_prose_markup(&s);
    let s = strip_soft_hyphens(&s);
    compact(&s)
}

/// Python `str.split()` (using exact 29-codepoint `py_is_space`).
fn py_split_ws(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, ch) in s.char_indices() {
        if py_is_space(ch) {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

/// Exact Levenshtein distance over `u32` token slices (matches `rapidfuzz.distance.Levenshtein.distance`).
fn levenshtein_tokens(a: &[u32], b: &[u32]) -> usize {
    let mut m = a.len();
    let mut n = b.len();
    // Strip common prefix and suffix.
    let mut start = 0;
    while start < m && start < n && a[start] == b[start] {
        start += 1;
    }
    while m > start && n > start && a[m - 1] == b[n - 1] {
        m -= 1;
        n -= 1;
    }
    let a = &a[start..m];
    let b = &b[start..n];
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let mut prev: Vec<usize> = (0..=short.len()).collect();
    for (i, &lc) in long.iter().enumerate() {
        let mut diag = prev[0];
        prev[0] = i + 1;
        for (j, &sc) in short.iter().enumerate() {
            let up = prev[j + 1];
            let left = prev[j];
            let cost = usize::from(lc != sc);
            prev[j + 1] = (up + 1).min(left + 1).min(diag + cost);
            diag = up;
        }
    }
    prev[short.len()]
}

#[inline]
fn normalized_similarity_tokens(a: &[u32], b: &[u32]) -> f64 {
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 1.0;
    }
    1.0 - (levenshtein_tokens(a, b) as f64) / (max_len as f64)
}

/// Exact port of Python `evaluate.order_score(ref_text, got)`.
pub fn order_score(ref_text: &str, got: &str) -> f64 {
    let mut intern: HashMap<String, u32> = HashMap::new();
    let mut next_id = 0u32;
    let mut intern_str = |w: &str| -> u32 {
        if let Some(&id) = intern.get(w) {
            return id;
        }
        let id = next_id;
        next_id += 1;
        intern.insert(w.to_owned(), id);
        id
    };

    let got_lower = got.to_lowercase();
    let words: Vec<u32> = py_split_ws(&got_lower)
        .into_iter()
        .map(&mut intern_str)
        .collect();

    // Index positions of each token ID in `words` (preserving ascending index order).
    let mut positions: HashMap<u32, Vec<usize>> = HashMap::new();
    for (idx, &tid) in words.iter().enumerate() {
        positions.entry(tid).or_default().push(idx);
    }

    let mut blocks: Vec<Vec<u32>> = Vec::new();
    let mut total = 0usize;
    for part in ref_text.split("\n\n") {
        let p = prose(part).to_lowercase();
        let toks: Vec<u32> = py_split_ws(&p).into_iter().map(&mut intern_str).collect();
        total += toks.len();
        blocks.push(toks);
    }

    let mut found: Vec<usize> = Vec::with_capacity(blocks.len());
    let mut expected = 0usize;
    let n_words = words.len() as f64;
    let total_f = total as f64;
    for anchor in &blocks {
        if anchor.is_empty() {
            continue;
        }
        if let Some(options) = positions.get(&anchor[0]) {
            let exp_pos = (expected as f64) * n_words / total_f;
            let mut best_i = options[0];
            let mut best_key: Option<(f64, f64)> = None;
            for &i in options {
                let end = (i + anchor.len()).min(words.len());
                let sim = normalized_similarity_tokens(&words[i..end], anchor);
                let dist_key = -((i as f64) - exp_pos).abs();
                match best_key {
                    // Python `max()` keeps the FIRST item on ties, so strictly greater `>`.
                    None => {
                        best_i = i;
                        best_key = Some((sim, dist_key));
                    }
                    Some((bs, bd)) if sim > bs || (sim == bs && dist_key > bd) => {
                        best_i = i;
                        best_key = Some((sim, dist_key));
                    }
                    _ => {}
                }
            }
            found.push(best_i);
        }
        expected += anchor.len();
    }

    let k = found.len();
    if k < 2 {
        return f64::from(k == 1);
    }
    let mut ok = 0usize;
    for i in 0..k {
        for j in (i + 1)..k {
            if found[i] <= found[j] {
                ok += 1;
            }
        }
    }
    let pairs = k * (k - 1) / 2;
    (ok as f64) / (pairs as f64)
}

/// Exact port of Python `evaluate.headings(s)`.
pub fn headings(s: &str) -> Vec<(usize, String)> {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'#') {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b'\n') {
            let mut h = i;
            while h < bytes.len() && bytes[h] == b'#' && h - i < 6 {
                h += 1;
            }
            let level = h - i;
            let mut q = h;
            let mut had_space = false;
            while q < bytes.len() {
                if bytes[q] < 128 {
                    if py_is_space_byte(bytes[q]) {
                        had_space = true;
                        q += 1;
                    } else {
                        break;
                    }
                } else {
                    let ch = s[q..].chars().next().unwrap();
                    if py_is_space(ch) {
                        had_space = true;
                        q += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            if had_space && q < bytes.len() && bytes[q] != b'\n' {
                let end = memchr_byte(&bytes[q..], b'\n')
                    .map(|off| q + off)
                    .unwrap_or(bytes.len());
                let title = compact(&s[q..end]).trim_matches('*').to_owned();
                out.push((level, title));
                i = end;
                continue;
            }
        }
        match memchr_byte(&bytes[i..], b'\n') {
            Some(off) => i += off + 1,
            None => break,
        }
    }
    out
}

/// Exact port of Python `str.splitlines()` (without keepends).
fn py_splitlines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            lines.push(&s[start..i]);
            i += 1;
            start = i;
        } else if b == b'\r' {
            lines.push(&s[start..i]);
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            start = i;
        } else if matches!(b, 0x0B | 0x0C | 0x1C | 0x1D | 0x1E) {
            lines.push(&s[start..i]);
            i += 1;
            start = i;
        } else if b < 128 {
            i += 1;
        } else {
            let ch = s[i..].chars().next().unwrap();
            let clen = ch.len_utf8();
            if matches!(ch, '\u{0085}' | '\u{2028}' | '\u{2029}') {
                lines.push(&s[start..i]);
                i += clen;
                start = i;
            } else {
                i += clen;
            }
        }
    }
    if start < s.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// Exact port of Python `code_region(ref, got)`'s heading-title normalizer.
fn region_title(line: &str) -> String {
    line.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Exact port of Python `evaluate.code_region(ref, got)`.
pub fn code_region(ref_text: &str, got: &str) -> Option<(String, String)> {
    let bytes = ref_text.as_bytes();
    let mut fence_count = 0usize;
    let mut first_block: Option<(usize, usize)> = None;
    let mut pos = 0;
    while pos <= bytes.len() {
        if let Some((end, _, _, _)) = match_fence_at(ref_text, pos) {
            fence_count += 1;
            if fence_count == 1 {
                first_block = Some((pos, end));
            } else {
                return None;
            }
            pos = end;
            if pos >= bytes.len() {
                break;
            }
            match memchr_byte(&bytes[pos..], b'\n') {
                Some(off) => pos += off + 1,
                None => break,
            }
        } else {
            match memchr_byte(&bytes[pos..], b'\n') {
                Some(off) => pos += off + 1,
                None => break,
            }
        }
    }
    let (b_start, b_end) = first_block?;
    let raw_before = raw_headings(&ref_text[..b_start]);
    let raw_after = raw_headings(&ref_text[b_end..]);
    let before_title = region_title(raw_before.last()?);
    let after_title = region_title(raw_after.first()?);

    let lines = py_splitlines(got);
    let lo = lines
        .iter()
        .position(|line| region_title(line) == before_title)
        .map(|i| i + 1)?;
    let hi = lines[lo..]
        .iter()
        .position(|line| region_title(line) == after_title)
        .map(|i| lo + i)?;

    let mut code_lines = Vec::new();
    for line in &lines[lo..hi] {
        let trimmed = line.trim_start_matches(py_is_space);
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            continue;
        }
        code_lines.push(*line);
    }
    let mut code = code_lines.join("\n");
    code = code.trim_matches('\n').to_owned();
    for prefix in ["python\n", "cpp\n", "rust\n", "text\n", "pseudocode\n"] {
        if let Some(rest) = code.strip_prefix(prefix) {
            code = rest.to_owned();
            break;
        }
    }
    let mut remaining_lines = Vec::with_capacity(lo + (lines.len() - hi));
    remaining_lines.extend_from_slice(&lines[..lo]);
    remaining_lines.extend_from_slice(&lines[hi..]);
    Some((code, remaining_lines.join("\n")))
}

/// Raw heading group-2 capture matching `HEADING.findall(s)` without calling `compact`.
fn raw_headings(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'#') {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b'\n') {
            let mut h = i;
            while h < bytes.len() && bytes[h] == b'#' && h - i < 6 {
                h += 1;
            }
            let mut q = h;
            let mut had_space = false;
            while q < bytes.len() {
                if bytes[q] < 128 {
                    if py_is_space_byte(bytes[q]) {
                        had_space = true;
                        q += 1;
                    } else {
                        break;
                    }
                } else {
                    let ch = s[q..].chars().next().unwrap();
                    if py_is_space(ch) {
                        had_space = true;
                        q += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            if had_space && q < bytes.len() && bytes[q] != b'\n' {
                let end = memchr_byte(&bytes[q..], b'\n')
                    .map(|off| q + off)
                    .unwrap_or(bytes.len());
                out.push(&s[q..end]);
                i = end;
                continue;
            }
        }
        match memchr_byte(&bytes[i..], b'\n') {
            Some(off) => i += off + 1,
            None => break,
        }
    }
    out
}

/// Normalize a single table cell exactly like `evaluate.cells()`:
/// `compact(re.sub(r"[\$`*]", "", cell)).replace(r"\%", "%").replace(" ", "")`.
pub fn normalize_cell(cell: &str) -> String {
    let stripped = if cell.bytes().any(|b| matches!(b, b'$' | b'`' | b'*')) {
        let mut t = String::with_capacity(cell.len());
        for ch in cell.chars() {
            if !matches!(ch, '$' | '`' | '*') {
                t.push(ch);
            }
        }
        t
    } else {
        cell.to_owned()
    };
    let c = compact(&stripped);
    let p = if c.contains("\\%") {
        c.replace("\\%", "%")
    } else {
        c
    };
    if p.contains(' ') {
        p.replace(' ', "")
    } else {
        p
    }
}

/// Markdown-only `rows(s)` normalized by `normalize_cell`, returning `None` if `s.starts_with('<')`.
pub fn markdown_table_cells(s: &str) -> Option<Vec<Vec<String>>> {
    if s.starts_with('<') {
        return None;
    }
    let mut rows = Vec::new();
    for line in py_splitlines(s) {
        if !line.is_empty() && line.bytes().all(|b| matches!(b, b' ' | b':' | b'|' | b'-')) {
            continue;
        }
        let trimmed = line.trim_matches(py_is_space).trim_matches('|');
        let row = trimmed.split('|').map(normalize_cell).collect();
        rows.push(row);
    }
    Some(rows)
}

// ============================================================================
// C ABI exports (zero PyO3 dependency, thread-local scratch buffer)
// ============================================================================

#[inline]
unsafe fn read_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if len == 0 {
        return Some("");
    }
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

#[inline]
fn write_scratch(s: &str, out_ptr: *mut *const u8) -> usize {
    SCRATCH.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        buf.extend_from_slice(s.as_bytes());
        if !out_ptr.is_null() {
            unsafe {
                *out_ptr = buf.as_ptr();
            }
        }
        buf.len()
    })
}

/// Write `compact(s)` into scratch buffer. Returns `UNCHANGED` if byte-identical to input.
///
/// # Safety
/// `ptr` must be valid for `len` bytes (or null if `len == 0`). `out_ptr` must be valid to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_compact(ptr: *const u8, len: usize, out_ptr: *mut *const u8) -> usize {
    let Some(s) = (unsafe { read_utf8(ptr, len) }) else {
        return 0;
    };
    if compact_is_unchanged(s) {
        return UNCHANGED;
    }
    let out = compact(s);
    if out == s {
        return UNCHANGED;
    }
    write_scratch(&out, out_ptr)
}

/// Write `normalize_eq(eq)` into scratch buffer. Returns `UNCHANGED` if byte-identical to input.
///
/// # Safety
/// `ptr` must be valid for `len` bytes (or null if `len == 0`). `out_ptr` must be valid to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_normalize_eq(
    ptr: *const u8,
    len: usize,
    out_ptr: *mut *const u8,
) -> usize {
    let Some(s) = (unsafe { read_utf8(ptr, len) }) else {
        return 0;
    };
    let out = normalize_eq(s);
    if out == s {
        return UNCHANGED;
    }
    write_scratch(&out, out_ptr)
}

/// Write `prose(s)` into scratch buffer. Returns `UNCHANGED` if byte-identical to input.
///
/// # Safety
/// `ptr` must be valid for `len` bytes (or null if `len == 0`). `out_ptr` must be valid to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_prose(ptr: *const u8, len: usize, out_ptr: *mut *const u8) -> usize {
    let Some(s) = (unsafe { read_utf8(ptr, len) }) else {
        return 0;
    };
    let out = prose(s);
    if out == s {
        return UNCHANGED;
    }
    write_scratch(&out, out_ptr)
}

/// Returns `1` if `re.search(r"(.{60,}?)\s*\1", s)` matches, else `0`.
///
/// # Safety
/// `ptr` must be valid for `len` bytes (or null if `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_has_repeated_passage(ptr: *const u8, len: usize) -> u8 {
    let Some(s) = (unsafe { read_utf8(ptr, len) }) else {
        return 0;
    };
    u8::from(has_repeated_passage(s))
}

/// Returns `order_score(ref_text, got)`.
///
/// # Safety
/// `ref_ptr`/`got_ptr` must be valid for `ref_len`/`got_len` bytes (or null if len is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_order_score(
    ref_ptr: *const u8,
    ref_len: usize,
    got_ptr: *const u8,
    got_len: usize,
) -> f64 {
    let (Some(ref_text), Some(got)) = (unsafe { read_utf8(ref_ptr, ref_len) }, unsafe {
        read_utf8(got_ptr, got_len)
    }) else {
        return 0.0;
    };
    order_score(ref_text, got)
}

/// Encode `headings(s)` into scratch buffer as lines of `<level>\t<title>\n`.
///
/// # Safety
/// `ptr` must be valid for `len` bytes (or null if `len == 0`). `out_ptr` must be valid to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_headings(ptr: *const u8, len: usize, out_ptr: *mut *const u8) -> usize {
    let Some(s) = (unsafe { read_utf8(ptr, len) }) else {
        return 0;
    };
    let hs = headings(s);
    if hs.is_empty() {
        return 0;
    }
    SCRATCH.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        for (level, title) in hs {
            buf.push(b'0' + level as u8);
            buf.push(b'\t');
            buf.extend_from_slice(title.as_bytes());
            buf.push(b'\n');
        }
        unsafe {
            *out_ptr = buf.as_ptr();
        }
        buf.len()
    })
}

/// Compute `code_region(ref_text, got)`.
/// Returns `1` and writes `<code_byte_len: u64 LE><code><remaining>` into scratch if matched, else `0`.
///
/// # Safety
/// `ref_ptr`/`got_ptr` must be valid for `ref_len`/`got_len` bytes (or null if len is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_code_region(
    ref_ptr: *const u8,
    ref_len: usize,
    got_ptr: *const u8,
    got_len: usize,
    out_ptr: *mut *const u8,
    out_code_len: *mut usize,
) -> usize {
    let (Some(ref_text), Some(got)) = (unsafe { read_utf8(ref_ptr, ref_len) }, unsafe {
        read_utf8(got_ptr, got_len)
    }) else {
        return UNCHANGED;
    };
    let Some((code, remaining)) = code_region(ref_text, got) else {
        return UNCHANGED;
    };
    SCRATCH.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        buf.extend_from_slice(code.as_bytes());
        buf.extend_from_slice(remaining.as_bytes());
        unsafe {
            *out_ptr = buf.as_ptr();
            *out_code_len = code.len();
        }
        buf.len()
    })
}

/// Compute markdown table `cells` for a single table block.
/// Returns `UNCHANGED` if `s.starts_with('<')` (caller falls back to BeautifulSoup).
/// Otherwise writes length-prefixed rows/cells:
/// `row_count: u32 LE`, then for each row `col_count: u32 LE`, then `len: u32 LE` + UTF-8 bytes.
///
/// # Safety
/// `ptr` must be valid for `len` bytes (or null if `len == 0`). `out_ptr` must be valid to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ab_md_table_cells(
    ptr: *const u8,
    len: usize,
    out_ptr: *mut *const u8,
) -> usize {
    let Some(s) = (unsafe { read_utf8(ptr, len) }) else {
        return UNCHANGED;
    };
    let Some(rows) = markdown_table_cells(s) else {
        return UNCHANGED;
    };
    SCRATCH.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        buf.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for row in &rows {
            buf.extend_from_slice(&(row.len() as u32).to_le_bytes());
            for c in row {
                buf.extend_from_slice(&(c.len() as u32).to_le_bytes());
                buf.extend_from_slice(c.as_bytes());
            }
        }
        unsafe {
            *out_ptr = buf.as_ptr();
        }
        buf.len()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compact() {
        assert_eq!(compact("  hello\t\nworld  "), "hello world");
        assert_eq!(compact("a − b ‘c’ “d”"), "a - b 'c' \"d\"");
        assert_eq!(compact("ﬁ"), "fi");
        assert!(compact_is_unchanged("hello world"));
        assert!(!compact_is_unchanged("hello  world"));
        assert!(!compact_is_unchanged(" hello"));
        assert!(!compact_is_unchanged("hello "));
    }

    #[test]
    fn test_normalize_eq() {
        assert_eq!(
            normalize_eq(r"\left( x^{2} \right) \quad + \dfrac{1}{2}"),
            r"(x^2)+\frac{1}{2}"
        );
        assert_eq!(
            normalize_eq(r"\\left x^{\prime\prime} \operatorname{atan}(x)"),
            r"\\leftx''\arctan(x)"
        );
        assert_eq!(normalize_eq(r"f{(x+1)} + y_{i}"), r"f(x+1)+y_i");
    }

    #[test]
    fn test_has_repeated_passage() {
        let chunk = "a".repeat(60);
        assert!(has_repeated_passage(&format!("{chunk}   {chunk}")));
        assert!(has_repeated_passage(&format!("{chunk}{chunk}")));
        let short = "a".repeat(59);
        assert!(!has_repeated_passage(&format!("{short} {short}")));
        let uniq: String = (0..200).map(|i| char::from(b'a' + (i % 26))).collect();
        assert!(has_repeated_passage(&uniq));
        assert!(has_repeated_passage(&format!("{chunk}\n{chunk}")));
        // `\n` IS whitespace so `\s*` matches `\n` between two 60-char non-`\n` chunks!
        let c1 = "abcdefghij".repeat(6);
        assert!(has_repeated_passage(&format!("{c1}\n{c1}")));
        // But `\n` inside the repeated chunk breaks `.`!
        let c2 = format!("{}\n{}", "abcdefghij".repeat(3), "abcdefghij".repeat(3));
        assert!(!has_repeated_passage(&format!("{c2} {c2}")));
    }

    #[test]
    fn test_prose() {
        assert_eq!(
            prose("# Title\n\nHello $x_1$ **world**!"),
            "Title Hello x_1 world!"
        );
        assert_eq!(prose("word-\nbreak and $$y=1$$"), "wordbreak and");
        assert_eq!(prose("```py\ncode()\n```\nafter"), "after");
        assert_eq!(prose("![alt](a.png) text"), "text");
    }

    #[test]
    fn test_order_score() {
        assert_eq!(
            order_score(
                "# Title\n\nOne line\n\nTwo lines",
                "title two lines one line"
            ),
            2.0 / 3.0
        );
        assert_eq!(order_score("One\n\nTwo", "One Two"), 1.0);
    }

    #[test]
    fn test_headings_and_code_region() {
        let r = "# Ex\n```python\npython\nx = 1\n```\n## Next\n";
        let g = "# Ex\nx = 1\n## Next\ntail";
        let (code, rem) = code_region(r, g).unwrap();
        assert_eq!(code, "x = 1");
        assert_eq!(rem, "# Ex\n## Next\ntail");
    }

    #[test]
    fn test_md_table_cells() {
        let tbl = "| A | B |\n|---|---|\n| $1$ | 2\\% |";
        let got = markdown_table_cells(tbl).unwrap();
        assert_eq!(got, vec![vec!["A", "B"], vec!["1", "2%"]]);
        assert!(markdown_table_cells("<table></table>").is_none());
    }
}
