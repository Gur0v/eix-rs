//! String helpers.

use crate::say_error;
use crate::tk::fmt::tr;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::ffi::CString;

pub const SPACES: &str = " \t\r\n";
pub const SHELLSPECIAL: &str = " \t\r\n\"'`${}()[]<>?*~;|&#";
pub const DOUBLEQUOTES: &str = "\"$\\";
pub const NPOS: usize = usize::MAX;

pub type WordSet = BTreeSet<String>;

pub fn is_numeric(s: &str) -> bool {
    s.bytes().all(|c| c.is_ascii_digit())
}

/// strtoul(s, NULL, 10): leading digits after optional spaces and sign, 0 if there are none.
pub fn atou(s: &str) -> u64 {
    atos(s) as u64
}

/// strtoll(s, NULL, 10)
pub fn atos(s: &str) -> i64 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let end = s.bytes().position(|c| !c.is_ascii_digit()).unwrap_or(s.len());
    if end == 0 {
        return 0;
    }
    let v = s[..end].parse::<i64>().unwrap_or(i64::MAX);
    if neg { -v } else { v }
}

/// Position of the first byte of `at` (ASCII) in `s` from `pos`, or NPOS.
pub fn find_first_of(s: &str, at: &str, pos: usize) -> usize {
    match s.as_bytes().get(pos..) {
        Some(r) => r.iter().position(|c| at.as_bytes().contains(c)).map_or(NPOS, |i| i + pos),
        None => NPOS,
    }
}

pub fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\r', '\n'])
}

/// Replace sequences of spaces by one space, removing leading and trailing ones.
pub fn trimall(s: &str) -> String {
    split(s).join(" ")
}

pub fn optional_append(s: &mut String, c: char) {
    if !s.ends_with(c) {
        s.push(c);
    }
}

/// Split "slot/subslot" in place; slot "0" becomes empty. Returns the subslot.
/// A subslot "0" is dropped; this is only appropriate for masks.
pub fn slot_subslot(slot: &mut String) -> Option<String> {
    let mut sub = None;
    if let Some(sep) = slot.find('/') {
        sub = Some(slot[sep + 1..].to_string()).filter(|s| s != "0");
        slot.truncate(sep);
    }
    if slot == "0" {
        slot.clear();
    }
    sub
}

/// Split "slot/subslot"; slot "0" becomes empty. The subslot is kept verbatim.
pub fn slot_subslot_full(full: &str) -> (String, String) {
    let (slot, sub) = full.split_once('/').unwrap_or((full, ""));
    (if slot == "0" { "" } else { slot }.to_string(), sub.to_string())
}

/// Position of the start of the version in an atom like foobar-1.2.3.
pub fn start_of_version(s: &str, allow_star: bool) -> Option<usize> {
    let b = s.as_bytes();
    let mut x = None;
    let mut i = 1;
    while i < b.len() && b[i] != b':' && b[i] != b'[' {
        i += 1;
        if b[i - 1] == b'-'
            && let Some(&c) = b.get(i)
            && (c.is_ascii_digit() || (allow_star && c == b'*'))
        {
            x = Some(i);
        }
    }
    x
}

/// Split foobar-1.2.3 into (foobar, 1.2.3).
pub fn explode_atom(s: &str) -> Option<(&str, &str)> {
    start_of_version(s, false).map(|x| (&s[..x - 1], &s[x..]))
}

pub fn get_escape(c: char) -> char {
    match c {
        '\0' | '\\' => '\\',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{8}',
        'a' => '\u{7}',
        c => c,
    }
}

/// Resolve escapes. As in the original, a resolved backslash is considered again
/// as the start of an escape.
pub fn unescape_string(s: &mut String) {
    let mut pos = 0;
    while let Some(p) = s[pos..].find('\\').map(|i| i + pos) {
        let Some(c) = s[p + 1..].chars().next() else { return };
        let e = get_escape(c);
        s.replace_range(p..p + 1 + c.len_utf8(), e.encode_utf8(&mut [0; 4]));
        pos = p;
    }
}

/// Escape all characters of `at` and backslashes.
pub fn escape_string(s: &str, at: &str) -> String {
    let mut r = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c == '\\' || at.contains(c) {
            r.push('\\');
        }
        r.push(c);
    }
    r
}

fn erase_escapes(s: &str, at: &str) -> String {
    let mut s = s.to_string();
    let mut pos = 0;
    while let Some(i) = s[pos..].find('\\') {
        pos += i + 1;
        match s[pos..].chars().next() {
            None => {
                s.pop();
                break;
            }
            Some(c) if c == '\\' || at.contains(c) => {
                s.remove(pos - 1);
            }
            _ => {}
        }
    }
    s
}

/// Split a string at any of the (ASCII) characters `at`.
pub fn split_at(s: &str, handle_escape: bool, at: &str, ignore_empty: bool) -> Vec<String> {
    let mut vec = Vec::new();
    let b = s.as_bytes();
    let mut push = |r: &str| {
        let r = if handle_escape { erase_escapes(r, at) } else { r.to_string() };
        if !(ignore_empty && r.is_empty()) {
            vec.push(r);
        }
    };
    let (mut last, mut pos) = (0, 0);
    loop {
        pos = find_first_of(s, at, pos);
        if pos == NPOS {
            break;
        }
        if handle_escape && b[..pos].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1 {
            pos += 1;
            continue;
        }
        push(&s[last..pos]);
        pos += 1;
        last = pos;
    }
    push(&s[last..]);
    vec
}

/// Split at spaces, ignoring empty parts.
pub fn split(s: &str) -> Vec<String> {
    words(s).map(str::to_string).collect()
}

pub fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split([' ', '\t', '\r', '\n']).filter(|w| !w.is_empty())
}

pub fn split_escaped(s: &str) -> Vec<String> {
    split_at(s, true, SPACES, true)
}

/// Append with glue if the destination is nonempty.
pub fn join_to<S: AsRef<str>>(s: &mut String, vec: impl IntoIterator<Item = S>, glue: &str) {
    for w in vec {
        if !s.is_empty() {
            s.push_str(glue);
        }
        s.push_str(w.as_ref());
    }
}

pub fn join<S: AsRef<str>>(vec: impl IntoIterator<Item = S>, glue: &str) -> String {
    let mut s = String::new();
    join_to(&mut s, vec, glue);
    s
}

/// Resolve a list of -/+ keywords into the set.
/// Returns true if there was a -keyword (contained in warnignore, if given) which did not apply.
pub fn resolve_plus_minus<S: AsRef<str>>(
    s: &mut WordSet,
    l: impl IntoIterator<Item = S>,
    warnignore: Option<&WordSet>,
) -> bool {
    let mut minuskeyword = false;
    for it in l {
        let it = it.as_ref();
        if it.is_empty() {
            continue;
        }
        if let Some(r) = it.strip_prefix('+') {
            say_error!(tr("flags should not start with a '+': %s"), it);
            s.insert(r.to_string());
            continue;
        }
        if let Some(key) = it.strip_prefix('-') {
            if it == "-*" {
                s.clear();
                continue;
            }
            if it == "-~*" {
                s.retain(|i| !(i.len() >= 2 && i.starts_with('~')));
            }
            if s.remove(key) {
                continue;
            }
            if warnignore.is_none_or(|w| w.contains(key)) {
                minuskeyword = true;
            }
        }
        s.insert(it.to_string());
    }
    minuskeyword
}

fn fnmatch_flags(pattern: &str, s: &str, flags: i32) -> bool {
    let (Ok(p), Ok(s)) = (CString::new(pattern), CString::new(s)) else { return false };
    // SAFETY: both are valid NUL-terminated strings.
    unsafe { libc::fnmatch(p.as_ptr(), s.as_ptr(), flags) == 0 }
}

/// Match with fnmatch(3) without flags.
pub fn fnmatch(pattern: &str, s: &str) -> bool {
    fnmatch_flags(pattern, s, 0)
}

/// Match with fnmatch(3) such that wildcards do not match a slash.
pub fn fnmatch_nocase(pattern: &str, s: &str) -> bool {
    fnmatch_flags(pattern, s, libc::FNM_CASEFOLD)
}

pub fn fnmatch_path(pattern: &str, s: &str) -> bool {
    fnmatch_flags(pattern, s, libc::FNM_PATHNAME)
}

pub fn is_valid_pkgpath(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '/')
}

/// Number of characters of an UTF-8 string.
pub fn utf8size(s: &str) -> usize {
    s.chars().count()
}

/// Sort like std::sort for up to 16 elements. Unlike sort_by() this cannot panic if the order is
/// inconsistent, which happens for versions with garbage.
// shortcut: quadratic time, use a merge sort if thousands of versions must be sorted
pub fn insertion_sort<T>(v: &mut [T], cmp: impl Fn(&T, &T) -> Ordering) {
    for i in 1..v.len() {
        if cmp(&v[i], &v[0]) == Ordering::Less {
            v[..=i].rotate_right(1);
            continue;
        }
        let mut j = i;
        while j > 1 && cmp(&v[j], &v[j - 1]) == Ordering::Less {
            v.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Natural order: sequences of digits are compared as numbers.
pub fn natcmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let char_cmp = |c: u8, d: u8| if c as i8 > d as i8 { 1 } else { -1 };
    let result = |numerical: i32, zeroes: i32| if numerical == 0 { zeroes } else { numerical };
    let (mut i, mut j) = (0, 0);
    let (mut numerical, mut zeroes) = (0, 0);
    let mut number = false;
    let r = loop {
        if i >= a.len() {
            break if j >= b.len() { result(numerical, zeroes) } else { -1 };
        }
        if j >= b.len() {
            break 1;
        }
        let (mut c, mut d) = (a[i], b[j]);
        if c == d {
            if c != b'0' {
                if c.is_ascii_digit() {
                    if !number {
                        number = true;
                        (numerical, zeroes) = (0, 0);
                    }
                } else {
                    let r = result(numerical, zeroes);
                    if r != 0 {
                        break r;
                    }
                    number = false;
                    (numerical, zeroes) = (0, 0);
                }
            }
        } else if number {
            if c.is_ascii_digit() {
                if !d.is_ascii_digit() {
                    break 1;
                }
                if numerical == 0 {
                    numerical = char_cmp(c, d);
                }
            } else if d.is_ascii_digit() {
                break -1;
            } else {
                let r = result(numerical, zeroes);
                break if r != 0 { r } else { char_cmp(c, d) };
            }
        } else if c == b'0' {
            if !d.is_ascii_digit() {
                break char_cmp(c, d);
            }
            while c == b'0' {
                i += 1;
                c = a.get(i).copied().unwrap_or(0);
            }
            if c == d {
                (numerical, zeroes) = (0, 1);
            } else if c.is_ascii_digit() {
                numerical = (c > d) as i32;
            } else {
                break -1;
            }
            number = true;
        } else if d == b'0' {
            if !c.is_ascii_digit() {
                break char_cmp(c, d);
            }
            while d == b'0' {
                j += 1;
                d = b.get(j).copied().unwrap_or(0);
            }
            if c == d {
                (numerical, zeroes) = (0, -1);
            } else if d.is_ascii_digit() {
                numerical = (c > d) as i32;
            } else {
                break 1;
            }
            number = true;
        } else if c.is_ascii_digit() && d.is_ascii_digit() {
            zeroes = 0;
            numerical = char_cmp(c, d);
            number = true;
        } else {
            break char_cmp(c, d);
        }
        i += 1;
        j += 1;
    };
    r.cmp(&0)
}

/// Compare strings of digits by value, ignoring leading zeroes.
pub fn numeric_compare(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting() {
        assert_eq!(split_at(r"a\ b c\\ d", true, " ", true), ["a b", r"c\", "d"]);
        assert_eq!(split_at("a::b", false, ":", false), ["a", "", "b"]);
        assert_eq!(explode_atom("foo-bar-1.2-r3:0"), Some(("foo-bar", "1.2-r3:0")));
        assert_eq!(explode_atom("foo-bar"), None);
    }

    #[test]
    fn order() {
        assert_eq!(natcmp("a9", "a10"), Ordering::Less);
        assert_eq!(natcmp("a01", "a1"), Ordering::Greater);
        assert_eq!(numeric_compare("010", "9"), Ordering::Greater);
    }
}
