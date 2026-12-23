//! POSIX extended regular expressions of the C library.

use crate::die;
use crate::tk::files::cstr;
use crate::tk::strutil::split_escaped;
use std::ffi::CStr;

pub const ICASE: i32 = libc::REG_ICASE;

/// An empty regular expression matches everything.
#[derive(Default)]
pub struct Regex(Option<Box<libc::regex_t>>);

impl Regex {
    pub fn new(regex: &str, flags: i32) -> Self {
        if regex.is_empty() {
            return Regex(None);
        }
        // SAFETY: regcomp initializes the structure; the error buffer size is respected.
        unsafe {
            let mut re: Box<libc::regex_t> = Box::new(std::mem::zeroed());
            let r = libc::regcomp(&mut *re, cstr(regex).as_ptr(), flags | libc::REG_EXTENDED);
            if r != 0 {
                let mut buf = [0; 512];
                libc::regerror(r, &*re, buf.as_mut_ptr(), buf.len());
                die!("regcomp(%s)", CStr::from_ptr(buf.as_ptr()).to_string_lossy());
            }
            Regex(Some(re))
        }
    }

    pub fn is_match(&self, s: &str) -> bool {
        self.find(s).is_some()
    }

    /// The first match as a byte range.
    pub fn find(&self, s: &str) -> Option<(usize, usize)> {
        let Some(re) = &self.0 else { return Some((0, s.len())) };
        let mut m = [libc::regmatch_t { rm_so: 0, rm_eo: 0 }];
        // SAFETY: re was successfully compiled and m has space for the one requested match.
        let r = unsafe { libc::regexec(&**re, cstr(s).as_ptr(), 1, m.as_mut_ptr(), 0) };
        (r == 0).then_some((m[0].rm_so as usize, m[0].rm_eo as usize))
    }
}

impl Drop for Regex {
    fn drop(&mut self) {
        if let Some(re) = &mut self.0 {
            // SAFETY: re was successfully compiled and is not used anymore.
            unsafe { libc::regfree(&mut **re) };
        }
    }
}

pub struct RegexList(Vec<Regex>);

impl RegexList {
    pub fn new(list: &str) -> Self {
        RegexList(split_escaped(list).iter().map(|s| Regex::new(s, 0)).collect())
    }

    pub fn is_match(&self, s: &str) -> bool {
        self.0.iter().any(|r| r.is_match(s))
    }
}
