//! The algorithms to compare strings with the pattern

use crate::portage::package::Package;
use crate::tk::regex::{ICASE, Regex};
use crate::tk::strutil::{fnmatch_nocase, is_valid_pkgpath};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Regex,
    RegexCase,
    Exact,
    Begin,
    End,
    Substring,
    Pattern,
    /// The maximal Levenshtein distance
    Fuzzy(usize),
}

pub struct Algorithm {
    kind: Kind,
    pattern: RefCell<String>,
    simplified: Cell<bool>,
    regex: Regex,
}

thread_local! {
    /// The distance of the packages which matched
    static DISTANCES: RefCell<HashMap<String, usize>> = RefCell::default();
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b) = if a.len() > b.len() { (b, a) } else { (a, b) };
    let mut row: Vec<usize> = (0..=a.len()).collect();
    for cb in b.bytes() {
        let mut diagonal = row[0];
        row[0] += 1;
        for (i, ca) in a.bytes().enumerate() {
            let substitute = diagonal + (ca != cb) as usize;
            diagonal = row[i + 1];
            row[i + 1] = substitute.min(row[i].min(row[i + 1]) + 1);
        }
    }
    row[a.len()]
}

/// Sort packages by their Levenshtein distance if a fuzzy search matched.
pub fn sort_by_distance(matches: &mut [usize], packages: &[Package]) {
    DISTANCES.with_borrow(|d| {
        if !d.is_empty() {
            matches.sort_by_key(|i| d.get(&packages[*i].full_name()).copied().unwrap_or(0));
        }
    });
}

impl Algorithm {
    pub fn new(kind: Kind, pattern: &str) -> Self {
        let regex = match kind {
            Kind::Regex => Regex::new(pattern, ICASE),
            Kind::RegexCase => Regex::new(pattern, 0),
            _ => Regex::default(),
        };
        let pattern = RefCell::new(pattern.to_string());
        Algorithm { kind, pattern, simplified: Cell::new(false), regex }
    }

    /// Test s, which is only a part of a package name, category, or both.
    pub fn is_match_simplified(&self, s: &str, p: Option<&Package>) -> bool {
        let simplify = matches!(self.kind, Kind::Exact | Kind::Begin | Kind::End | Kind::Substring);
        if simplify && !self.simplified.replace(true) {
            // Cut out the first nonempty valid search string
            let mut pattern = self.pattern.borrow_mut();
            if let Some(i) = pattern.find(is_valid_pkgpath) {
                pattern.drain(..i);
                let end = pattern.find(|c| !is_valid_pkgpath(c)).unwrap_or(pattern.len());
                pattern.truncate(end);
            }
        }
        self.is_match(s, p)
    }

    pub fn is_match(&self, s: &str, p: Option<&Package>) -> bool {
        let pattern = self.pattern.borrow();
        let pattern = pattern.as_str();
        match self.kind {
            Kind::Regex | Kind::RegexCase => self.regex.is_match(s),
            Kind::Exact => s == pattern,
            Kind::Begin => s.starts_with(pattern),
            Kind::End => s.ends_with(pattern),
            Kind::Substring => s.contains(pattern),
            Kind::Pattern => fnmatch_nocase(pattern, s),
            Kind::Fuzzy(max) => {
                let d = levenshtein(pattern, s);
                if let Some(p) = p.filter(|_| d <= max) {
                    DISTANCES.with_borrow_mut(|map| map.insert(p.full_name(), d));
                }
                d <= max
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance() {
        for (a, b, d) in [("", "ab", 2), ("kitten", "sitting", 3), ("abc", "abc", 0)] {
            assert_eq!((levenshtein(a, b), levenshtein(b, a)), (d, d));
        }
    }

    #[test]
    fn simplify() {
        let a = Algorithm::new(Kind::Exact, "=foo:0");
        assert!(!a.is_match("foo", None));
        assert!(a.is_match_simplified("foo", None));
        assert!(a.is_match("foo", None));
    }
}
