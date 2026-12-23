//! Output in protobuf format according to eix.proto

use crate::output::print::{Context, PrintFormat};
use crate::output::{RESTRICT_ORDER, installed_indices};
use crate::portage::package::Package;
use crate::portage::version::{PROPERTIES, RESTRICT, USE_DEPEND, USE_REQUIRED_USE, key, mask};
use crate::tk::fmt::out_bytes;
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;

/// An encoded message
#[derive(Default)]
struct Message(Vec<u8>);

impl Message {
    fn varint(&mut self, mut n: u64) {
        while n >= 0x80 {
            self.0.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
    }

    /// Append a string or message or a packed array even if it is empty.
    fn bytes(&mut self, field: u64, bytes: &[u8]) {
        self.varint(field << 3 | 2);
        self.varint(bytes.len() as u64);
        self.0.extend_from_slice(bytes);
    }

    fn string(&mut self, field: u64, s: &str) {
        if !s.is_empty() {
            self.bytes(field, s.as_bytes());
        }
    }

    fn number(&mut self, field: u64, n: u64) {
        if n != 0 {
            self.varint(field << 3);
            self.varint(n);
        }
    }

    /// Append a message with a repeated enum
    fn flags(&mut self, field: u64, flags: &[u8]) {
        let mut m = Message::default();
        if !flags.is_empty() {
            m.bytes(1, flags);
        }
        self.bytes(field, &m.0);
    }
}

/// The numbers (starting with 1) of the used bits
fn used(value: u8, bits: &[u8]) -> Vec<u8> {
    (1..).zip(bits).filter(|(_, bit)| value & **bit != 0).map(|(i, _)| i).collect()
}

const MASK_FLAGS: [u8; 7] = [
    mask::PACKAGE,
    mask::SYSTEM,
    mask::PROFILE,
    mask::IN_PROFILE,
    mask::WORLD,
    mask::WORLD_SETS,
    mask::MARKED,
];

const KEY_FLAGS: [u8; 8] = [
    key::STABLE,
    key::ARCHSTABLE,
    key::ARCHUNSTABLE,
    key::ALIENSTABLE,
    key::ALIENUNSTABLE,
    key::MINUSKEYWORD,
    key::MINUSUNSTABLE,
    key::MINUSASTERISK,
];

#[derive(Default)]
pub struct PrintProto {
    categories: Vec<Message>,
    index: HashMap<String, usize>,
}

impl PrintProto {
    pub fn finish(&self) {
        let mut collection = Message::default();
        self.categories.iter().for_each(|c| collection.bytes(1, &c.0));
        out_bytes(&collection.0);
    }

    pub fn package(&mut self, c: &Context, format: &PrintFormat, p: &mut Package) {
        let mut package = Message::default();
        package.string(1, &p.name);
        package.string(2, &p.desc);
        package.string(3, &p.homepage);
        package.string(4, &p.licenses);
        for (i, inst) in installed_indices(c, p).into_iter().enumerate() {
            package.bytes(5, &version(c, format, p, i, inst).0);
        }
        let i = *self.index.entry(p.category.clone()).or_insert_with(|| {
            let mut category = Message::default();
            category.string(1, &p.category);
            self.categories.push(category);
            self.categories.len() - 1
        });
        self.categories[i].bytes(2, &package.0);
    }
}

fn version(
    c: &Context,
    format: &PrintFormat,
    p: &mut Package,
    index: usize,
    inst: Option<usize>,
) -> Message {
    let flags = [true, false].map(|local| c.stability.calc_version_flags(local, p, index));
    let v = &p.versions[index];
    let mut m = Message::default();
    m.string(1, &v.full());
    let mut repository = Message::default();
    if v.overlay_key != 0 {
        let overlay = c.header.overlay(v.overlay_key);
        repository.string(1, overlay.label());
        repository.string(2, overlay.path());
        repository.number(3, format.is_virtual(v.overlay_key).into());
    }
    m.bytes(2, &repository.0);
    m.string(3, &v.eapi);
    if !v.short_fullslot().is_empty() {
        m.string(4, &v.long_fullslot());
    }
    m.string(5, &v.src_uri);
    if let Some(i) = inst {
        let inst = &c.vardb.installed(p)[i];
        let mut installed = Message::default();
        installed.number(1, c.vardb.read_date(p, inst) as u64);
        installed.string(2, c.vardb.read_eapi(p, inst));
        let u = c.vardb.read_use(p, inst);
        // The names of the fields are exchanged as in the original.
        for (field, used) in [(4, false), (5, true)] {
            for flag in u.iuse.iter().filter(|f| u.used.contains(*f) == used) {
                installed.bytes(field, flag.as_bytes());
            }
        }
        m.bytes(6, &installed.0);
    }
    for (field, bit) in [(7, 1), (8, 2), (9, 4)] {
        for (name, _) in v.iuse.natural().iter().filter(|i| i.1 & bit != 0) {
            m.bytes(field, name.as_bytes());
        }
    }
    if USE_REQUIRED_USE.load(Relaxed) {
        m.string(10, &v.required_use);
    }
    if v.properties != 0 {
        m.flags(11, &used(v.properties, &PROPERTIES.map(|p| p.1)));
    }
    if v.restrict != 0 {
        let have = |name: &str| RESTRICT.iter().any(|r| r.0 == name && r.1 & v.restrict != 0);
        let restrict: Vec<u8> =
            (1..).zip(RESTRICT_ORDER).filter(|r| have(r.1)).map(|r| r.0).collect();
        m.flags(12, &restrict);
    }
    for (field, (mask, key)) in [13, 15].into_iter().zip(flags) {
        if mask != 0 {
            m.flags(field, &used(mask, &MASK_FLAGS));
        }
        if key != 0 {
            m.flags(field + 1, &used(key, &KEY_FLAGS));
        }
    }
    for r in v.reasons.iter().filter(|r| !r.is_empty()) {
        let mut lines = Message::default();
        r.iter().for_each(|l| lines.bytes(1, l.as_bytes()));
        m.bytes(17, &lines.0);
    }
    m.string(18, &v.full_keywords);
    let depend = |i| if USE_DEPEND.load(Relaxed) { v.depend.get(i, false) } else { String::new() };
    for i in 0..4 {
        m.string(20 + i as u64, &depend(i));
    }
    if v.effective_keywords() != v.full_keywords {
        let mut value = Message::default();
        value.string(1, v.effective_keywords());
        m.bytes(24, &value.0);
    }
    m.string(25, &depend(4));
    m
}
