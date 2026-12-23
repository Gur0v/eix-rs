//! Lists of masks and their preparation from files

use crate::portage::mask::{Mask, MaskType, SET_CATEGORY};
use crate::portage::package::Package;
use crate::portage::version::{Parsed, Version, red};
use crate::tk::files::pushback_lines;
use crate::tk::parseerror::ParseError;
use crate::tk::strutil::{fnmatch_path, split, trim};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// Masks sorted by category/name, wildcards coming first, and then by priority
#[derive(Clone, Default)]
pub struct MaskList {
    exact: BTreeMap<String, Vec<Mask>>,
    wildcards: BTreeMap<String, Vec<Mask>>,
}

/// Collects comment lines preceding masks
#[derive(Default)]
struct Comments {
    lines: Vec<String>,
    finished: bool,
}

impl Comments {
    fn add(&mut self, line: &str) {
        if self.finished {
            *self = Comments::default();
        }
        self.lines.push(trim(line).to_string());
    }

    /// The comments without leading and trailing empty lines
    fn get(&mut self) -> Option<Rc<Vec<String>>> {
        let begin = self.lines.iter().position(|l| !l.is_empty())?;
        let end = self.lines.iter().rposition(|l| !l.is_empty())?;
        self.lines = self.lines[begin..=end].to_vec();
        Some(Rc::new(self.lines.clone()))
    }
}

impl MaskList {
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.wildcards.is_empty()
    }

    pub fn match_name(&self, p: &Package) -> bool {
        !self.get(p).is_empty()
    }

    fn get_full(&self, full: &str) -> Vec<&Mask> {
        let wildcards = self.wildcards.iter().filter(|w| fnmatch_path(w.0, full));
        wildcards.map(|w| w.1).chain(self.exact.get(full)).flatten().collect()
    }

    pub fn get(&self, p: &Package) -> Vec<&Mask> {
        if self.is_empty() { Vec::new() } else { self.get_full(&p.full_name()) }
    }

    pub fn get_setname(&self, name: &str) -> Vec<&Mask> {
        self.get_full(&format!("{SET_CATEGORY}/{name}"))
    }

    pub fn add(&mut self, m: Mask) {
        let full = format!("{}/{}", m.category, m.name);
        let map =
            if full.contains(['*', '?', '[']) { &mut self.wildcards } else { &mut self.exact };
        let list = map.entry(full).or_default();
        list.insert(list.partition_point(|x| x.priority <= m.priority), m);
    }

    /// Return true if something was added
    pub fn add_file(
        &mut self,
        file: &str,
        kind: MaskType,
        recursive: bool,
        keep_comments: bool,
        parse_error: &ParseError,
    ) -> bool {
        let mut lines = Vec::new();
        if pushback_lines(file, &mut lines, recursive, true, -(keep_comments as i32)).is_err() {
            return false;
        }
        let mut added = false;
        let mut comments = Comments::default();
        for (i, line) in lines.iter().enumerate() {
            if line.is_empty() {
                comments = Comments::default();
                continue;
            }
            if keep_comments && let Some(comment) = line.strip_prefix('#') {
                comments.add(comment);
                continue;
            }
            comments.finished = true;
            let mut m = Mask::new(kind);
            let mut err = String::new();
            let r = m.parse(line, &mut err, 1, None);
            if r != Parsed::Ok {
                parse_error.output(file, i + 1, line, &err);
            }
            if r != Parsed::Error {
                m.comments = comments.get();
                self.add(m);
                added = true;
            }
        }
        added
    }

    /// Return true if some mask potentially applied
    pub fn apply_masks(&self, p: &mut Package, check: u32) -> bool {
        let masks = self.get(p);
        let (mut had_mask, mut had_unmask) = (false, false);
        for m in &masks {
            p.versions.iter_mut().for_each(|v| m.apply(v, true, check));
            had_mask |= m.kind == MaskType::Mask;
            had_unmask |= m.kind == MaskType::Unmask;
        }
        for v in &mut p.versions {
            if had_mask && !v.was_masked {
                v.redundant |= check & red::MASK;
            }
            if had_unmask && !v.was_unmasked {
                v.redundant |= check & red::UNMASK;
            }
        }
        !masks.is_empty()
    }

    pub fn apply_set_masks(&self, v: &mut Version, set_name: &str) {
        self.get_setname(set_name).iter().for_each(|m| m.apply(v, false, 0));
    }

    /// Return true if some mask matches
    pub fn mask_matches(&self, p: &Package) -> bool {
        self.get(p).iter().any(|m| m.is_match(p))
    }

    /// Call f for each matching mask and version
    pub fn apply_items(&self, p: &mut Package, mut f: impl FnMut(&mut Version, &Mask)) {
        for m in self.get(p) {
            p.versions.iter_mut().filter(|v| m.test(v)).for_each(|v| f(v, m));
        }
    }
}

#[derive(Clone)]
struct PreEntry {
    /// The mask followed by its arguments, or a unique #... string followed by a comment line
    line: Vec<String>,
    file: usize,
    line_nr: usize,
    removed: bool,
    locally_double: bool,
}

/// The PreList is needed to prepare a MaskList:
/// One can insert and delete lines. Duplicate lines are recognized, too.
/// However, the original order is preserved.
/// Finally, the entries are collected: For the lines
///    foo/bar 1
///    foo/bar 2
///    =foo/bar-1 3
///    =foo/bar-1 4
/// the result looks like this
///   foo/bar    -> 1 2
///   =foo/bar-1 -> 3 4
/// This corresponds to portage's sorting.
#[derive(Clone, Default)]
pub struct PreList {
    order: Vec<PreEntry>,
    have: HashMap<Vec<String>, usize>,
    /// The filenames, possibly with the repository to which their masks are restricted
    files: Vec<(String, Option<String>)>,
}

impl PreList {
    pub fn push_name(&mut self, file: &str, only_repo: Option<&str>) -> usize {
        self.files.push((file.to_string(), only_repo.map(str::to_string)));
        self.files.len() - 1
    }

    /// Return true if something was changed. (This also holds for the functions below.)
    pub fn handle_file(
        &mut self,
        lines: &[String],
        file: &str,
        only_repo: Option<&str>,
        only_add: bool,
        keep_comments: bool,
    ) -> bool {
        let file = self.push_name(file, only_repo);
        let mut changed = false;
        for (i, line) in lines.iter().enumerate() {
            changed |= if keep_comments && (line.is_empty() || line.starts_with('#')) {
                let unique = format!("#{}", self.order.len());
                self.add_splitted(vec![unique, line.clone()], file, i + 1);
                false
            } else if let Some(rest) = line.strip_prefix('-').filter(|_| !only_add) {
                self.remove_line(rest)
            } else {
                self.add_line(line, file, i + 1)
            }
        }
        changed
    }

    pub fn add_line(&mut self, line: &str, file: usize, line_nr: usize) -> bool {
        self.add_splitted(split(line), file, line_nr)
    }

    fn add_splitted(&mut self, line: Vec<String>, file: usize, line_nr: usize) -> bool {
        if line.is_empty() {
            return false;
        }
        let Some(i) = self.have.get(&line) else {
            self.have.insert(line.clone(), self.order.len());
            let (removed, locally_double) = (false, false);
            self.order.push(PreEntry { line, file, line_nr, removed, locally_double });
            return true;
        };
        let e = &mut self.order[*i];
        (e.file, e.line_nr) = (file, line_nr);
        if !e.removed {
            e.locally_double = true;
        }
        std::mem::take(&mut e.removed)
    }

    pub fn remove_line(&mut self, line: &str) -> bool {
        match self.have.get(&split(line)) {
            Some(i) => !std::mem::replace(&mut self.order[*i].removed, true),
            None => false,
        }
    }

    pub fn remove_all(&mut self) -> bool {
        let mut ret = false;
        for e in &mut self.order {
            ret |= !std::mem::replace(&mut e.removed, true);
        }
        ret
    }

    /// Fill the list with accept_keywords, raised_arch being the default
    pub fn initialize_keywords(
        &mut self,
        list: &mut MaskList,
        raised_arch: &str,
        parse_error: &ParseError,
    ) {
        self.initialize(list, MaskType::None, parse_error, |m, args| {
            m.keywords =
                if args.is_empty() { raised_arch.to_string() } else { args.join(" ") };
        });
    }

    /// Fill the list, calling payload with each new mask and its arguments; clear this instance.
    pub fn initialize(
        &mut self,
        list: &mut MaskList,
        kind: MaskType,
        parse_error: &ParseError,
        payload: impl Fn(&mut Mask, Vec<String>),
    ) {
        let PreList { order, files, .. } = std::mem::take(self);
        let order: Vec<_> = order.into_iter().filter(|e| !e.removed).collect();
        // The result contains for each line the data of all lines with this mask.
        let mut result: HashMap<&str, PreEntry> = HashMap::new();
        for e in &order {
            match result.get_mut(e.line[0].as_str()) {
                Some(r) => {
                    let mut line = std::mem::take(&mut r.line);
                    line.extend_from_slice(&e.line[1..]);
                    *r = PreEntry { line, ..*e };
                }
                None => {
                    result.insert(&e.line[0], e.clone());
                }
            }
        }
        let mut comments = Comments::default();
        let mut last_file = 0;
        for e in &order {
            let e = &result[e.line[0].as_str()];
            let mut name = e.line[0].as_str();
            if e.file != last_file {
                comments = Comments { lines: Vec::new(), ..comments };
            }
            last_file = e.file;
            if name.starts_with('#') {
                match e.line.get(1).and_then(|l| l.strip_prefix('#')) {
                    Some(comment) => comments.add(comment),
                    None => comments = Comments::default(),
                }
                continue;
            }
            comments.finished = true;
            if kind == MaskType::InSystem {
                name = &name[1..]; // system entries start with *
            }
            let mut m = Mask::new(kind);
            let mut err = String::new();
            let (file, repo) = &files[e.file];
            let r = m.parse(name, &mut err, 1, repo.as_deref());
            if r != Parsed::Ok {
                parse_error.output(file, e.line_nr, &format!("{} ...", e.line[0]), &err);
            }
            if r != Parsed::Error {
                m.comments = comments.get();
                m.locally_double = e.locally_double;
                payload(&mut m, e.line[1..].to_vec());
                list.add(m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prelist() {
        let mut pre = PreList::default();
        let lines = ["# why", "a/b 1", "", "a/c", "a/b 2", "-a/c", "a/* 3"].map(String::from);
        assert!(pre.handle_file(&lines, "file", None, false, true));
        let mut list = MaskList::default();
        pre.initialize(&mut list, MaskType::Mask, &ParseError { tacit: false }, |m, args| {
            m.keywords = args.join(" ");
        });
        let masks = list.get(&Package::new("a", "b"));
        let keywords: Vec<_> = masks.iter().map(|m| m.keywords.as_str()).collect();
        assert_eq!(keywords, ["3", "1 2", "1 2"]);
        assert_eq!(masks[1].comments.as_ref().unwrap()[0], "why");
        assert_eq!(list.get(&Package::new("a", "c")).len(), 1);
        assert!(pre.handle_file(&["#a/b".to_string()], "", None, true, false));
        pre.initialize(&mut list, MaskType::Mask, &ParseError { tacit: false }, |_, _| panic!());
    }
}
