//! Version strings and the data attached to a version of an ebuild.

use crate::f;
use crate::portage::package::Package;
use crate::portage::settings::PortageSettings;
use crate::tk::files::{is_file, pushback_files};
use crate::tk::fmt::tr;
use crate::tk::outstr::OutputString;
use crate::tk::strutil::{WordSet, join, natcmp, numeric_compare, slot_subslot_full, trimall, words};
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

pub static USE_DEPEND: AtomicBool = AtomicBool::new(false);
pub static USE_REQUIRED_USE: AtomicBool = AtomicBool::new(false);
pub static USE_SRC_URI: AtomicBool = AtomicBool::new(false);

/// The numbers are part of the database format.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum PartKind {
    Garbage,
    Alpha,
    Beta,
    Pre,
    Rc,
    Revision,
    InterRev,
    Patch,
    Character,
    Primary,
    First,
}

impl PartKind {
    const ALL: [PartKind; 11] = [
        PartKind::Garbage,
        PartKind::Alpha,
        PartKind::Beta,
        PartKind::Pre,
        PartKind::Rc,
        PartKind::Revision,
        PartKind::InterRev,
        PartKind::Patch,
        PartKind::Character,
        PartKind::Primary,
        PartKind::First,
    ];
    /// Factor used for encoding in the database
    pub const MAX: usize = 32;

    pub fn from_num(n: usize) -> Option<PartKind> {
        Self::ALL.get(n).copied()
    }
}

#[derive(Clone, Debug)]
pub struct Part {
    pub kind: PartKind,
    pub content: String,
}

impl Part {
    fn compare(&self, right: &Part) -> Ordering {
        let (l, r) = (&self.content, &right.content);
        let kinds = self.kind.cmp(&right.kind);
        if kinds != Ordering::Equal {
            return kinds;
        }
        if l.len() == r.len() {
            return l.cmp(r);
        }
        match self.kind {
            PartKind::Primary if l.starts_with('0') || r.starts_with('0') => {
                l.trim_end_matches('0').cmp(r.trim_end_matches('0'))
            }
            // The original compares garbage of different lengths with itself.
            PartKind::Garbage => Ordering::Equal,
            _ => numeric_compare(l, r),
        }
    }

    fn append_to(&self, s: &mut String) {
        s.push_str(match self.kind {
            PartKind::First | PartKind::Character | PartKind::Garbage => "",
            PartKind::Alpha => "_alpha",
            PartKind::Beta => "_beta",
            PartKind::Pre => "_pre",
            PartKind::Rc => "_rc",
            PartKind::Patch => "_p",
            PartKind::Revision => "-r",
            PartKind::InterRev | PartKind::Primary => ".",
        });
        s.push_str(&self.content);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Parsed {
    Ok,
    Error,
    Garbage,
}

#[derive(Clone, Default, Debug)]
pub struct BasicVersion {
    pub parts: Vec<Part>,
}

impl BasicVersion {
    fn push(&mut self, kind: PartKind, content: &str) {
        self.parts.push(Part { kind, content: content.to_string() });
    }

    /// accept_garbage: negative: drop garbage, zero: keep it but do not mention this
    pub fn parse(&mut self, s: &str, accept_garbage: i8, err: &mut String) -> Parsed {
        self.parts.clear();
        let digits = |pos: usize| {
            s[pos..].find(|c: char| !c.is_ascii_digit()).map_or(s.len(), |i| pos + i)
        };
        let mut pos = digits(0);
        if pos == 0 {
            self.push(PartKind::Garbage, s);
            *err = f!(tr("malformed (first primary at position %s) version string \"%s\""), 0, s);
            return Parsed::Error;
        }
        self.push(PartKind::First, &s[..pos]);
        while s[pos..].starts_with('.') {
            pos += 1;
            let end = digits(pos);
            if end == pos {
                self.push(PartKind::Garbage, &s[pos..]);
                *err = f!(tr("malformed (primary at position %s) version string \"%s\""), pos, s);
                return Parsed::Error;
            }
            self.push(PartKind::Primary, &s[pos..end]);
            pos = end;
        }
        if s[pos..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            self.push(PartKind::Character, &s[pos..pos + 1]);
            pos += 1;
        }
        while s[pos..].starts_with('_') {
            pos += 1;
            let suffixes = [
                ("alpha", PartKind::Alpha),
                ("beta", PartKind::Beta),
                ("pre", PartKind::Pre),
                ("rc", PartKind::Rc),
                ("p", PartKind::Patch),
            ];
            let Some((name, kind)) = suffixes.iter().find(|x| s[pos..].starts_with(x.0)) else {
                self.push(PartKind::Garbage, &s[pos - 1..]);
                *err = f!(tr("malformed (suffix at position %s) version string \"%s\""), pos, s);
                return Parsed::Error;
            };
            pos += name.len();
            let end = digits(pos);
            self.push(*kind, &s[pos..end]);
            pos = end;
        }
        if s[pos..].starts_with("-r") {
            pos += 2;
            let end = digits(pos);
            self.push(PartKind::Revision, &s[pos..end]);
            pos = end;
            if s[pos..].starts_with('.') {
                // inter-revision used by prefixed portage, e.g. foo-1.2-r02.2
                pos += 1;
                let end = digits(pos);
                self.push(PartKind::InterRev, &s[pos..end]);
                pos = end;
            }
        }
        if pos == s.len() {
            return Parsed::Ok;
        }
        if accept_garbage >= 0 {
            self.push(PartKind::Garbage, &s[pos..]);
        }
        let msg = if accept_garbage != 0 {
            tr("garbage (%s) at end of version \"%s\"\naccepting version anyway")
        } else {
            tr("garbage (%s) at end of version \"%s\"")
        };
        *err = f!(msg, &s[pos..], s);
        Parsed::Garbage
    }

    pub fn full(&self) -> String {
        let mut s = String::new();
        self.parts.iter().for_each(|p| p.append_to(&mut s));
        s
    }

    pub fn plain(&self) -> String {
        let mut s = String::new();
        for p in self.parts.iter().take_while(|p| p.kind != PartKind::Revision) {
            p.append_to(&mut s);
        }
        s
    }

    pub fn revision(&self) -> String {
        let mut s = String::new();
        if let Some(i) = self.parts.iter().position(|p| p.kind == PartKind::Revision) {
            s.push('r');
            s.push_str(&self.parts[i].content);
            self.parts[i + 1..].iter().for_each(|p| p.append_to(&mut s));
        }
        s
    }

    fn compare(&self, right: &BasicVersion, right_maybe_shorter: bool) -> Ordering {
        let suffix = |p: &Part| p.kind < PartKind::Revision;
        let mut i = 0;
        loop {
            let (l, r) = match (self.parts.get(i), right.parts.get(i)) {
                (None, None) => return Ordering::Equal,
                (None, Some(r)) if suffix(r) => return Ordering::Greater,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) if right_maybe_shorter => return Ordering::Equal,
                (Some(l), None) if suffix(l) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(l), Some(r)) => (l, r),
            };
            i += 1;
            let ret = l.compare(r);
            if ret != Ordering::Equal {
                // alpha2 must match alpha if right_maybe_shorter
                if right_maybe_shorter
                    && i == right.parts.len()
                    && l.kind == r.kind
                    && r.content.is_empty()
                {
                    return Ordering::Equal;
                }
                return ret;
            }
        }
    }

    pub fn cmp_basic(&self, right: &BasicVersion) -> Ordering {
        self.compare(right, false)
    }

    /// Like cmp_basic, but return equality if right is shorter
    pub fn cmp_right_maybe_shorter(&self, right: &BasicVersion) -> Ordering {
        self.compare(right, true)
    }

    /// Compare all except gentoo revisions
    pub fn cmp_tilde(&self, right: &BasicVersion) -> Ordering {
        let mut l = self.parts.iter().take_while(|p| p.kind != PartKind::Revision);
        let mut r = right.parts.iter().take_while(|p| p.kind != PartKind::Revision);
        loop {
            let ret = match (l.next(), r.next()) {
                (None, None) => return Ordering::Equal,
                (None, _) => return Ordering::Less,
                (_, None) => return Ordering::Greater,
                (Some(l), Some(r)) => l.compare(r),
            };
            if ret != Ordering::Equal {
                return ret;
            }
        }
    }
}

pub mod mask {
    pub const PACKAGE: u8 = 0x01;
    pub const PROFILE: u8 = 0x02;
    pub const HARD: u8 = PACKAGE | PROFILE;
    pub const SYSTEM: u8 = 0x04;
    pub const WORLD: u8 = 0x08;
    pub const WORLD_SETS: u8 = 0x10;
    pub const IN_PROFILE: u8 = 0x20;
    pub const MARKED: u8 = 0x40;
}

pub mod key {
    pub const STABLE: u8 = 0x01;
    pub const ARCHSTABLE: u8 = 0x02;
    pub const ARCHUNSTABLE: u8 = 0x04;
    pub const ALIENSTABLE: u8 = 0x08;
    pub const ALIENUNSTABLE: u8 = 0x10;
    pub const MINUSKEYWORD: u8 = 0x20;
    pub const MINUSUNSTABLE: u8 = 0x40;
    pub const MINUSASTERISK: u8 = 0x80;
    pub const SOMESTABLE: u8 = ARCHSTABLE | ALIENSTABLE;
    pub const SOMEUNSTABLE: u8 = ARCHUNSTABLE | ALIENUNSTABLE;
    pub const TILDESTARMATCH: u8 = SOMESTABLE | SOMEUNSTABLE;

    /// Masked (only) by missing keyword
    pub fn is_missing(k: u8) -> bool {
        k == 0 || k == ARCHSTABLE
    }
}

/// Things which can be redundant in /etc/portage/package.*
pub mod red {
    pub const DOUBLE: u32 = 0x000001;
    pub const DOUBLE_LINE: u32 = 0x000002;
    pub const MIXED: u32 = 0x000004;
    pub const WEAKER: u32 = 0x000008;
    pub const STRANGE: u32 = 0x000010;
    pub const NO_CHANGE: u32 = 0x000020;
    pub const IN_KEYWORDS: u32 = 0x000040;
    pub const ALL_KEYWORDS: u32 = 0x00007F;
    pub const MASK: u32 = 0x000080;
    pub const DOUBLE_MASK: u32 = 0x000100;
    pub const IN_MASK: u32 = 0x000200;
    pub const UNMASK: u32 = 0x000400;
    pub const DOUBLE_UNMASK: u32 = 0x000800;
    pub const IN_UNMASK: u32 = 0x001000;
    pub const ALL_MASKSTUFF: u32 = 0x001F80;
    pub const DOUBLE_USE: u32 = 0x002000;
    pub const IN_USE: u32 = 0x004000;
    pub const DOUBLE_ENV: u32 = 0x008000;
    pub const IN_ENV: u32 = 0x010000;
    pub const DOUBLE_LICENSE: u32 = 0x020000;
    pub const IN_LICENSE: u32 = 0x040000;
    pub const DOUBLE_RESTRICT: u32 = 0x080000;
    pub const IN_RESTRICT: u32 = 0x100000;
    pub const DOUBLE_CFLAGS: u32 = 0x200000;
    pub const IN_CFLAGS: u32 = 0x400000;
}

pub fn get_keyflags(accepted: &WordSet, keywords: &str) -> u8 {
    let mut m = 0;
    for w in words(keywords) {
        if let Some(rest) = w.strip_prefix('-') {
            match rest {
                "*" => m |= key::MINUSASTERISK,
                "~*" => m |= key::MINUSUNSTABLE,
                _ if accepted.contains(rest) => m |= key::MINUSKEYWORD,
                _ => {}
            }
            continue;
        }
        if w == "*" {
            m |= key::SOMESTABLE;
            if accepted.iter().any(|a| !a.starts_with(['~', '-'])) {
                m |= key::STABLE;
            }
            continue;
        }
        let found = accepted.contains(w);
        if found {
            m |= key::STABLE | key::SOMESTABLE;
        }
        if let Some(rest) = w.strip_prefix('~') {
            if found {
                m |= key::ARCHUNSTABLE;
            } else if rest == "*" {
                m |= key::SOMEUNSTABLE;
                if accepted.iter().any(|a| a.starts_with('~')) {
                    m |= key::STABLE;
                }
            } else if accepted.contains(rest) {
                m |= key::ARCHUNSTABLE;
            } else {
                m |= key::ALIENUNSTABLE;
            }
        } else {
            m |= if found { key::ARCHSTABLE } else { key::ALIENSTABLE };
        }
    }
    if m & key::STABLE == 0
        && (accepted.contains("**")
            || (m & key::SOMESTABLE != 0 && accepted.contains("*"))
            || (m & key::TILDESTARMATCH != 0 && accepted.contains("~*")))
    {
        m |= key::STABLE;
    }
    m
}

/// Add/substract modify keys. Return None if certainly no modification occurs.
fn modify_keywords(original: &str, modify: &str) -> Option<String> {
    let mut modified = false;
    let mut result: Vec<&str> = words(original).collect();
    for w in words(modify) {
        if let Some(rest) = w.strip_prefix('-') {
            if let Some(i) = result.iter().position(|x| *x == rest) {
                modified = true;
                result.remove(i);
            }
        } else if !result.contains(&w) {
            modified = true;
            result.push(w);
        }
    }
    modified.then(|| join(result, " "))
}

/// The dependencies; a " stands for the other of DEPEND and RDEPEND.
#[derive(Clone, Default, Debug)]
pub struct Depend {
    /// DEPEND, RDEPEND, PDEPEND, BDEPEND, IDEPEND
    pub raw: [String; 5],
    pub obsolete: bool,
}

const THE_SAME: char = '"';

fn subst_the_same(s: &mut String, from: &str) -> bool {
    let Some(pos) = s.find(from).filter(|_| !from.is_empty()) else {
        return false;
    };
    let next = pos + from.len();
    let b = s.as_bytes();
    if b.get(next).is_some_and(|c| *c != b' ') || (pos > 0 && b[pos - 1] != b' ') {
        return false;
    }
    s.replace_range(pos..next, "\"");
    true
}

impl Depend {
    pub fn set(&mut self, raw: [String; 5], normspace: bool) {
        self.raw = if normspace { raw.map(|s| trimall(&s)) } else { raw };
        let [depend, rdepend, ..] = &mut self.raw;
        if !subst_the_same(depend, rdepend) {
            subst_the_same(rdepend, depend);
        }
        self.obsolete = false;
    }

    /// The dependencies of the given index in full or with ${DEPEND} or ${RDEPEND}.
    pub fn get(&self, index: usize, brief: bool) -> String {
        let s = &self.raw[index];
        let text = match index {
            0 if brief => "${RDEPEND}",
            0 => &self.raw[1],
            1 if brief => "${DEPEND}",
            1 => &self.raw[0],
            _ => return s.clone(),
        };
        let Some(pos) = s.find(THE_SAME) else {
            return s.clone();
        };
        let (before, after) = (&s[..pos], &s[pos + 1..]);
        let mut ret = before.to_string();
        if self.obsolete && pos > 0 {
            ret.push(' ');
        }
        ret.push_str(text);
        if self.obsolete && !after.is_empty() {
            ret.push(' ');
        }
        ret + after
    }

    pub fn is_empty(&self) -> bool {
        self.raw.iter().all(String::is_empty)
    }
}

impl PartialEq for Depend {
    fn eq(&self, d: &Depend) -> bool {
        (0..5).all(|i| self.get(i, false) == d.get(i, false))
    }
}

/// Ordered according to frequency
pub const RESTRICT: [(&str, u16); 10] = [
    ("binchecks", 0x0001),
    ("strip", 0x0002),
    ("test", 0x0004),
    ("userpriv", 0x0008),
    ("installsources", 0x0010),
    ("fetch", 0x0020),
    ("mirror", 0x0040),
    ("primaryuri", 0x0080),
    ("bindist", 0x0100),
    ("parallel", 0x0200),
];
pub const PROPERTIES: [(&str, u8); 4] =
    [("interactive", 0x01), ("live", 0x02), ("virtual", 0x04), ("set", 0x08)];

pub fn calc_restrict(s: &str) -> u16 {
    words(s).filter_map(|w| RESTRICT.iter().find(|r| r.0 == w)).fold(0, |m, r| m | r.1)
}

pub fn calc_properties(s: &str) -> u8 {
    words(s).filter_map(|w| PROPERTIES.iter().find(|r| r.0 == w)).fold(0, |m, r| m | r.1)
}

/// Cache of what is known about binary packages of a version
#[derive(Clone, Default)]
pub struct BinPkg {
    tbz: Cell<Option<bool>>,
    /// The number of gpkg.tar and xpak packages
    counts: Cell<Option<(u16, u16)>>,
}

impl BinPkg {
    pub fn have_tbz(&self, v: &BasicVersion, ps: &PortageSettings, pkg: &Package) -> bool {
        self.tbz.get().unwrap_or_else(|| {
            let dir = ps.get("PKGDIR");
            let have = !dir.is_empty()
                && is_file(&format!("{dir}/{}/{}-{}.tbz2", pkg.category, pkg.name, v.full()));
            self.tbz.set(Some(have));
            have
        })
    }

    /// The number of gpkg.tar and xpak packages
    pub fn counts(&self, v: &BasicVersion, ps: &PortageSettings, pkg: &Package) -> (u16, u16) {
        self.counts.get().unwrap_or_else(|| {
            let counts = Self::calc_counts(v, ps, pkg);
            self.counts.set(Some(counts));
            counts
        })
    }

    fn calc_counts(v: &BasicVersion, ps: &PortageSettings, pkg: &Package) -> (u16, u16) {
        let dir = ps.get("PKGDIR");
        if dir.is_empty() {
            return (0, 0);
        }
        let (mut gpkg, mut pak) = (0, 0);
        let pkgs = format!("{dir}/{}/{}", pkg.category, pkg.name);
        let search = format!("{pkgs}/{}-{}-", pkg.name, v.full());
        for name in pushback_files(&format!("{pkgs}/"), &[], 1, true, true).unwrap_or_default() {
            let Some(rest) = name.strip_prefix(&search) else {
                continue;
            };
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase();
            // The original compares only the first 5 characters.
            gpkg += (rest.len() == 9 && rest.starts_with(".gpkg")) as u16;
            pak += (rest == ".xpak") as u16;
        }
        gpkg += is_file(&format!("{pkgs}-{}.gpkg.tar", v.full())) as u16;
        (gpkg, pak)
    }

    pub fn have(&self, v: &BasicVersion, ps: &PortageSettings, pkg: &Package) -> bool {
        self.have_tbz(v, ps, pkg) || self.counts(v, ps, pkg) != (0, 0)
    }

    pub fn have_minimal(
        &self,
        v: &BasicVersion,
        ps: &PortageSettings,
        pkg: &Package,
        minimal: u64,
    ) -> bool {
        if minimal <= 1 {
            return minimal == 0 || self.have(v, ps, pkg);
        }
        let (gpkg, pak) = self.counts(v, ps, pkg);
        let have = u64::from(gpkg) + u64::from(pak);
        have >= minimal || (have + 1 == minimal && self.have_tbz(v, ps, pkg))
    }
}

/// Data which are relevant for versions of the tree and in masks
#[derive(Clone, Default)]
pub struct ExtVersion {
    pub basic: BasicVersion,
    pub restrict: u16,
    pub properties: u8,
    pub eapi: String,
    /// The default "0" is always stored as ""
    pub slot: String,
    pub subslot: String,
    pub reponame: String,
    pub depend: Depend,
    pub src_uri: String,
    pub overlay_key: usize,
    pub priority: i64,
    pub bin: BinPkg,
}

pub fn full_slot(slot: &str, subslot: &str) -> String {
    if subslot.is_empty() { slot.to_string() } else { format!("{slot}/{subslot}") }
}

pub fn long_slot(slot: &str) -> &str {
    if slot.is_empty() { "0" } else { slot }
}

impl ExtVersion {
    pub fn set_slotname(&mut self, s: &str) {
        (self.slot, self.subslot) = slot_subslot_full(s);
    }

    pub fn short_fullslot(&self) -> String {
        full_slot(&self.slot, &self.subslot)
    }

    pub fn long_fullslot(&self) -> String {
        full_slot(long_slot(&self.slot), &self.subslot)
    }

    pub fn cmp_ext(&self, right: &ExtVersion) -> Ordering {
        self.basic.cmp_basic(&right.basic).then_with(|| {
            if self.overlay_key == right.overlay_key {
                return Ordering::Equal; // Do not care about possibly unknown priorities
            }
            (self.priority, self.overlay_key).cmp(&(right.priority, right.overlay_key))
        })
    }
}

impl Deref for ExtVersion {
    type Target = BasicVersion;
    fn deref(&self) -> &BasicVersion {
        &self.basic
    }
}

const USE_NORMAL: u8 = 1;
const USE_PLUS: u8 = 2;
const USE_MINUS: u8 = 4;

/// The default of a useflag as it is stored in the database
pub fn iuse_prefix(flags: u8) -> &'static str {
    match flags {
        2 => "+",
        4 => "-",
        3 => "(+)",
        5 => "(-)",
        6 => "+-",
        7 => "(+-)",
        _ => "",
    }
}

fn parse_iuse(s: &str) -> (&str, u8) {
    let name = s.trim_start_matches(['+', '-', '[', '{', '(', ']', '}', ')', ' ']);
    let flags = s[..s.len() - name.len()].chars().fold(0, |m, c| match c {
        '+' => m | USE_PLUS,
        '-' => m | USE_MINUS,
        '[' | '{' | '(' => m | USE_NORMAL,
        _ => m,
    });
    (name, if flags == 0 { USE_NORMAL } else { flags })
}

/// Useflags with their collected defaults
#[derive(Clone, Default)]
pub struct IUseSet(BTreeMap<String, u8>);

impl IUseSet {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    fn insert_flags(&mut self, name: &str, flags: u8) {
        match self.0.get_mut(name) {
            Some(f) => *f |= flags,
            None => {
                self.0.insert(name.to_string(), flags);
            }
        }
    }

    pub fn insert_word(&mut self, word: &str) {
        let (name, flags) = parse_iuse(word);
        self.insert_flags(name, flags);
    }

    pub fn insert(&mut self, iuse: &str) {
        words(iuse).for_each(|w| self.insert_word(w));
    }

    pub fn insert_set(&mut self, iuse: &IUseSet) {
        iuse.0.iter().for_each(|(n, f)| self.insert_flags(n, *f));
    }

    /// The names and flags in natural order
    pub fn natural(&self) -> Vec<(&str, u8)> {
        // As in the original, natcmp() is inconsistent for leading zeros, so sort_by() could panic,
        // and of names which it takes for equal only the first remains.
        let mut v: Vec<(&str, u8)> = Vec::with_capacity(self.0.len());
        for (name, flags) in &self.0 {
            let pos = v.partition_point(|x| natcmp(name, x.0) != Ordering::Less);
            if pos == 0 || natcmp(v[pos - 1].0, name) == Ordering::Less {
                v.insert(pos, (name, *flags));
            }
        }
        v
    }

    pub fn as_vec(&self) -> Vec<String> {
        self.natural().iter().map(|(n, f)| format!("{}{n}", iuse_prefix(*f))).collect()
    }
}

/// Index for Version::saved_keywords
pub const SAVEKEY_USER: usize = 0;
pub const SAVEKEY_ACCEPT: usize = 1;
pub const SAVEKEY_ARCH: usize = 2;
/// Index for Version::saved_masks
pub const SAVEMASK_USER: usize = 0;
pub const SAVEMASK_USERFILE: usize = 1;
pub const SAVEMASK_USERPROFILE: usize = 2;
pub const SAVEMASK_PROFILE: usize = 3;
pub const SAVEMASK_FILE: usize = 4;
/// Index for Version::saved_effective
pub const SAVEEFFECTIVE_USERPROFILE: usize = 0;
pub const SAVEEFFECTIVE_PROFILE: usize = 1;

/// Comment lines explaining a mask
pub type Reason = Rc<Vec<String>>;

/// A version in a tree or overlay
#[derive(Clone, Default)]
pub struct Version {
    pub ext: ExtVersion,
    pub keyflags: u8,
    pub maskflags: u8,
    pub redundant: u32,
    pub was_masked: bool,
    pub was_unmasked: bool,
    pub wanted_masked: bool,
    pub wanted_unmasked: bool,
    pub saved_keywords: [Option<u8>; 3],
    pub saved_masks: [Option<u8>; 5],
    /// The saved accepted_keywords and effective_keywords
    saved_effective: [Option<(String, Option<String>)>; 2],
    pub sets_indizes: Vec<usize>,
    pub accepted_keywords: String,
    pub iuse: IUseSet,
    pub required_use: String,
    pub reasons: BTreeSet<Reason>,
    pub full_keywords: String,
    /// The keywords modified by the profile (if different from full_keywords)
    effective_keywords: Option<String>,
}

impl Deref for Version {
    type Target = ExtVersion;
    fn deref(&self) -> &ExtVersion {
        &self.ext
    }
}

impl DerefMut for Version {
    fn deref_mut(&mut self) -> &mut ExtVersion {
        &mut self.ext
    }
}

impl Version {
    pub fn is_hard_masked(&self) -> bool {
        self.maskflags & mask::HARD != 0
    }

    pub fn is_stable(&self) -> bool {
        self.keyflags & key::STABLE != 0
    }

    pub fn is_unstable(&self) -> bool {
        self.keyflags & key::ARCHUNSTABLE != 0
    }

    pub fn save_accepted_effective(&mut self, i: usize) {
        self.saved_effective[i] =
            Some((self.accepted_keywords.clone(), self.effective_keywords.clone()));
    }

    pub fn restore_accepted_effective(&mut self, i: usize) -> bool {
        let Some((accepted, effective)) = self.saved_effective[i].clone() else {
            return false;
        };
        self.accepted_keywords = accepted;
        self.effective_keywords = effective;
        true
    }

    pub fn reset_accepted_effective(&mut self) {
        self.accepted_keywords.clear();
        self.effective_keywords = None;
    }

    pub fn modify_effective_keywords(&mut self, modify: &str) {
        if let Some(k) = modify_keywords(self.effective_keywords(), modify) {
            self.effective_keywords = (k != self.full_keywords).then_some(k);
        }
    }

    pub fn add_accepted_keywords(&mut self, accepted: &str) {
        if !self.accepted_keywords.is_empty() {
            self.accepted_keywords.push(' ');
        }
        self.accepted_keywords.push_str(accepted);
    }

    pub fn effective_keywords(&self) -> &str {
        self.effective_keywords.as_ref().unwrap_or(&self.full_keywords)
    }

    pub fn get_keyflags(&self, accepted: &WordSet) -> u8 {
        get_keyflags(accepted, self.effective_keywords())
    }

    pub fn reasons_string(&self, s: &mut OutputString, skip: &OutputString, sep: &OutputString) {
        for (i, r) in self.reasons.iter().enumerate() {
            if i > 0 {
                s.append(sep);
            }
            for (j, line) in r.iter().enumerate() {
                if j > 0 {
                    s.append(skip);
                }
                s.append_smart(line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> BasicVersion {
        let mut v = BasicVersion::default();
        assert_eq!(v.parse(s, 1, &mut String::new()), Parsed::Ok, "{s}");
        assert_eq!(v.full(), s);
        v
    }

    #[test]
    fn inconsistent_order() {
        let mut v = [1, 3, 2, 0].repeat(20);
        crate::tk::strutil::insertion_sort(&mut v, i32::cmp);
        assert!(v.is_sorted());
        // These flags have no consistent order: this must not panic.
        let mut set = IUseSet::default();
        (0..99).for_each(|i| set.insert_word(&format!("a{:0w$}", i * 37 % 99, w = i % 4)));
        assert!(!set.natural().is_empty());
        let mut set = IUseSet::default();
        set.insert("a01 a2");
        assert_eq!(set.as_vec(), ["a01"]);
    }

    #[test]
    fn order() {
        let sorted = [
            "1.0_alpha1", "1.0_alpha2", "1.0_beta", "1.0_rc1", "1.0", "1.0-r1", "1.0-r1.2",
            "1.0_p1", "1.0a", "1.01", "1.1", "1.10", "2",
        ];
        for w in sorted.windows(2) {
            assert_eq!(v(w[0]).cmp_basic(&v(w[1])), Ordering::Less, "{w:?}");
            assert_eq!(v(w[1]).cmp_basic(&v(w[0])), Ordering::Greater, "{w:?}");
        }
        assert_eq!(v("1.0-r3").cmp_tilde(&v("1.0")), Ordering::Equal);
        assert_eq!(v("1.2.3").cmp_right_maybe_shorter(&v("1.2")), Ordering::Equal);
        assert_eq!(v("1_alpha2").cmp_right_maybe_shorter(&v("1_alpha")), Ordering::Equal);
    }

    #[test]
    fn depend() {
        let mut d = Depend::default();
        d.set(["a b".into(), "x a b y".into(), "".into(), "".into(), "".into()], true);
        assert_eq!(d.raw[1], "x \" y");
        assert_eq!((d.get(1, false).as_str(), d.get(1, true).as_str()), ("x a b y", "x ${DEPEND} y"));
    }

    #[test]
    fn keywords() {
        let a: WordSet = ["amd64".to_string()].into();
        assert_eq!(get_keyflags(&a, "amd64"), key::STABLE | key::SOMESTABLE);
        assert_eq!(get_keyflags(&a, "~amd64 x86"), key::ARCHUNSTABLE | key::ALIENSTABLE);
    }
}
