//! The database of all available versions

use crate::die;
use crate::f;
use crate::portage::overlay::OverlayIdent;
use crate::portage::package::{Package, PackageTree};
use crate::portage::settings::PortageSettings;
use crate::portage::version::{
    BasicVersion, Depend, IUseSet, Part, PartKind, SAVEMASK_FILE, USE_DEPEND, USE_REQUIRED_USE,
    USE_SRC_URI, Version,
};
use crate::say;
use crate::tk::files::same_filenames;
use crate::tk::fmt::tr;
use crate::tk::strutil::{atou, is_numeric, words};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::sync::atomic::Ordering::Relaxed;

const MAGIC: &[u8] = b"eix\n";
/// Current version of database-format
pub const CURRENT: u64 = 39;
const OLDEST: u64 = 31;

const SAVE_DEP: u64 = 1;
const SAVE_REQUIRED_USE: u64 = 2;
const SAVE_SRC_URI: u64 = 4;

pub const OVTEST_SAVED_PORTDIR: u8 = 1;
pub const OVTEST_PATH: u8 = 2;
pub const OVTEST_ALLPATH: u8 = OVTEST_SAVED_PORTDIR | OVTEST_PATH;
pub const OVTEST_LABEL: u8 = 4;
pub const OVTEST_NUMBER: u8 = 8;
pub const OVTEST_ALL: u8 = OVTEST_ALLPATH | OVTEST_LABEL | OVTEST_NUMBER;

/// A list of strings which are referred to by their index
#[derive(Default)]
pub struct StringHash {
    pub strings: Vec<String>,
    /// The frequency of the strings and, after finalize(), their index
    map: HashMap<String, usize>,
}

impl StringHash {
    fn hash_string(&mut self, s: &str) {
        match self.map.get_mut(s) {
            Some(n) => *n += 1,
            None => {
                self.map.insert(s.to_string(), 1);
            }
        }
    }

    fn hash_words(&mut self, s: &str) {
        words(s).for_each(|w| self.hash_string(w));
    }

    /// Give frequent strings a small index
    fn finalize(&mut self) {
        let mut v: Vec<_> = self.map.iter().map(|(s, n)| (*n, s.clone())).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.strings = v.into_iter().map(|x| x.1).collect();
        for (i, s) in self.strings.iter().enumerate() {
            *self.map.get_mut(s).unwrap() = i;
        }
    }

    fn index(&self, s: &str) -> usize {
        let Some(i) = self.map.get(s) else {
            die!(tr("internal error: trying to shortcut non-hashed string"));
        };
        *i
    }

    fn get(&self, i: usize) -> &str {
        let Some(s) = self.strings.get(i) else {
            die!(tr("database corrupt: nonexistent hash required"));
        };
        s
    }

    pub fn output(&self) {
        self.strings.iter().for_each(|s| say!("%s", s));
    }

    /// Output the strings, split at the first abbreviation
    pub fn output_depends(&self) {
        let mut out = BTreeSet::new();
        for s in &self.strings {
            let (a, b) = s.split_once('"').unwrap_or((s, ""));
            out.extend([a, b].into_iter().filter(|x| !x.is_empty()));
        }
        out.iter().for_each(|s| say!("%s", s));
    }
}

#[derive(Default)]
pub struct DbHeader {
    pub version: u64,
    /// Number of categories
    pub size: usize,
    pub overlays: Vec<OverlayIdent>,
    pub eapi_hash: StringHash,
    pub license_hash: StringHash,
    pub keywords_hash: StringHash,
    pub iuse_hash: StringHash,
    pub slot_hash: StringHash,
    pub depend_hash: StringHash,
    pub use_depend: bool,
    pub use_required_use: bool,
    pub use_src_uri: bool,
    pub world_sets: Vec<String>,
}

static NOT_FOUND: OverlayIdent =
    OverlayIdent { path: None, label: None, priority: 0 };

impl DbHeader {
    pub fn overlay(&self, key: usize) -> &OverlayIdent {
        self.overlays.get(key).unwrap_or(&NOT_FOUND)
    }

    /// Set priorities of overlays
    pub fn set_priorities(&mut self, ps: &mut PortageSettings) {
        self.overlays.iter_mut().for_each(|o| ps.repos.set_priority(o));
    }

    /// Find first overlay-number >=minimal for name.
    /// Name might be either a label, a filename, or a number string.
    /// The special name portdir (if defined) matches 0 (if OVTEST_PATH)
    /// The special name "" matches everything but 0.
    pub fn find_overlay(
        &self,
        name: &str,
        portdir: Option<&str>,
        minimal: usize,
        testmode: u8,
    ) -> Option<usize> {
        let count = self.overlays.len();
        if minimal > count {
            return None;
        }
        if name.is_empty() {
            return (count != 1).then_some(minimal.max(1));
        }
        let mut all = minimal..count;
        if testmode & OVTEST_LABEL != 0
            && let Some(i) = all.clone().find(|i| self.overlays[*i].label() == name)
        {
            return Some(i);
        }
        if testmode & OVTEST_PATH != 0 {
            if minimal == 0 && portdir.is_some_and(|p| same_filenames(name, p, true, true)) {
                return Some(0);
            }
            let first = if testmode & OVTEST_SAVED_PORTDIR != 0 { 0 } else { 1 };
            let path = |i: &usize| self.overlays[*i].path();
            if let Some(i) =
                all.find(|i| *i >= first && same_filenames(name, path(i), true, true))
            {
                return Some(i);
            }
        }
        if testmode & OVTEST_NUMBER == 0 || !is_numeric(name) {
            return None;
        }
        let number = atou(name) as usize;
        (minimal..count).contains(&number).then_some(number)
    }

    /// Add all overlay-numbers for name to the set
    pub fn get_overlays(
        &self,
        set: &mut BTreeSet<usize>,
        name: &str,
        portdir: Option<&str>,
        testmode: u8,
    ) {
        let mut minimal = 0;
        // The special name "" matches also after the last overlay
        while let Some(i) = self.find_overlay(name, portdir, minimal, testmode) {
            set.insert(i);
            minimal = i + 1;
        }
    }

    pub fn is_current(&self) -> bool {
        (OLDEST..=CURRENT).contains(&self.version)
    }

    /// Calculate the hashes for writing
    pub fn prep_hashs(&mut self, tree: &PackageTree) {
        self.use_depend = USE_DEPEND.load(Relaxed);
        self.use_src_uri = USE_SRC_URI.load(Relaxed);
        self.use_required_use = USE_REQUIRED_USE.load(Relaxed);
        for p in tree.0.values().flat_map(|c| c.values()) {
            self.license_hash.hash_string(&p.licenses);
            for v in &p.versions {
                self.eapi_hash.hash_string(&v.eapi);
                self.keywords_hash.hash_words(&v.full_keywords);
                v.iuse.as_vec().iter().for_each(|i| self.iuse_hash.hash_string(i));
                if self.use_required_use {
                    self.iuse_hash.hash_words(&v.required_use);
                }
                self.slot_hash.hash_string(&v.short_fullslot());
                if self.use_depend {
                    v.depend.raw.iter().for_each(|d| self.depend_hash.hash_words(d));
                }
            }
        }
        for hash in [
            &mut self.eapi_hash,
            &mut self.license_hash,
            &mut self.keywords_hash,
            &mut self.slot_hash,
            &mut self.iuse_hash,
            &mut self.depend_hash,
        ] {
            hash.finalize();
        }
    }
}

/// The content of a database file and the current position
pub struct Database {
    /// The version found by read_header(), even if it failed
    pub version: u64,
    data: Vec<u8>,
    pos: usize,
}

type Res<T> = Result<T, String>;

impl Database {
    pub fn open(name: &str) -> std::io::Result<Database> {
        let mut file = std::fs::File::open(name)?;
        // Without support for locking we have to read anyway.
        let _ = file.lock_shared();
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Ok(Database { version: 0, data, pos: 0 })
    }

    fn bytes(&mut self, len: usize) -> Res<&[u8]> {
        let end = self.pos.checked_add(len).filter(|e| *e <= self.data.len());
        let end = end.ok_or_else(|| tr("error while reading from database: end of file"))?;
        let start = std::mem::replace(&mut self.pos, end);
        Ok(&self.data[start..end])
    }

    fn byte(&mut self) -> Res<u8> {
        Ok(self.bytes(1)?[0])
    }

    /// Numbers <0xFF are stored as one byte. The number n of bytes of larger numbers is stored
    /// as n-1 bytes 0xFF. If the leading byte is 0xFF then a byte 0 is stored after it instead.
    fn num(&mut self) -> Res<u64> {
        let c = self.byte()?;
        if c != 0xFF {
            return Ok(c.into());
        }
        let mut count = 1;
        let mut c = self.byte()?;
        while c == 0xFF {
            count += 1;
            c = self.byte()?;
        }
        let mut ret = u64::from(c);
        if c == 0 {
            ret = 0xFF;
            count -= 1;
        }
        for _ in 0..count {
            ret = (ret << 8) | u64::from(self.byte()?);
        }
        Ok(ret)
    }

    fn len(&mut self) -> Res<usize> {
        Ok(self.num()? as usize)
    }

    fn string_of_len(&mut self, len: usize) -> Res<String> {
        Ok(String::from_utf8_lossy(self.bytes(len)?).into_owned())
    }

    fn string(&mut self) -> Res<String> {
        let len = self.len()?;
        self.string_of_len(len)
    }

    fn skip(&mut self) -> Res<()> {
        let len = self.len()?;
        self.bytes(len).map(|_| ())
    }

    fn hash_string<'a>(&mut self, hash: &'a StringHash) -> Res<&'a str> {
        Ok(hash.get(self.len()?))
    }

    fn hash_words(&mut self, hash: &StringHash) -> Res<String> {
        let mut s = String::new();
        for _ in 0..self.len()? {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(self.hash_string(hash)?);
        }
        Ok(s)
    }

    fn hash(&mut self) -> Res<StringHash> {
        let mut hash = StringHash::default();
        for _ in 0..self.len()? {
            hash.strings.push(self.string()?);
        }
        Ok(hash)
    }

    pub fn read_header(&mut self, minver: u64) -> Res<DbHeader> {
        let mut hdr = DbHeader::default();
        let magic = self.bytes(MAGIC.len())?;
        if magic != MAGIC {
            // Until version 30 the first char is the version:
            hdr.version = if magic[0] <= 30 { magic[0].into() } else { 0 };
        } else {
            hdr.version = self.num()?;
        }
        self.version = hdr.version;
        if !hdr.is_current() {
            let msg = if hdr.version > CURRENT {
                tr("cachefile uses newer format %s (current is %s)")
            } else {
                tr("cachefile uses obsolete format %s (current is %s)")
            };
            return Err(f!(msg, hdr.version, CURRENT));
        }
        if hdr.version < minver {
            let msg = tr("cachefile uses too old format %s (required: %s)");
            return Err(f!(msg, hdr.version, minver));
        }
        hdr.size = self.len()?;
        for _ in 0..self.len()? {
            let path = self.string()?;
            hdr.overlays.push(OverlayIdent::new(&path, &self.string()?));
        }
        if hdr.version >= 36 {
            hdr.eapi_hash = self.hash()?;
        }
        hdr.license_hash = self.hash()?;
        hdr.keywords_hash = self.hash()?;
        hdr.iuse_hash = self.hash()?;
        hdr.slot_hash = self.hash()?;
        for _ in 0..self.len()? {
            hdr.world_sets.push(self.string()?);
        }
        let save = self.num()?;
        hdr.use_required_use = save & SAVE_REQUIRED_USE != 0;
        hdr.use_src_uri = save & SAVE_SRC_URI != 0;
        hdr.use_depend = save & SAVE_DEP != 0;
        if hdr.use_depend {
            let len = self.len()?;
            if USE_DEPEND.load(Relaxed) {
                hdr.depend_hash = self.hash()?;
            } else {
                self.bytes(len)?;
            }
        }
        Ok(hdr)
    }

    fn version(&mut self, hdr: &DbHeader) -> Res<Version> {
        let mut v = Version::default();
        if hdr.version >= 36 {
            v.eapi = self.hash_string(&hdr.eapi_hash)?.to_string();
        } else {
            v.eapi = "0".to_string();
        }
        v.maskflags = self.num()? as u8;
        v.properties = self.byte()?;
        v.restrict = self.num()? as u16;
        v.full_keywords = self.hash_words(&hdr.keywords_hash)?;
        let mut basic = BasicVersion::default();
        for _ in 0..self.len()? {
            let n = self.len()?;
            let content = self.string_of_len(n / PartKind::MAX)?;
            let Some(kind) = PartKind::from_num(n % PartKind::MAX) else {
                return Err(tr("error while reading from database"));
            };
            basic.parts.push(Part { kind, content });
        }
        v.basic = basic;
        v.set_slotname(self.hash_string(&hdr.slot_hash)?);
        v.overlay_key = self.len()?;
        let overlay = hdr.overlay(v.overlay_key);
        v.reponame = overlay.label().to_string();
        v.priority = overlay.priority;
        let mut iuse = IUseSet::default();
        for _ in 0..self.len()? {
            iuse.insert_word(self.hash_string(&hdr.iuse_hash)?);
        }
        v.iuse = iuse;
        if hdr.use_required_use {
            if USE_REQUIRED_USE.load(Relaxed) {
                v.required_use = self.hash_words(&hdr.iuse_hash)?;
            } else {
                for _ in 0..self.len()? {
                    self.num()?;
                }
            }
        }
        if hdr.use_depend {
            if USE_DEPEND.load(Relaxed) {
                self.num()?;
                v.depend = self.depend(hdr)?;
            } else {
                self.skip()?;
            }
        }
        if hdr.use_src_uri {
            if USE_SRC_URI.load(Relaxed) {
                v.src_uri = self.string()?;
            } else {
                self.skip()?;
            }
        }
        Ok(v)
    }

    fn depend(&mut self, hdr: &DbHeader) -> Res<Depend> {
        let mut depend = Depend { obsolete: hdr.version <= 32, ..Default::default() };
        for (i, raw) in depend.raw.iter_mut().enumerate() {
            // BDEPEND and IDEPEND were added later
            if hdr.version >= [0, 0, 0, 32, 39][i] {
                *raw = self.hash_words(&hdr.depend_hash)?;
            }
        }
        Ok(depend)
    }
}

/// The attributes of a package in the order in which they are stored
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub enum Attribute {
    None,
    Name,
    Description,
    Homepage,
    License,
    All,
}

/// Iterates over the packages of the database
pub struct PackageReader<'a> {
    db: &'a mut Database,
    header: &'a DbHeader,
    /// The settings used to define the local package sets
    ps: Option<&'a PortageSettings>,
    categories: usize,
    packages: usize,
    category: String,
    /// The position of the next package
    next: usize,
    have: Attribute,
    pkg: Package,
}

impl<'a> PackageReader<'a> {
    pub fn new(
        db: &'a mut Database,
        header: &'a DbHeader,
        ps: Option<&'a PortageSettings>,
    ) -> Self {
        let next = db.pos;
        PackageReader {
            db,
            header,
            ps,
            categories: header.size,
            packages: 0,
            category: String::new(),
            next,
            have: Attribute::None,
            pkg: Package::default(),
        }
    }

    /// Go to the next package; return false if there is none.
    pub fn next(&mut self) -> Res<bool> {
        self.db.pos = self.next;
        while self.packages == 0 {
            if self.categories == 0 {
                return Ok(false);
            }
            self.categories -= 1;
            self.category = self.db.string()?;
            self.packages = self.db.len()?;
        }
        self.packages -= 1;
        let len = self.db.len()?;
        self.next = self.db.pos.saturating_add(len);
        self.have = Attribute::None;
        self.pkg = Package::new(&self.category, "");
        Ok(true)
    }

    /// Read at least the given attribute and those before it.
    pub fn read(&mut self, need: Attribute) -> Res<&mut Package> {
        while self.have < need {
            self.have = match self.have {
                Attribute::None => {
                    self.pkg.name = self.db.string()?;
                    Attribute::Name
                }
                Attribute::Name => {
                    self.pkg.desc = self.db.string()?;
                    Attribute::Description
                }
                Attribute::Description => {
                    self.pkg.homepage = self.db.string()?;
                    Attribute::Homepage
                }
                Attribute::Homepage => {
                    self.pkg.licenses = self.db.hash_string(&self.header.license_hash)?.to_string();
                    Attribute::License
                }
                Attribute::License | Attribute::All => {
                    for _ in 0..self.db.len()? {
                        let v = self.db.version(self.header)?;
                        self.pkg.add_version(v);
                    }
                    match self.ps {
                        Some(ps) => {
                            ps.calc_local_sets(&mut self.pkg);
                            ps.finalize(&mut self.pkg);
                        }
                        None => self.pkg.finalize_masks(),
                    }
                    self.pkg.save_maskflags(SAVEMASK_FILE);
                    Attribute::All
                }
            };
        }
        Ok(&mut self.pkg)
    }

    /// Complete the current package and release it.
    pub fn release(&mut self) -> Res<Package> {
        self.read(Attribute::All)?;
        Ok(std::mem::take(&mut self.pkg))
    }
}

/// Collects the content of a database file
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn num(&mut self, n: usize) {
        let bytes = (n as u64).to_be_bytes();
        let first = bytes.iter().position(|b| *b != 0).unwrap_or(7);
        self.0.extend(std::iter::repeat_n(0xFF, 7 - first));
        self.0.push(bytes[first]);
        if bytes[first] == 0xFF {
            self.0.push(0);
        }
        self.0.extend(&bytes[first + 1..]);
    }

    fn string(&mut self, s: &str) {
        self.num(s.len());
        self.0.extend(s.as_bytes());
    }

    fn hash(&mut self, hash: &StringHash) {
        self.num(hash.strings.len());
        hash.strings.iter().for_each(|s| self.string(s));
    }

    fn hash_words<'a>(&mut self, hash: &StringHash, words: impl Iterator<Item = &'a str>) {
        let words: Vec<_> = words.collect();
        self.num(words.len());
        words.iter().for_each(|w| self.num(hash.index(w)));
    }

    /// Append the length of the data and the data.
    fn sized(&mut self, data: Writer) {
        self.num(data.0.len());
        self.0.extend(data.0);
    }

    fn header(&mut self, hdr: &DbHeader) {
        self.0.extend(MAGIC);
        self.num(CURRENT as usize);
        self.num(hdr.size);
        self.num(hdr.overlays.len());
        for o in &hdr.overlays {
            self.string(o.path());
            self.string(o.label());
        }
        self.hash(&hdr.eapi_hash);
        self.hash(&hdr.license_hash);
        self.hash(&hdr.keywords_hash);
        self.hash(&hdr.iuse_hash);
        self.hash(&hdr.slot_hash);
        self.num(hdr.world_sets.len());
        hdr.world_sets.iter().for_each(|s| self.string(s));
        let save = [
            (hdr.use_depend, SAVE_DEP),
            (hdr.use_src_uri, SAVE_SRC_URI),
            (hdr.use_required_use, SAVE_REQUIRED_USE),
        ];
        self.num(save.iter().filter(|s| s.0).fold(0, |m, s| m | s.1) as usize);
        if hdr.use_depend {
            let mut data = Writer::default();
            data.hash(&hdr.depend_hash);
            self.sized(data);
        }
    }

    fn version(&mut self, v: &Version, hdr: &DbHeader) {
        self.num(hdr.eapi_hash.index(&v.eapi));
        self.0.push(v.maskflags);
        self.0.push(v.properties);
        self.num(v.restrict.into());
        self.hash_words(&hdr.keywords_hash, words(&v.full_keywords));
        self.num(v.parts.len());
        for p in &v.parts {
            self.num(p.content.len() * PartKind::MAX + p.kind as usize);
            self.0.extend(p.content.as_bytes());
        }
        self.num(hdr.slot_hash.index(&v.short_fullslot()));
        self.num(v.overlay_key);
        self.hash_words(&hdr.iuse_hash, v.iuse.as_vec().iter().map(String::as_str));
        if hdr.use_required_use {
            self.hash_words(&hdr.iuse_hash, words(&v.required_use));
        }
        if hdr.use_depend {
            let mut data = Writer::default();
            v.depend.raw.iter().for_each(|d| data.hash_words(&hdr.depend_hash, words(d)));
            self.sized(data);
        }
        if hdr.use_src_uri {
            self.string(&v.src_uri);
        }
    }
}

/// The content of the database file; hdr.prep_hashs(tree) must have been called.
pub fn serialize(hdr: &DbHeader, tree: &PackageTree) -> Vec<u8> {
    let mut w = Writer::default();
    w.header(hdr);
    for (name, category) in &tree.0 {
        w.string(name);
        w.num(category.len());
        for p in category.values() {
            let mut data = Writer::default();
            data.string(&p.name);
            data.string(&p.desc);
            data.string(&p.homepage);
            data.num(hdr.license_hash.index(&p.licenses));
            data.num(p.versions.len());
            p.versions.iter().for_each(|v| data.version(v, hdr));
            w.sized(data);
        }
    }
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        for (n, bytes) in [
            (0, &[0][..]),
            (0xFE, &[0xFE]),
            (0xFF, &[0xFF, 0]),
            (0x100, &[0xFF, 1, 0]),
            (0xFF01, &[0xFF, 0xFF, 0, 1]),
            (0x10000, &[0xFF, 0xFF, 1, 0, 0]),
        ] {
            let mut w = Writer::default();
            w.num(n);
            assert_eq!(w.0, bytes, "{n:x}");
            assert_eq!(Database { version: 0, data: w.0, pos: 0 }.num(), Ok(n as u64));
        }
    }
}
