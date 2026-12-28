use std::ptr;

const LIMIT: usize = 65536;
const MAX_BUF: usize = 16 * 1024 * 1024;
static mut TEXT: [u8; LIMIT] = [0; LIMIT];
static mut BIG: Vec<u8> = Vec::new();
static mut ACTIVE_PTR: *mut u8 = ptr::null_mut();
static mut ACTIVE_CAP: usize = 0;

static mut OUT: Vec<u8> = Vec::new();
static mut SCRATCH: Vec<u8> = Vec::new();
static mut RESULT: [u32; 12] = [0; 12];

// Reusable open-addressed hash table storing (start, len, hash) offsets into a single slice.
// Avoids per-call heap allocation and shrinks .wasm by avoiding std::collections::HashSet.
#[derive(Clone, Copy)]
struct Slot {
    start: u32,
    len: u32,
    hash: u32, // 0 == empty; we map real hashes to >= 1
}

const EMPTY_SLOT: Slot = Slot { start: 0, len: 0, hash: 0 };
static mut TABLE_SLOTS: Vec<Slot> = Vec::new();

#[unsafe(no_mangle)]
pub fn input() -> *mut u8 {
    unsafe {
        let p = (&raw mut TEXT).cast::<u8>();
        ACTIVE_PTR = p;
        ACTIVE_CAP = LIMIT;
        p
    }
}

#[unsafe(no_mangle)]
pub fn reserve(len: usize) -> *mut u8 {
    if len <= LIMIT {
        return input();
    }
    if len > MAX_BUF {
        return ptr::null_mut();
    }
    unsafe {
        let big = &mut *(&raw mut BIG);
        if big.capacity() < len {
            let need = len - big.len();
            if big.try_reserve(need).is_err() {
                return ptr::null_mut();
            }
        }
        big.set_len(len);
        let p = big.as_mut_ptr();
        ACTIVE_PTR = p;
        ACTIVE_CAP = big.capacity();
        p
    }
}

#[unsafe(no_mangle)]
pub fn out_ptr() -> *const u8 {
    unsafe { (*(&raw const OUT)).as_ptr() }
}

#[unsafe(no_mangle)]
pub fn out_len() -> usize {
    unsafe { (*(&raw const OUT)).len() }
}

unsafe fn active_slice<'a>(len: usize) -> Option<&'a [u8]> {
    unsafe {
        let (p, cap) = if ACTIVE_PTR.is_null() {
            ((&raw mut TEXT).cast::<u8>(), LIMIT)
        } else {
            (ACTIVE_PTR, ACTIVE_CAP)
        };
        if len > cap {
            return None;
        }
        Some(std::slice::from_raw_parts(p, len))
    }
}

unsafe fn active_slice_mut<'a>(len: usize) -> Option<&'a mut [u8]> {
    unsafe {
        let (p, cap) = if ACTIVE_PTR.is_null() {
            ((&raw mut TEXT).cast::<u8>(), LIMIT)
        } else {
            (ACTIVE_PTR, ACTIVE_CAP)
        };
        if len > cap {
            return None;
        }
        Some(std::slice::from_raw_parts_mut(p, len))
    }
}

#[inline]
fn is_js_ascii_ws(b: u8) -> bool {
    matches!(b, 9..=13 | 32)
}

fn has_unicode_ws(s: &[u8]) -> bool {
    let mut i = 0;
    while i < s.len() {
        let b = s[i];
        if b == 0xC2 && i + 1 < s.len() && s[i + 1] == 0xA0 {
            return true;
        }
        if b >= 0xE1 && i + 2 < s.len() {
            match (b, s[i + 1], s[i + 2]) {
                (0xE1, 0x9A, 0x80)
                | (0xE2, 0x80, 0x80..=0x8A | 0xA8 | 0xA9 | 0xAF)
                | (0xE2, 0x81, 0x9F)
                | (0xE3, 0x80, 0x80)
                | (0xEF, 0xBB, 0xBF) => return true,
                _ => {}
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn is_ascii_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn hash32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h = (h ^ b as u32).wrapping_mul(0x0100_0193);
    }
    h ^= h >> 16;
    if h == 0 { 1 } else { h }
}

struct OffsetSet<'a> {
    base: &'a [u8],
    slots: &'static mut Vec<Slot>,
    len: usize,
}

impl<'a> OffsetSet<'a> {
    fn new(base: &'a [u8], expected: usize) -> Self {
        let size = (expected.max(16) * 2).next_power_of_two();
        let slots = unsafe { &mut *(&raw mut TABLE_SLOTS) };
        slots.clear();
        slots.resize(size, EMPTY_SLOT);
        Self { base, slots, len: 0 }
    }

    fn grow(&mut self) {
        let old = std::mem::take(self.slots);
        let new_size = old.len() * 2;
        let mask = new_size - 1;
        self.slots.resize(new_size, EMPTY_SLOT);
        for slot in old {
            if slot.hash != 0 {
                let mut idx = (slot.hash as usize) & mask;
                while self.slots[idx].hash != 0 {
                    idx = (idx + 1) & mask;
                }
                self.slots[idx] = slot;
            }
        }
    }

    #[inline]
    fn insert_range(&mut self, start: usize, len: usize) -> bool {
        if self.len * 2 >= self.slots.len() {
            self.grow();
        }
        let s = &self.base[start..start + len];
        let h = hash32(s);
        let mask = self.slots.len() - 1;
        let mut idx = (h as usize) & mask;
        loop {
            let slot = self.slots[idx];
            if slot.hash == 0 {
                self.slots[idx] = Slot { start: start as u32, len: len as u32, hash: h };
                self.len += 1;
                return true;
            }
            if slot.hash == h
                && slot.len as usize == len
                && &self.base[slot.start as usize..slot.start as usize + len] == s
            {
                return false;
            }
            idx = (idx + 1) & mask;
        }
    }

    #[inline]
    fn contains(&self, s: &[u8]) -> bool {
        let h = hash32(s);
        let mask = self.slots.len() - 1;
        let mut idx = (h as usize) & mask;
        loop {
            let slot = self.slots[idx];
            if slot.hash == 0 {
                return false;
            }
            if slot.hash == h
                && slot.len as usize == s.len()
                && &self.base[slot.start as usize..slot.start as usize + slot.len as usize] == s
            {
                return true;
            }
            idx = (idx + 1) & mask;
        }
    }

    #[inline]
    fn remove(&mut self, s: &[u8]) -> bool {
        let h = hash32(s);
        let mask = self.slots.len() - 1;
        let mut idx = (h as usize) & mask;
        loop {
            let slot = self.slots[idx];
            if slot.hash == 0 {
                return false;
            }
            if slot.hash == h
                && slot.len as usize == s.len()
                && &self.base[slot.start as usize..slot.start as usize + slot.len as usize] == s
            {
                self.slots[idx] = EMPTY_SLOT;
                self.len -= 1;
                let mut hole = idx;
                let mut cur = (idx + 1) & mask;
                while self.slots[cur].hash != 0 {
                    let ideal = (self.slots[cur].hash as usize) & mask;
                    let need_move = if hole <= cur {
                        ideal <= hole || ideal > cur
                    } else {
                        ideal <= hole && ideal > cur
                    };
                    if need_move {
                        self.slots[hole] = self.slots[cur];
                        self.slots[cur] = EMPTY_SLOT;
                        hole = cur;
                    }
                    cur = (cur + 1) & mask;
                }
                return true;
            }
            idx = (idx + 1) & mask;
        }
    }
}

// ---- numericTable ----

fn scan_numeric(text: &[u8]) -> i32 {
    let (mut rows, mut digits, mut gap) = (0u32, 0u32, 2u32);
    for (i, &c) in text.iter().enumerate() {
        match c {
            10 => {
                digits = 0;
                gap = 2;
            }
            9..=13 | 32 => gap += 1,
            128..=255 => return -1,
            _ => {
                if gap >= 2
                    && (c.is_ascii_digit()
                        || matches!(c, b'+' | b'-')
                            && text.get(i + 1).is_some_and(u8::is_ascii_digit))
                {
                    digits += 1;
                    if digits == 3 {
                        rows += 1;
                        if rows == 3 {
                            return 1;
                        }
                    }
                }
                gap = 0;
            }
        }
    }
    0
}

#[unsafe(no_mangle)]
pub fn numeric(len: usize) -> i32 {
    let Some(text) = (unsafe { active_slice(len) }) else {
        return -1;
    };
    scan_numeric(text)
}

// ---- compareWords ----

#[inline]
fn is_ident(word: &[u8]) -> bool {
    let n = word.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    n > 0 && n + 1 < word.len() && word[n] == b'_'
}

fn trim_js_ascii(s: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < s.len() && is_js_ascii_ws(s[start]) {
        start += 1;
    }
    let mut end = s.len();
    while end > start && is_js_ascii_ws(s[end - 1]) {
        end -= 1;
    }
    &s[start..end]
}

fn compare_into(reference: &mut [u8], md: &mut [u8], out: &mut [u32; 12]) {
    let md_base = md.as_ptr() as usize;
    {
        let mut lines = OffsetSet::new(md, md.len() / 100 + 8);
        for line in md.split(|c| *c == b'\n') {
            let line = trim_js_ascii(line);
            if line.len() > 80 {
                let start = line.as_ptr() as usize - md_base;
                if !lines.insert_range(start, line.len()) {
                    out[0] = 1;
                    break;
                }
            }
        }
    }
    reference.make_ascii_lowercase();
    md.make_ascii_lowercase();
    let mut found = OffsetSet::new(md, md.len() / 6 + 16);
    let mut i = 0;
    while i < md.len() {
        if is_ascii_word(md[i]) {
            let start = i;
            i += 1;
            while i < md.len() && is_ascii_word(md[i]) {
                i += 1;
            }
            if i - start >= 4 {
                found.insert_range(start, i - start);
            }
        } else {
            i += 1;
        }
    }
    i = 0;
    while i < reference.len() {
        if is_ascii_word(reference[i]) {
            let start = i;
            i += 1;
            while i < reference.len() && is_ascii_word(reference[i]) {
                i += 1;
            }
            let len = i - start;
            if len >= 4 {
                out[1] += 1;
                let word = &reference[start..i];
                if !found.contains(word) {
                    out[2] += 1;
                    if out[3] < 4 && is_ident(word) {
                        let at = 4 + 2 * out[3] as usize;
                        out[at] = start as u32;
                        out[at + 1] = i as u32;
                        out[3] += 1;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
}

#[unsafe(no_mangle)]
pub fn compare(reference_len: usize, len: usize) -> *const u32 {
    if reference_len > len {
        return ptr::null();
    }
    let Some(data) = (unsafe { active_slice_mut(len) }) else {
        return ptr::null();
    };
    let (reference, md) = data.split_at_mut(reference_len);
    let mut res = [0u32; 12];
    compare_into(reference, md, &mut res);
    unsafe {
        RESULT = res;
        (&raw const RESULT).cast()
    }
}

// ---- safeHtml ----

fn is_allowed_tag(lower: &[u8]) -> bool {
    matches!(
        lower,
        b"table"
            | b"thead"
            | b"tbody"
            | b"tfoot"
            | b"tr"
            | b"th"
            | b"td"
            | b"br"
            | b"sup"
            | b"sub"
            | b"b"
            | b"i"
            | b"em"
            | b"strong"
    )
}

fn push_escaped_slice(out: &mut Vec<u8>, s: &[u8]) {
    let mut start = 0;
    for (i, &b) in s.iter().enumerate() {
        let rep: &[u8] = match b {
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'&' => b"&amp;",
            _ => continue,
        };
        if i > start {
            out.extend_from_slice(&s[start..i]);
        }
        out.extend_from_slice(rep);
        start = i + 1;
    }
    if start < s.len() {
        out.extend_from_slice(&s[start..]);
    }
}

fn append_span_attrs(out: &mut Vec<u8>, attrs: &[u8]) -> bool {
    let mut i = 0;
    while i < attrs.len() {
        let b = attrs[i];
        if b >= 0x80 && matches!(b, 0xC2 | 0xE1 | 0xE2 | 0xE3 | 0xEF) {
            return false;
        }
        if (b | 32) == b'c' || (b | 32) == b'r' {
            let prev_ok = i == 0 || !is_ascii_word(attrs[i - 1]);
            if prev_ok && i + 7 <= attrs.len() {
                let name = if attrs[i..i + 7].eq_ignore_ascii_case(b"colspan") {
                    &b"colspan"[..]
                } else if attrs[i..i + 7].eq_ignore_ascii_case(b"rowspan") {
                    &b"rowspan"[..]
                } else {
                    i += 1;
                    continue;
                };
                let mut j = i + 7;
                while j < attrs.len() && is_js_ascii_ws(attrs[j]) {
                    j += 1;
                }
                if j < attrs.len() && attrs[j] == b'=' {
                    j += 1;
                    while j < attrs.len() && is_js_ascii_ws(attrs[j]) {
                        j += 1;
                    }
                    if j < attrs.len() && (attrs[j] == b'"' || attrs[j] == b'\'') {
                        j += 1;
                    }
                    let dstart = j;
                    while j < attrs.len() && j - dstart < 3 && attrs[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > dstart {
                        out.push(b' ');
                        out.extend_from_slice(name);
                        out.extend_from_slice(b"=\"");
                        out.extend_from_slice(&attrs[dstart..j]);
                        out.push(b'"');
                        if j < attrs.len() && (attrs[j] == b'"' || attrs[j] == b'\'') {
                            j += 1;
                        }
                        i = j;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    true
}

#[unsafe(no_mangle)]
pub fn safe_html(len: usize) -> usize {
    if len == 0 {
        return usize::MAX - 1;
    }
    let Some(data) = (unsafe { active_slice(len) }) else {
        return usize::MAX;
    };
    let out = unsafe { &mut *(&raw mut OUT) };
    out.clear();
    out.reserve(data.len() + 64);
    let mut i = 0;
    let mut plain_start = 0;
    let mut changed = false;

    while i < data.len() {
        let b = data[i];
        if b == b'<' {
            changed = true;
            if i > plain_start {
                out.extend_from_slice(&data[plain_start..i]);
            }
            let mut j = i + 1;
            let closing = j < data.len() && data[j] == b'/';
            if closing {
                j += 1;
            }
            if j < data.len() && data[j].is_ascii_alphabetic() {
                let name_start = j;
                j += 1;
                while j < data.len() && data[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                let name_end = j;
                if j >= data.len() || !is_ascii_word(data[j]) {
                    let attrs_start = j;
                    while j < data.len() && data[j] != b'<' && data[j] != b'>' {
                        j += 1;
                    }
                    if j < data.len() && data[j] == b'>' {
                        let name_raw = &data[name_start..name_end];
                        let mut lower = [0u8; 8];
                        let allowed = name_raw.len() <= 6 && {
                            for (k, &ch) in name_raw.iter().enumerate() {
                                lower[k] = ch.to_ascii_lowercase();
                            }
                            is_allowed_tag(&lower[..name_raw.len()])
                        };
                        if !allowed {
                            push_escaped_slice(out, &data[i..=j]);
                        } else if closing {
                            out.extend_from_slice(b"</");
                            out.extend_from_slice(&lower[..name_raw.len()]);
                            out.push(b'>');
                        } else {
                            out.push(b'<');
                            out.extend_from_slice(&lower[..name_raw.len()]);
                            if !append_span_attrs(out, &data[attrs_start..j]) {
                                return usize::MAX;
                            }
                            out.push(b'>');
                        }
                        i = j + 1;
                        plain_start = i;
                        continue;
                    }
                }
            }
            out.extend_from_slice(b"&lt;");
            i += 1;
            plain_start = i;
        } else if b == b'>' || b == b'&' {
            changed = true;
            if i > plain_start {
                out.extend_from_slice(&data[plain_start..i]);
            }
            out.extend_from_slice(if b == b'>' { b"&gt;" } else { b"&amp;" });
            i += 1;
            plain_start = i;
        } else {
            i += 1;
        }
    }
    if !changed {
        return usize::MAX - 1;
    }
    if plain_start < data.len() {
        out.extend_from_slice(&data[plain_start..]);
    }
    out.len()
}

// ---- Fused scan_issues ----

fn strip_hyphen_newlines(src: &[u8], dst: &mut Vec<u8>) -> bool {
    dst.clear();
    let mut i = 0;
    let mut changed = false;
    while i < src.len() {
        if src[i] == b'-' {
            let mut j = i + 1;
            while j < src.len() && is_js_ascii_ws(src[j]) && src[j] != b'\n' {
                j += 1;
            }
            if j < src.len() && src[j] == b'\n' {
                if !changed {
                    changed = true;
                    dst.reserve(src.len());
                    dst.extend_from_slice(&src[..i]);
                }
                i = j + 1;
                continue;
            }
        }
        if changed {
            dst.push(src[i]);
        }
        i += 1;
    }
    changed
}

fn contains_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    let n = needle_lower.len();
    if hay.len() < n {
        return false;
    }
    let f = needle_lower[0];
    let mut i = 0;
    let end = hay.len() - n + 1;
    while i < end {
        if (hay[i] | 32) == f && hay[i..i + n].eq_ignore_ascii_case(needle_lower) {
            return true;
        }
        i += 1;
    }
    false
}

fn word_match_ci(hay: &[u8], word_lower: &[u8]) -> bool {
    let n = word_lower.len();
    if hay.len() < n {
        return false;
    }
    let f = word_lower[0];
    let mut i = 0;
    let end = hay.len() - n + 1;
    while i < end {
        if (hay[i] | 32) == f
            && (i == 0 || !is_ascii_word(hay[i - 1]))
            && hay[i..i + n].eq_ignore_ascii_case(word_lower)
            && (i + n == hay.len() || !is_ascii_word(hay[i + n]))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn has_pseudocode_pattern(prose: &[u8]) -> bool {
    let has_assign = prose.windows(2).any(|w| w == b":=")
        || prose.windows(3).any(|w| w == [0xE2, 0x86, 0x90]);
    if has_assign
        && (word_match_ci(prose, b"while")
            || word_match_ci(prose, b"for")
            || word_match_ci(prose, b"if")
            || word_match_ci(prose, b"return")
            || word_match_ci(prose, b"then")
            || word_match_ci(prose, b"else"))
    {
        return true;
    }
    for line in prose.split(|&b| b == b'\n' || b == b'\r') {
        if line.len() < 12 {
            continue;
        }
        let mut i = 0;
        while i + 5 <= line.len() {
            if (line[i] | 32) == b'w'
                && (i == 0 || !is_ascii_word(line[i - 1]))
                && line[i..i + 5].eq_ignore_ascii_case(b"while")
                && (i + 5 == line.len() || !is_ascii_word(line[i + 5]))
            {
                let max_do = (i + 107).min(line.len());
                let mut d = i + 6;
                while d + 2 <= max_do {
                    if !is_ascii_word(line[d - 1])
                        && line[d..d + 2].eq_ignore_ascii_case(b"do")
                        && (d + 2 == line.len() || !is_ascii_word(line[d + 2]))
                    {
                        let max_if = (d + 104).min(line.len());
                        let mut f = d + 2;
                        while f + 2 <= max_if {
                            if (f == 0 || !is_ascii_word(line[f - 1]))
                                && line[f..f + 2].eq_ignore_ascii_case(b"if")
                                && (f + 2 == line.len() || !is_ascii_word(line[f + 2]))
                            {
                                let max_then = (f + 106).min(line.len());
                                let mut t = f + 3;
                                while t + 4 <= max_then {
                                    if !is_ascii_word(line[t - 1])
                                        && line[t..t + 4].eq_ignore_ascii_case(b"then")
                                        && (t + 4 == line.len() || !is_ascii_word(line[t + 4]))
                                    {
                                        return true;
                                    }
                                    t += 1;
                                }
                            }
                            f += 1;
                        }
                    }
                    d += 1;
                }
            }
            i += 1;
        }
    }
    false
}

fn has_figure_caption(text: &[u8]) -> bool {
    let mut i = 0;
    let mut at_line_start = true;
    while i < text.len() {
        if at_line_start {
            while i < text.len() && is_js_ascii_ws(text[i]) {
                i += 1;
            }
            if i < text.len() && (text[i] | 32) == b'f' {
                let rest = &text[i..];
                let skip = if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case(b"figure") {
                    6
                } else if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case(b"fig.") {
                    4
                } else if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"fig") {
                    3
                } else {
                    0
                };
                if skip > 0 {
                    let mut j = i + skip;
                    while j < text.len() && is_js_ascii_ws(text[j]) {
                        j += 1;
                    }
                    let dstart = j;
                    while j < text.len() && text[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > dstart
                        && j < text.len()
                        && (text[j] == b'.' || text[j] == b':' || is_js_ascii_ws(text[j]))
                    {
                        return true;
                    }
                }
            }
            at_line_start = false;
        }
        if i < text.len() && text[i] == b'\n' {
            at_line_start = true;
        }
        i += 1;
    }
    false
}

fn has_markdown_image(prose: &[u8]) -> bool {
    let mut i = 0;
    while i < prose.len() {
        if prose[i] == b'!' && i + 1 < prose.len() && prose[i + 1] == b'[' {
            let mut j = i + 2;
            while j < prose.len() && prose[j] != b']' {
                j += 1;
            }
            if j + 2 < prose.len() && prose[j] == b']' && prose[j + 1] == b'(' {
                let mut k = j + 2;
                while k < prose.len() && prose[k] != b')' {
                    k += 1;
                }
                if k > j + 2 && k < prose.len() && prose[k] == b')' {
                    return true;
                }
            }
        } else if prose[i] == b'<'
            && i + 4 <= prose.len()
            && prose[i + 1..i + 4].eq_ignore_ascii_case(b"img")
            && (i + 4 == prose.len() || !is_ascii_word(prose[i + 4]))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn has_colspan_2plus(prose: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 <= prose.len() {
        if prose[i] == b'<'
            && prose[i + 1..i + 3].eq_ignore_ascii_case(b"th")
            && (i + 3 == prose.len() || !is_ascii_word(prose[i + 3]))
        {
            let mut j = i + 3;
            while j < prose.len() && prose[j] != b'>' {
                if !is_ascii_word(prose[j - 1])
                    && j + 9 <= prose.len()
                    && prose[j..j + 8].eq_ignore_ascii_case(b"colspan=")
                {
                    let mut k = j + 8;
                    if k < prose.len() && (prose[k] == b'"' || prose[k] == b'\'') {
                        k += 1;
                    }
                    if k < prose.len() && (b'2'..=b'9').contains(&prose[k]) {
                        return true;
                    }
                }
                j += 1;
            }
        }
        i += 1;
    }
    false
}

fn has_table_or_matrix(prose: &[u8]) -> bool {
    if prose.contains(&b'|') || contains_ci(prose, b"<table") {
        return true;
    }
    let mut i = 0;
    while i + 12 <= prose.len() {
        if prose[i] == b'\\' && prose[i + 1..i + 7].eq_ignore_ascii_case(b"begin{") {
            let rest = &prose[i + 7..];
            if (rest.len() >= 5 && rest[..5].eq_ignore_ascii_case(b"array"))
                || (rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"tabular"))
                || (rest.len() >= 6 && rest[..6].eq_ignore_ascii_case(b"matrix"))
                || (rest.len() >= 7
                    && matches!(rest[0] | 32, b'b' | b'v' | b'p')
                    && rest[1..7].eq_ignore_ascii_case(b"matrix"))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn is_plain_numeric_cell(s: &[u8]) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut i = usize::from(s[0] == b'+' || s[0] == b'-');
    let dstart = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    if i == dstart {
        return false;
    }
    if i < s.len() && s[i] == b'.' {
        i += 1;
        let fstart = i;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
        if i == fstart {
            return false;
        }
    }
    if i < s.len() && s[i] == b'%' {
        i += 1;
    }
    i == s.len()
}

fn split_ws2_ranges(line: &[u8], base_off: usize, cols: &mut Vec<(usize, usize)>) {
    cols.clear();
    let trimmed = trim_js_ascii(line);
    if trimmed.is_empty() {
        return;
    }
    let t_off = base_off + (trimmed.as_ptr() as usize - line.as_ptr() as usize);
    let mut start = 0;
    let mut i = 0;
    while i < trimmed.len() {
        if is_js_ascii_ws(trimmed[i]) {
            let ws_start = i;
            while i < trimmed.len() && is_js_ascii_ws(trimmed[i]) {
                i += 1;
            }
            if i - ws_start >= 2 {
                cols.push((t_off + start, ws_start - start));
                start = i;
            }
        } else {
            i += 1;
        }
    }
    cols.push((t_off + start, trimmed.len() - start));
}

#[inline]
fn starts_with_signed_digit_ascii(s: &[u8]) -> bool {
    match s {
        [b'0'..=b'9', ..] => true,
        [b'+' | b'-', b'0'..=b'9', ..] => true,
        _ => false,
    }
}

fn strip_code_fences_and_scan(md: &[u8], prose: &mut Vec<u8>) -> (bool, bool, bool) {
    let mut has_assign = false;
    let mut fences = 0u32;
    for line in md.split(|&b| b == b'\n') {
        let mut i = 0;
        while i < line.len() && is_js_ascii_ws(line[i]) {
            i += 1;
        }
        if i + 3 <= line.len() && &line[i..i + 3] == b"```" {
            fences += 1;
        }
    }
    let unclosed_fence = fences % 2 == 1;

    prose.clear();
    let mut pos = 0;
    let mut changed = false;
    while pos < md.len() {
        if let Some(rel) = find_triple_tick(&md[pos..]) {
            let open = pos + rel;
            if let Some(close_rel) = find_triple_tick(&md[open + 3..]) {
                let close = open + 3 + close_rel;
                if !changed {
                    changed = true;
                    prose.reserve(md.len());
                }
                prose.extend_from_slice(&md[pos..open]);
                if open == 0 || md[open - 1] == b'\n' {
                    if let Some(nl) = md[open..close].iter().position(|&b| b == b'\n') {
                        if close > open + nl + 1 && md[close - 1] == b'\n' {
                            for line in md[open + nl + 1..close - 1].split(|&b| b == b'\n') {
                                let mut k = 0;
                                while k < line.len() && is_js_ascii_ws(line[k]) {
                                    k += 1;
                                }
                                let d0 = k;
                                while k < line.len() && line[k].is_ascii_digit() {
                                    k += 1;
                                }
                                if k > d0 {
                                    while k < line.len() && is_js_ascii_ws(line[k]) {
                                        k += 1;
                                    }
                                    if k + 2 <= line.len() && &line[k..k + 2] == b":=" {
                                        has_assign = true;
                                    }
                                }
                            }
                        }
                    }
                }
                pos = close + 3;
                continue;
            }
        }
        if changed {
            prose.extend_from_slice(&md[pos..]);
        }
        break;
    }
    (unclosed_fence, has_assign, !changed)
}

#[inline]
fn find_triple_tick(s: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 2 < s.len() {
        if s[i] == b'`' && s[i + 1] == b'`' && s[i + 2] == b'`' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn word_match_exact(hay: &[u8], cmd: &[u8]) -> bool {
    let n = cmd.len();
    if hay.len() < n {
        return false;
    }
    let f = cmd[0];
    let mut i = 0;
    let end = hay.len() - n + 1;
    while i < end {
        if hay[i] == f
            && &hay[i..i + n] == cmd
            && (i + n == hay.len() || !is_ascii_word(hay[i + n]))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn has_tag_ci(prose: &[u8], tag: &[u8]) -> bool {
    let n = tag.len();
    let mut i = 0;
    while i + 1 + n <= prose.len() {
        if prose[i] == b'<'
            && prose[i + 1..i + 1 + n].eq_ignore_ascii_case(tag)
            && (i + 1 + n == prose.len() || !is_ascii_word(prose[i + 1 + n]))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn has_pipe_table_line(prose: &[u8]) -> bool {
    for line in prose.split(|&b| b == b'\n') {
        let mut i = 0;
        while i < line.len() && is_js_ascii_ws(line[i]) {
            i += 1;
        }
        if i < line.len() && line[i] == b'|' {
            let rest = &line[i + 1..];
            if rest.len() >= 2 && rest[1..].contains(&b'|') && rest[0] != b'\r' {
                return true;
            }
        }
    }
    false
}

fn check_missing_numeric_cells(prose: &[u8], needed: &mut OffsetSet<'_>) -> bool {
    let mut tok = [0u8; 64];
    let mut tlen = 0usize;
    let mut overflow = false;
    let mut i = 0;
    let flush = |tok: &[u8], tlen: &mut usize, overflow: &mut bool, needed: &mut OffsetSet<'_>| {
        if *tlen > 0 && !*overflow {
            needed.remove(&tok[..*tlen]);
        }
        *tlen = 0;
        *overflow = false;
    };

    while i < prose.len() && needed.len > 0 {
        let b = prose[i];
        if b == b'<' && i + 2 < prose.len() && prose[i + 1] != b'>' {
            if let Some(gt) = prose[i + 1..].iter().position(|&c| c == b'>') {
                flush(&tok, &mut tlen, &mut overflow, needed);
                i += 1 + gt + 1;
                continue;
            }
        }
        if b == b'|' || is_js_ascii_ws(b) {
            flush(&tok, &mut tlen, &mut overflow, needed);
            i += 1;
            continue;
        }
        if b == 0xE2 && i + 2 < prose.len() && prose[i + 1] == 0x88 && prose[i + 2] == 0x92 {
            if tlen < tok.len() {
                tok[tlen] = b'-';
                tlen += 1;
            } else {
                overflow = true;
            }
            i += 3;
            continue;
        }
        if tlen < tok.len() {
            tok[tlen] = b;
            tlen += 1;
        } else {
            overflow = true;
        }
        i += 1;
    }
    flush(&tok, &mut tlen, &mut overflow, needed);
    needed.len > 0
}

#[unsafe(no_mangle)]
pub fn scan_issues(ref_len: usize, total_len: usize, is_code: u32) -> *const u32 {
    if ref_len > total_len {
        return ptr::null();
    }
    let Some(data) = (unsafe { active_slice_mut(total_len) }) else {
        return ptr::null();
    };
    let (reference, md) = data.split_at_mut(ref_len);
    let mut flags: u32 = 0;

    let prose_buf = unsafe { &mut *(&raw mut SCRATCH) };
    let (unclosed_fence, has_assign, prose_same) = strip_code_fences_and_scan(md, prose_buf);
    if unclosed_fence {
        flags |= 1 << 0;
    }
    if has_assign {
        flags |= 1 << 3;
    }
    if prose_same {
        flags |= 1 << 18;
    }
    let prose: &[u8] = if prose_same { md } else { prose_buf.as_slice() };
    let md_has_uni_ws = md.iter().any(|&b| b >= 0x80) && has_unicode_ws(md);
    if !md_has_uni_ws {
        flags |= 1 << 20; // fence_and_heading_ok
    }

    let mut dollars = 0u32;
    let mut eq_prose = 0u32;
    let mut has_dollar_prose = false;
    let mut has_katex = false;
    let mut has_heading = false;
    let mut has_pipe = false;
    let mut has_lt = false;
    let mut has_backslash = false;
    let mut prose_non_ascii = false;
    let mut at_line_start = true;
    let mut i = 0;
    while i < prose.len() {
        let b = prose[i];
        if b >= 0x80 {
            prose_non_ascii = true;
        } else {
            match b {
                b'$' => {
                    has_dollar_prose = true;
                    has_katex = true;
                    if i == 0 || prose[i - 1] != b'\\' {
                        dollars += 1;
                    }
                }
                b'=' => eq_prose += 1,
                b'|' => has_pipe = true,
                b'<' => has_lt = true,
                b'\\' => {
                    has_backslash = true;
                    if i + 1 < prose.len() && (prose[i + 1] == b'[' || prose[i + 1] == b'(') {
                        has_katex = true;
                    }
                }
                b'#' if at_line_start => {
                    let mut j = i;
                    while j < prose.len() && prose[j] == b'#' {
                        j += 1;
                    }
                    if j < prose.len() && is_js_ascii_ws(prose[j]) {
                        has_heading = true;
                    }
                }
                _ => {}
            }
        }
        at_line_start = b == b'\n';
        i += 1;
    }
    if dollars % 2 == 1 {
        flags |= 1 << 1;
    }
    if has_heading {
        flags |= 1 << 2;
    }
    if has_katex {
        flags |= 1 << 19;
    }

    let num_res = scan_numeric(reference);
    if num_res >= 0 {
        flags |= 1 << 16;
        if num_res == 1 {
            flags |= 1 << 4;
        }
    }

    if has_pipe || (has_lt && contains_ci(prose, b"<table")) || (has_backslash && has_table_or_matrix(prose)) {
        flags |= 1 << 5;
    }

    let eq_ref_raw = reference.iter().filter(|&&b| b == b'=').count() as u32;
    if is_code == 0 && eq_ref_raw >= 4 && eq_prose == 0 && !has_dollar_prose {
        flags |= 1 << 6;
    }

    let ref_has_non_ascii = reference.iter().any(|&b| b >= 0x80);
    let md_has_bad = md.iter().any(|&b| b >= 0x80 || b == 0x0b);
    let uni_ws = (ref_has_non_ascii && has_unicode_ws(reference))
        || (prose_non_ascii && has_unicode_ws(prose));

    let mut layout_ok = !uni_ws;
    let ref_trimmed = trim_js_ascii(reference);
    if !layout_ok {
        // Fall back to JS layout checks when Unicode whitespace is present.
    } else if ref_trimmed.is_empty() && !ref_has_non_ascii {
        let mut first_level = 0u8;
        let mut level_count = 0u32;
        let mut all_same = true;
        let mut has_numbered = false;
        let mut p = 0;
        let mut ls = true;
        while p < prose.len() {
            if ls && prose[p] == b'#' {
                let mut q = p;
                while q < prose.len() && q - p < 6 && prose[q] == b'#' {
                    q += 1;
                }
                let lvl = (q - p) as u8;
                let mut r = q;
                while r < prose.len() && is_js_ascii_ws(prose[r]) {
                    r += 1;
                }
                if r > q && r < prose.len() && !is_js_ascii_ws(prose[r]) {
                    if level_count == 0 {
                        first_level = lvl;
                    } else if lvl != first_level {
                        all_same = false;
                    }
                    level_count += 1;
                    let mut w = r;
                    while w < prose.len() && prose[w].is_ascii_alphabetic() {
                        w += 1;
                    }
                    if w < prose.len() && prose[w] >= 0x80 {
                        layout_ok = false;
                    } else if w > r {
                        let mut s = w;
                        while s < prose.len() && is_js_ascii_ws(prose[s]) {
                            s += 1;
                        }
                        if s > w {
                            let d0 = s;
                            while s < prose.len() && prose[s].is_ascii_digit() {
                                s += 1;
                            }
                            if s > d0 && s < prose.len() && (prose[s] == b'.' || prose[s] == b':') {
                                has_numbered = true;
                            }
                        }
                    }
                }
            }
            ls = prose[p] == b'\n';
            p += 1;
        }
        if layout_ok && level_count >= 2 && all_same && has_numbered {
            flags |= 1 << 13;
        }
        if has_pseudocode_pattern(prose) {
            flags |= 1 << 12;
        }
    } else if !ref_trimmed.is_empty() {
        if has_figure_caption(reference) && !has_markdown_image(prose) {
            flags |= 1 << 7;
        }
        if is_code == 0 && ref_has_non_ascii {
            let has_int_sum_ref = reference
                .windows(3)
                .any(|w| w == [0xE2, 0x88, 0xAB] || w == [0xE2, 0x88, 0x91]);
            if has_int_sum_ref {
                let has_int_sum_prose = (prose_non_ascii
                    && prose
                        .windows(3)
                        .any(|w| w == [0xE2, 0x88, 0xAB] || w == [0xE2, 0x88, 0x91]))
                    || (has_backslash
                        && (word_match_exact(prose, b"\\sum") || word_match_exact(prose, b"\\int")));
                let has_leading_eq = reference.split(|&b| b == b'\n').any(|l| {
                    let mut k = 0;
                    while k < l.len() && is_js_ascii_ws(l[k]) {
                        k += 1;
                    }
                    k < l.len() && l[k] == b'='
                });
                if eq_prose == 0 || !has_int_sum_prose || has_leading_eq {
                    let mut eq_ref_clean = 0u32;
                    let mut idx = 0;
                    while idx < reference.len() {
                        if reference[idx] == 0xCC
                            && idx + 1 < reference.len()
                            && reference[idx + 1] == 0xB8
                        {
                            let mut j = idx + 2;
                            while j < reference.len() && is_js_ascii_ws(reference[j]) {
                                j += 1;
                            }
                            if j < reference.len() && reference[j] == b'=' {
                                idx = j + 1;
                                continue;
                            }
                        }
                        if reference[idx] == b'=' {
                            eq_ref_clean += 1;
                        }
                        idx += 1;
                    }
                    if eq_ref_clean > eq_prose {
                        flags |= 1 << 8;
                    }
                }
            }
        }
        let has_html_table = has_lt && has_tag_ci(prose, b"table");
        let has_md_table_line = has_pipe && has_pipe_table_line(prose);
        if has_html_table || has_md_table_line {
            if ref_has_non_ascii {
                layout_ok = false;
            } else {
                let mut cols = Vec::with_capacity(16);
                let mut cell_rows = 0u32;
                let mut first_width = 0usize;
                let mut same_width = true;
                let mut needed_nums = OffsetSet::new(reference, 32);
                let ref_base = reference.as_ptr() as usize;

                for line in reference.split(|&b| b == b'\n') {
                    let line_off = line.as_ptr() as usize - ref_base;
                    split_ws2_ranges(line, line_off, &mut cols);
                    if cols.len() >= 2 {
                        let num_cols = cols
                            .iter()
                            .filter(|&&(s, l)| starts_with_signed_digit_ascii(&reference[s..s + l]))
                            .count();
                        if num_cols >= 2 {
                            cell_rows += 1;
                            if cell_rows == 1 {
                                first_width = cols.len();
                            } else if cols.len() != first_width {
                                same_width = false;
                            }
                            for &(s, l) in &cols {
                                if is_plain_numeric_cell(&reference[s..s + l]) {
                                    needed_nums.insert_range(s, l);
                                }
                            }
                        }
                    }
                }

                if cell_rows >= 3 {
                    if same_width {
                        let mut md_row_count = 0u32;
                        let mut any_match = false;
                        for line in prose.split(|&b| b == b'\n') {
                            let t = trim_js_ascii(line);
                            if !t.is_empty() && t[0] == b'|' {
                                md_row_count += 1;
                                let inner = t.strip_prefix(b"|").unwrap_or(t);
                                let inner = inner.strip_suffix(b"|").unwrap_or(inner);
                                if inner.split(|&b| b == b'|').count() == first_width {
                                    any_match = true;
                                    break;
                                }
                            }
                        }
                        if md_row_count > 0 && !any_match {
                            flags |= 1 << 9;
                        }
                        if has_lt && has_colspan_2plus(prose) {
                            let has_hdr = reference.split(|&b| b == b'\n').any(|line| {
                                let line_off = line.as_ptr() as usize - ref_base;
                                split_ws2_ranges(line, line_off, &mut cols);
                                cols.len() == first_width && !line.iter().any(u8::is_ascii_digit)
                            });
                            if has_hdr {
                                flags |= 1 << 10;
                            }
                        }
                    }
                    if needed_nums.len > 0 && check_missing_numeric_cells(prose, &mut needed_nums) {
                        flags |= 1 << 11;
                    }
                }
            }
        }
    } else {
        layout_ok = false;
    }
    if layout_ok {
        flags |= 1 << 17;
    }

    let mut cmp_res = [0u32; 12];
    if !ref_has_non_ascii && !md_has_bad {
        flags |= 1 << 15;
        let out = unsafe { &mut *(&raw mut OUT) };
        let stripped_changed = strip_hyphen_newlines(reference, out);
        if stripped_changed {
            let mut ref_copy = std::mem::take(out);
            compare_into(&mut ref_copy, md, &mut cmp_res);
            out.clear();
            for k in 0..cmp_res[3] as usize {
                if k > 0 {
                    out.extend_from_slice(b", ");
                }
                let s = cmp_res[4 + 2 * k] as usize;
                let e = cmp_res[5 + 2 * k] as usize;
                out.extend_from_slice(&ref_copy[s..e]);
            }
        } else {
            out.clear();
            compare_into(reference, md, &mut cmp_res);
            for k in 0..cmp_res[3] as usize {
                if k > 0 {
                    out.extend_from_slice(b", ");
                }
                let s = cmp_res[4 + 2 * k] as usize;
                let e = cmp_res[5 + 2 * k] as usize;
                out.extend_from_slice(&reference[s..e]);
            }
        }
        if cmp_res[0] != 0 {
            flags |= 1 << 14;
        }
    }

    unsafe {
        RESULT[0] = flags;
        RESULT[1] = cmp_res[1];
        RESULT[2] = cmp_res[2];
        RESULT[3] = cmp_res[3];
        RESULT[4..12].copy_from_slice(&cmp_res[4..12]);
        (&raw const RESULT).cast()
    }
}
