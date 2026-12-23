//! Masks as in the profile or in /etc/portage/package.*

use crate::portage::package::Package;
use crate::portage::version::{BasicVersion, ExtVersion, Parsed, Reason, Version, mask, red};
use crate::tk::fmt::tr;
use crate::tk::strutil::{fnmatch, slot_subslot, start_of_version};
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq)]
pub enum MaskType {
    None,
    InProfile,
    InSystem,
    InWorld,
    Mask,
    Unmask,
    /// Not a mask but an atom "category/name-version"
    Pseudomask,
    Mark,
    /// Like Mark but the version can be specified without operator
    MarkOptional,
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    All,
    Equal,
    Less,
    LessEqual,
    GreaterEqual,
    Greater,
    Revisions,
    Glob,
    GlobExt,
    IsSet,
}

/// Operators with their priority. No operator can be a prefix of a following one.
///
/// The priority is still modified, depending on whether version-wildard,
/// slot and/or repository are specified. The result is similar to
/// best_match_to_list() from portage's portage/dep/__init__.py
/// Note that wildcards (extended syntax) have alway higher priority due to
/// our treatmeant in mask_list; we only distinguish for identical masks.
/// Thus, for example, we have the priority order
/// */* */*::foo */bar */bar::foo cat/pkg cat/pkg::foo
/// which deviates from that of portage which orders extended+repo lower:
/// */* */bar */*::foo */bar::foo cat/pkg cat/pkg::foo
const OPERATORS: [(&str, Op, u8); 8] = [
    ("<=", Op::LessEqual, 16),
    ("<", Op::Less, 16),
    (">=", Op::GreaterEqual, 16),
    (">", Op::Greater, 16),
    ("=", Op::Equal, 40),
    ("~", Op::Revisions, 32),
    ("@", Op::IsSet, 8),
    ("", Op::All, 0),
];

/// A category which may not occur (i.e. which is reserved for sets)
pub const SET_CATEGORY: &str = "@/";

#[derive(Clone)]
pub struct Mask {
    pub kind: MaskType,
    pub priority: u8,
    pub comments: Option<Reason>,
    op: Op,
    version: BasicVersion,
    pub category: String,
    pub name: String,
    slot: Option<String>,
    subslot: Option<String>,
    /// Empty if not specified
    reponame: String,
    /// The glob string for Op::GlobExt
    glob: String,
    /// Keywords (or similar data) belonging to this mask
    pub keywords: String,
    pub locally_double: bool,
    /// The index of the package set to which this belongs
    pub set: usize,
}

impl Mask {
    pub fn new(kind: MaskType) -> Self {
        Mask {
            kind,
            priority: 0,
            comments: None,
            op: Op::Equal,
            version: BasicVersion::default(),
            category: String::new(),
            name: String::new(),
            slot: None,
            subslot: None,
            reponame: String::new(),
            glob: String::new(),
            keywords: String::new(),
            locally_double: false,
            set: 0,
        }
    }

    pub fn is_set(&self) -> bool {
        self.op == Op::IsSet
    }

    /// Split a "mask string" into its components.
    /// accept_garbage is passed to BasicVersion::parse()
    pub fn parse(
        &mut self,
        s: &str,
        err: &mut String,
        accept_garbage: i8,
        default_repo: Option<&str>,
    ) -> Parsed {
        let mut s = s;
        let mut fail = |msg: &str| {
            *err = tr(msg);
            Parsed::Error
        };
        if self.kind == MaskType::Pseudomask {
            self.op = Op::Equal;
        } else if let Some(o) = OPERATORS.iter().find(|o| s.starts_with(o.0)) {
            (self.op, self.priority) = (o.1, o.2);
            s = &s[o.0.len()..];
            if self.op == Op::IsSet {
                self.category = SET_CATEGORY.to_string();
                self.name = s.to_string();
                return Parsed::Ok;
            }
        }
        let Some((category, s)) = s.split_once('/') else {
            return fail("cannot read category");
        };
        self.category = category.to_string();
        // If :... is appended, mark the slot part,
        // and if :: occurs, mark the repository part.
        // If [...] is appended (possibly after : or ::), remove it
        // (The conditions concerning the closing ] are those of the original.)
        let closed = |s: &str, start: usize| s[start + 1..].contains(']');
        let mut end = s.find(':');
        if let Some(e) = end {
            let cut = |s: &str| match s.find('[') {
                Some(u) if !closed(s, u) => s[..u].to_string(),
                _ => s.to_string(),
            };
            let source = &s[e + 1..];
            if let Some(repo) = source.strip_prefix(':') {
                self.priority += 1; // Repository (but no Slot) specified
                self.reponame = cut(repo);
            } else if let Some((slot, repo)) = source.split_once(':') {
                self.slot = Some(slot.to_string());
                let Some(repo) = repo.strip_prefix(':') else {
                    return fail(
                        "repository name must be separated with \"::\" (one \":\" is missing)",
                    );
                };
                self.priority += 3; // Slot + Repository specified
                self.reponame = cut(repo);
            } else {
                self.priority += 2; // Slot (but no Repository) specified
                self.slot = Some(cut(source));
            }
            if let Some(slot) = &mut self.slot {
                self.subslot = slot_subslot(slot);
            }
        } else {
            end = s.find('[').filter(|e| closed(s, *e));
        }
        if self.reponame.is_empty()
            && let Some(repo) = default_repo
        {
            self.reponame = repo.to_string();
        }
        // Get the rest (name-version|name)
        let stop = end.unwrap_or(s.len());
        if self.op != Op::All || self.kind == MaskType::MarkOptional {
            // Is there a version somewhere
            match start_of_version(s, true).filter(|p| *p < stop || end.is_none()) {
                None if self.op == Op::All => {}
                None => {
                    return fail(if self.kind != MaskType::Pseudomask {
                        "operator without a version part"
                    } else {
                        "version specification is missing"
                    });
                }
                Some(p) => {
                    self.name = s[..p - 1].to_string();
                    let mut version = &s[p..stop];
                    let wildcard =
                        version.find('*').filter(|_| self.kind != MaskType::Pseudomask);
                    if let Some(w) = wildcard {
                        if self.op == Op::All {
                            self.op = Op::Equal;
                            self.priority += 24;
                        } else if self.op == Op::Equal {
                            self.priority -= 16;
                        }
                        if self.op != Op::Equal {
                            return fail("a wildcard is only valid with the = operator");
                        }
                        if w + 1 != version.len() {
                            self.op = Op::GlobExt;
                            self.glob = version.to_string();
                            return Parsed::Ok;
                        }
                        self.op = Op::Glob;
                        version = &version[..w];
                    }
                    let r = self.version.parse(version, accept_garbage, err);
                    if self.op != Op::All {
                        return r;
                    }
                    if r == Parsed::Ok {
                        self.op = Op::Equal;
                        return r;
                    }
                }
            }
        }
        self.name = s[..stop].to_string();
        Parsed::Ok
    }

    pub fn to_package(&self) -> Package {
        let mut p = Package::new(&self.category, &self.name);
        let mut v = Version::default();
        v.basic = self.version.clone();
        v.slot = self.slot.clone().unwrap_or_default();
        v.subslot = self.subslot.clone().unwrap_or_default();
        v.reponame = self.reponame.clone();
        p.add_version(v);
        p
    }

    /// Test if the mask applies to a version
    pub fn test(&self, ev: &ExtVersion) -> bool {
        if self.slot.as_ref().is_some_and(|s| *s != ev.slot)
            || self.subslot.as_ref().is_some_and(|s| *s != ev.subslot)
            || (!self.reponame.is_empty() && self.reponame != ev.reponame)
        {
            return false;
        }
        let cmp = || ev.cmp_basic(&self.version);
        match self.op {
            Op::All => true,
            Op::Glob => ev.cmp_right_maybe_shorter(&self.version) == Ordering::Equal,
            Op::GlobExt => fnmatch(&self.glob, &ev.full()),
            Op::Less => cmp() == Ordering::Less,
            Op::LessEqual => cmp() != Ordering::Greater,
            Op::Equal => cmp() == Ordering::Equal,
            Op::GreaterEqual => cmp() != Ordering::Less,
            Op::Greater => cmp() == Ordering::Greater,
            Op::Revisions => self.version.cmp_tilde(ev) == Ordering::Equal,
            Op::IsSet => false,
        }
    }

    pub fn have_match(&self, p: &Package) -> bool {
        p.versions.iter().any(|v| self.test(v))
    }

    pub fn is_match(&self, p: &Package) -> bool {
        fnmatch(&self.name, &p.name) && fnmatch(&self.category, &p.category) && self.have_match(p)
    }

    /// Set the maskflags of v according to the mask.
    /// check: check these for redundancy
    pub fn apply(&self, v: &mut Version, do_test: bool, check: u32) {
        let matches = !do_test || self.test(v);
        match self.kind {
            MaskType::Unmask if matches => {
                v.redundant |= check & red::IN_UNMASK;
                if check & red::DOUBLE_UNMASK != 0 {
                    if v.wanted_unmasked {
                        v.redundant |= red::DOUBLE_UNMASK;
                    }
                    v.wanted_unmasked = true;
                }
                if v.maskflags & mask::PACKAGE != 0 {
                    v.maskflags &= !mask::PACKAGE;
                    v.was_unmasked |= check & red::UNMASK != 0;
                }
            }
            MaskType::Mask if matches => {
                v.redundant |= check & red::IN_MASK;
                if check & red::DOUBLE_MASK != 0 {
                    if v.wanted_masked {
                        v.redundant |= red::DOUBLE_MASK;
                    }
                    v.wanted_masked = true;
                }
                if v.maskflags & mask::PACKAGE == 0 {
                    v.maskflags |= mask::PACKAGE;
                    v.was_masked |= check & red::MASK != 0;
                }
                v.reasons.extend(self.comments.clone());
            }
            MaskType::InSystem => {
                if v.maskflags & (mask::SYSTEM | mask::PROFILE) != mask::SYSTEM | mask::PROFILE {
                    v.maskflags |= if matches { mask::SYSTEM } else { mask::PROFILE };
                }
            }
            MaskType::InWorld if matches => v.maskflags |= mask::WORLD,
            MaskType::InProfile if matches => v.maskflags |= mask::IN_PROFILE,
            MaskType::Mark | MaskType::MarkOptional if matches => v.maskflags |= mask::MARKED,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(kind: MaskType, s: &str) -> Vec<String> {
        let mut p = Package::new("cat", "pkg");
        for (i, version) in ["1.0", "1.0-r1", "1.1", "2_alpha3"].iter().enumerate() {
            let mut v = Version::default();
            v.basic.parse(version, 1, &mut String::new());
            v.set_slotname(["0", "1/x"][i % 2]);
            v.reponame = "gentoo".to_string();
            p.add_version(v);
        }
        let mut m = Mask::new(kind);
        let mut err = String::new();
        assert_eq!(m.parse(s, &mut err, 1, None), Parsed::Ok, "{s}: {err}");
        assert_eq!((m.category.as_str(), m.name.as_str()), ("cat", "pkg"), "{s}");
        p.versions.iter().filter(|v| m.test(v)).map(|v| v.full()).collect()
    }

    #[test]
    fn parse_and_test() {
        let m = |s| matches(MaskType::Mask, s);
        assert_eq!(m("cat/pkg").len(), 4);
        assert_eq!(m("=cat/pkg-1.0"), ["1.0"]);
        assert_eq!(m("cat/pkg:1/x").len(), 2);
        assert_eq!(m("cat/pkg:1/").len(), 0); // the subslot must be empty
        assert_eq!(m("~cat/pkg-1.0"), ["1.0", "1.0-r1"]);
        assert_eq!(m("=cat/pkg-1*"), ["1.0", "1.0-r1", "1.1"]);
        assert_eq!(m("=cat/pkg-1*1"), ["1.0-r1", "1.1"]);
        assert_eq!(m("=cat/pkg-2_alpha*"), ["2_alpha3"]);
        assert_eq!(m(">cat/pkg-1.0:1/x"), ["1.0-r1", "2_alpha3"]);
        assert_eq!(m("cat/pkg:0::gentoo"), ["1.0", "1.1"]);
        assert!(m("cat/pkg::foo").is_empty());
        assert_eq!(matches(MaskType::MarkOptional, "cat/pkg-1.1[foo]"), ["1.1"]);
    }

    #[test]
    fn errors() {
        for s in ["pkg", ">=cat/pkg", "~cat/pkg-1*", "cat/pkg:1:gentoo"] {
            let r = Mask::new(MaskType::Mask).parse(s, &mut String::new(), 1, None);
            assert_eq!(r, Parsed::Error, "{s}");
        }
    }
}
