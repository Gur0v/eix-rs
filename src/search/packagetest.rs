//! Tests for packages

use crate::db::{Attribute, PackageReader};
use crate::eixrc::{EixRc, LocalMode, RedAtom};
use crate::output::print::{Context, PrintFormat};
use crate::portage::mask::MaskType;
use crate::portage::mask_list::{MaskList, PreList};
use crate::portage::package::{Duplicates, Package};
use crate::portage::vardb::InstVersion;
use crate::portage::version::{Depend, USE_DEPEND, Version, long_slot, mask, red};
use crate::search::algorithm::{Algorithm, Kind};
use crate::search::defaults::{default_algorithm, default_field};
use crate::tk::files::pushback_lines;
use crate::tk::parseerror::ParseError;
use crate::tk::strutil::{split_escaped, words};
use std::cell::OnceCell;
use std::cmp::Ordering::Equal;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;

/// What to match
pub mod field {
    pub const NONE: u32 = 0;
    pub const NAME: u32 = 0x1;
    pub const DESCRIPTION: u32 = 0x2;
    pub const LICENSE: u32 = 0x4;
    pub const CATEGORY: u32 = 0x8;
    pub const CATEGORY_NAME: u32 = 0x10;
    pub const HOMEPAGE: u32 = 0x20;
    pub const IUSE: u32 = 0x40;
    pub const USE_ENABLED: u32 = 0x80;
    pub const USE_DISABLED: u32 = 0x100;
    pub const SRC_URI: u32 = 0x200;
    pub const EAPI: u32 = 0x400;
    pub const INST_EAPI: u32 = 0x800;
    pub const SLOT: u32 = 0x1000;
    pub const FULLSLOT: u32 = 0x2000;
    pub const INST_SLOT: u32 = 0x4000;
    pub const INST_FULLSLOT: u32 = 0x8000;
    pub const SET: u32 = 0x10000;
    /// The dependencies of available versions in the order of version::Depend
    pub const AVAILABLE: [u32; 5] = [0x20000, 0x40000, 0x80000, 0x100000, 0x200000];
    /// The same for installed versions; that the last bits agree is from the original
    pub const INSTALLED: [u32; 5] = [0x400000, 0x800000, 0x1000000, 0x2000000, 0x2000000];
    pub const DEPEND: u32 = AVAILABLE[0] | INSTALLED[0];
    pub const RDEPEND: u32 = AVAILABLE[1] | INSTALLED[1];
    pub const PDEPEND: u32 = AVAILABLE[2] | INSTALLED[2];
    pub const BDEPEND: u32 = AVAILABLE[3] | INSTALLED[3];
    pub const IDEPEND: u32 = AVAILABLE[4] | INSTALLED[4];
    pub const DEPSA: u32 = 0x3E0000;
    pub const DEPSI: u32 = 0x3C00000;
    pub const DEPS: u32 = DEPSA | DEPSI;
    pub const ANY: u32 = 0x3FFFFFF;
}
use field::*;

/// Tests for stability
pub mod stable {
    pub const FULL: u8 = 0x1;
    pub const TESTING: u8 = 0x2;
    pub const NONMASKED: u8 = 0x4;
    pub const SYSTEM: u8 = 0x8;
    pub const PROFILE: u8 = 0x10;
}

/// Tests for nonexistent installed packages
pub mod ins {
    pub const NONEXISTENT: u8 = 0x1;
    pub const OVERLAY: u8 = 0x2;
    pub const MASKED: u8 = 0x4;
}

/// The data needed by the tests
pub struct SearchContext<'a> {
    pub context: Context<'a>,
    pub rc: &'a EixRc,
    pub format: &'a PrintFormat<'a>,
    pub parse_error: ParseError,
    /// The masks from the pipe and the test for them
    pub marked_list: Option<Rc<MaskList>>,
    pub pipe_test: Option<PackageTest>,
    /// The list of PACKAGE_NOWARN
    pub nowarn: OnceCell<MaskList>,
}

type Overlays = Option<BTreeSet<usize>>;

#[derive(Default)]
pub struct Obsolete {
    pub red: (RedAtom, RedAtom),
    pub test_installed: u8,
}

/// The conditions of a test are all required to match.
#[derive(Default)]
pub struct PackageTest {
    pub field: u32,
    pub kind: Option<Kind>,
    algorithm: Option<Algorithm>,
    need: Option<Attribute>,
    pub overlay: bool,
    pub installed: bool,
    pub multi_installed: bool,
    pub slotted: bool,
    pub multi_slot: bool,
    pub have_virtual: bool,
    pub have_nonvirtual: bool,
    pub world: bool,
    pub world_only_file: bool,
    pub world_only_selected: bool,
    pub worldset: bool,
    pub worldset_only_selected: bool,
    pub upgrade: Option<LocalMode>,
    /// Whether to consider only duplicate versions in overlays
    pub dup_versions: Option<bool>,
    pub dup_packages: Option<bool>,
    pub binarynum: u64,
    pub restrictions: u16,
    pub properties: u8,
    pub overlay_list: Overlays,
    pub overlay_only_list: Overlays,
    pub in_overlay_inst_list: Overlays,
    pub from_overlay_inst_list: Overlays,
    /// Test the masks from the pipe
    pub marked: bool,
    pub obsolete: Option<Obsolete>,
    pub stability_default: u8,
    pub stability_local: u8,
    pub stability_nonlocal: u8,
    pub instability: u8,
}

fn check_nowarn(flag: &str) -> (u32, u8) {
    let red = match flag {
        "in_keywords" => red::IN_KEYWORDS,
        "no_change" => red::NO_CHANGE,
        "double" => red::DOUBLE,
        "mixed" => red::MIXED,
        "weaker" => red::WEAKER,
        "strange" => red::STRANGE,
        "double_line" => red::DOUBLE_LINE,
        "in_mask" => red::IN_MASK,
        "mask_no_change" => red::MASK,
        "double_masked" => red::DOUBLE_MASK,
        "in_unmask" => red::IN_UNMASK,
        "unmask_no_change" => red::UNMASK,
        "double_unmasked" => red::DOUBLE_UNMASK,
        "in_use" => red::IN_USE,
        "double_use" => red::DOUBLE_USE,
        "in_env" => red::IN_ENV,
        "double_env" => red::DOUBLE_ENV,
        "in_license" => red::IN_LICENSE,
        "double_license" => red::DOUBLE_LICENSE,
        "in_restrict" => red::IN_RESTRICT,
        "double_restrict" => red::DOUBLE_RESTRICT,
        "in_cflags" => red::IN_CFLAGS,
        "double_cflags" => red::DOUBLE_CFLAGS,
        "nonexistent" => return (0, ins::NONEXISTENT),
        "masked" => return (0, ins::MASKED),
        "other_overlay" => return (0, ins::OVERLAY),
        _ => 0,
    };
    (red, 0)
}

fn stability_test(p: &Package, what: u8) -> bool {
    what == 0
        || p.versions.iter().any(|v| {
            for (test, flag) in [(stable::SYSTEM, mask::SYSTEM), (stable::PROFILE, mask::IN_PROFILE)] {
                if what & test != 0 && v.maskflags & flag == 0 {
                    return false;
                }
            }
            let what = what & !(stable::SYSTEM | stable::PROFILE);
            what == 0
                || (!v.is_hard_masked()
                    && (v.is_stable()
                        || (what & stable::FULL == 0
                            && (v.is_unstable() || what & stable::TESTING == 0))))
        })
}

impl SearchContext<'_> {
    /// The flags from PACKAGE_NOWARN for which no warnings should be output for p
    fn nowarn_flags(&self, p: &Package) -> (u32, u8) {
        let list = self.nowarn.get_or_init(|| {
            let mut pre = PreList::default();
            for file in split_escaped(&self.rc.get("PACKAGE_NOWARN")) {
                let mut lines = Vec::new();
                // Nonexistent files are treated as empty.
                let _ = pushback_lines(&file, &mut lines, true, true, 0);
                pre.handle_file(&lines, &file, None, true, false);
            }
            let mut list = MaskList::default();
            pre.initialize(&mut list, MaskType::None, &self.parse_error, |m, args| {
                m.keywords = args.join(" ");
            });
            list
        });
        let masks = list.get(p);
        if masks.is_empty() {
            return (0, 0); // As in the original, sets count only for packages which are also listed.
        }
        let sets: BTreeSet<_> = p.versions.iter().flat_map(|v| &v.sets_indizes).collect();
        let set_names = &self.context.ps.set_names;
        let masks = masks.into_iter().filter(|m| m.have_match(p));
        let set_masks = sets.into_iter().flat_map(|i| list.get_setname(&set_names[*i]));
        let (mut set, mut clear) = ((0, 0), (0, 0));
        for flag in masks.chain(set_masks).flat_map(|m| words(&m.keywords)) {
            let (target, flag) = match flag.strip_prefix('-') {
                Some(flag) => (&mut clear, flag),
                None => (&mut set, flag),
            };
            let (red, ins) = check_nowarn(flag);
            target.0 |= red;
            target.1 |= ins;
        }
        (set.0 & !clear.0, set.1 & !clear.1)
    }
}

impl PackageTest {
    /// Finish the initialization; this must be called before any matching.
    pub fn finalize(&mut self, rc: &EixRc, pattern: &str) {
        if self.field == NONE {
            self.field = default_field(rc, pattern);
        }
        let kind = self.kind.unwrap_or_else(|| default_algorithm(rc, pattern, self.field));
        self.algorithm = Some(Algorithm::new(kind, pattern));
        self.need = Some(self.calculate_needs());
        if !USE_DEPEND.load(Relaxed) {
            self.field &= !DEPSA;
        }
    }

    fn calculate_needs(&self) -> Attribute {
        let mut versions = SRC_URI | EAPI | SLOT | FULLSLOT | SET | IUSE;
        if USE_DEPEND.load(Relaxed) {
            versions |= DEPSA;
        }
        let from_installed =
            USE_ENABLED | USE_DISABLED | INST_EAPI | INST_SLOT | INST_FULLSLOT | DEPSI;
        if self.field & versions != NONE
            || self.dup_packages.is_some()
            || self.dup_versions.is_some()
            || self.slotted
            || self.upgrade.is_some()
            || self.overlay
            || self.obsolete.is_some()
            || self.world
            || self.worldset
            || self.have_virtual
            || self.have_nonvirtual
            || self.from_overlay_inst_list.is_some()
            || self.overlay_list.is_some()
            || self.overlay_only_list.is_some()
            || self.in_overlay_inst_list.is_some()
            || self.marked
            || self.restrictions != 0
            || self.properties != 0
            || self.binarynum != 0
            || self.instability != 0
            || self.stability_default != 0
            || self.stability_local != 0
            || self.stability_nonlocal != 0
        {
            Attribute::All
        } else if self.field & LICENSE != NONE {
            Attribute::License
        } else if self.field & HOMEPAGE != NONE {
            Attribute::Homepage
        } else if self.field & DESCRIPTION != NONE {
            Attribute::Description
        } else if self.field & (NAME | CATEGORY_NAME | from_installed) != NONE || self.installed {
            Attribute::Name
        } else {
            Attribute::None
        }
    }

    fn string_match(&self, c: &Context, algorithm: &Algorithm, p: &Package) -> bool {
        let have = |f: u32| self.field & f != NONE;
        let is_match = |s: &str| algorithm.is_match(s, Some(p));
        let simplified = |s: &str| algorithm.is_match_simplified(s, Some(p));
        // The Levenshtein distance is not stored for the following
        let other = |s: &str| algorithm.is_match(s, None);
        let any = |test: &dyn Fn(&Version) -> bool| p.versions.iter().any(test);
        let depend = |d: &Depend, fields: [u32; 5]| {
            fields.iter().enumerate().any(|(i, f)| have(*f) && is_match(&d.get(i, false)))
        };
        if (have(NAME) && simplified(&p.name))
            || (have(DESCRIPTION) && is_match(&p.desc))
            || (have(LICENSE) && is_match(&p.licenses))
            || (have(CATEGORY) && simplified(&p.category))
            || (have(CATEGORY_NAME) && simplified(&p.full_name()))
            || (have(HOMEPAGE) && is_match(&p.homepage))
            || (have(SRC_URI) && any(&|v| is_match(&v.src_uri)))
            || (have(EAPI) && any(&|v| is_match(&v.eapi)))
            || (have(SLOT) && any(&|v| is_match(long_slot(&v.slot))))
            || (have(FULLSLOT) && any(&|v| is_match(&v.long_fullslot())))
            || (have(IUSE) && p.iuse.names().any(|i| other(i)))
            || (have(DEPSA) && any(&|v| depend(&v.depend, AVAILABLE)))
            || (have(SET)
                && c.ps
                    .get_setnames(p, false)
                    .iter()
                    .any(|s| other(s) || other(&format!("@{s}"))))
        {
            return true;
        }
        if !have(USE_ENABLED | USE_DISABLED | INST_EAPI | INST_SLOT | INST_FULLSLOT | DEPSI) {
            return false;
        }
        let installed = c.vardb.installed(p);
        let any = |test: &dyn Fn(&InstVersion) -> bool| installed.iter().any(test);
        (have(INST_EAPI) && any(&|i| is_match(c.vardb.read_eapi(p, i))))
            || (have(INST_SLOT | INST_FULLSLOT)
                && any(&|i| {
                    c.vardb.read_slot(p, i)
                        && ((have(INST_SLOT) && is_match(long_slot(&i.slot.borrow().0)))
                            || (have(INST_FULLSLOT) && is_match(&i.long_fullslot())))
                }))
            || (have(USE_ENABLED | USE_DISABLED)
                && any(&|i| {
                    let u = c.vardb.read_use(p, i);
                    (have(USE_ENABLED) && u.used.iter().any(|f| other(f)))
                        || (have(USE_DISABLED)
                            && u.iuse.iter().any(|f| other(f) && !u.used.contains(f)))
                }))
            || (have(DEPSI) && any(&|i| depend(c.vardb.read_depend(p, i, c.header), INSTALLED)))
    }

    /// Return true if the data in reader match the test
    pub fn is_match(&self, sc: &SearchContext, reader: &mut PackageReader) -> Result<bool, String> {
        let (Some(need), Some(algorithm)) = (self.need, &self.algorithm) else {
            unreachable!("finalize() was not called");
        };
        let p = reader.read(need)?;
        Ok(self.string_match(&sc.context, algorithm, p) && self.test(sc, p))
    }

    /// The tests which do not depend on a string; the expensive tests are the last.
    fn test(&self, sc: &SearchContext, p: &mut Package) -> bool {
        let c = &sc.context;
        let any = |test: &dyn Fn(&Version) -> bool| p.versions.iter().any(test);
        let in_list = |list: &BTreeSet<usize>, v: &Version| list.contains(&v.overlay_key);
        if self.slotted && (!p.nontrivial_slots || (self.multi_slot && p.slotlist().len() <= 1)) {
            return false;
        }
        if (self.overlay && p.largest_overlay == 0)
            || self.overlay_list.as_ref().is_some_and(|l| !any(&|v| in_list(l, v)))
            || self.overlay_only_list.as_ref().is_some_and(|l| any(&|v| !in_list(l, v)))
            || (self.have_virtual && !sc.format.have_virtual(p, false))
            || (self.have_nonvirtual && !sc.format.have_virtual(p, true))
        {
            return false;
        }
        if self.installed {
            let n = c.vardb.installed(p).len();
            if n == 0 || (n == 1 && self.multi_installed) {
                return false;
            }
        }
        if let Some(list) = &self.in_overlay_inst_list {
            let ins = c.vardb.installed(p);
            if !any(&|v| in_list(list, v) && ins.iter().any(|i| i.cmp_basic(v) == Equal)) {
                return false;
            }
        }
        if let Some(list) = &self.from_overlay_inst_list
            && !c.vardb.installed(p).iter().any(|i| {
                c.vardb.read_overlay(p, i, c.header) && list.contains(&i.overlay_key.get())
            })
        {
            return false;
        }
        match self.dup_packages {
            Some(true) if !p.at_least_two_overlays => return false,
            Some(false) if p.same_overlay_key => return false,
            _ => {}
        }
        match self.dup_versions {
            Some(true) if p.duplicates != Duplicates::Overlays => return false,
            Some(false) if p.duplicates == Duplicates::None => return false,
            _ => {}
        }
        if self.restrictions != 0 || self.properties != 0 {
            let test = |(restrict, properties): (u16, u8)| {
                restrict & self.restrictions == self.restrictions
                    && properties & self.properties == self.properties
            };
            if !any(&|v| test((v.restrict, v.properties)))
                && !c.vardb.installed(p).iter().any(|i| test(c.vardb.read_restricted(p, i, c.header)))
            {
                return false;
            }
        }
        if self.binarynum != 0
            && !any(&|v| v.bin.have_minimal(v, c.ps, p, self.binarynum))
            && !c.vardb.installed(p).iter().any(|i| i.bin.have_minimal(i, c.ps, p, self.binarynum))
        {
            return false;
        }
        if self.obsolete.as_ref().is_some_and(|o| !o.is_match(sc, p)) {
            return false;
        }
        if let Some(mode) = self.upgrade {
            match mode {
                LocalMode::Default => c.stability.set_stability(p),
                mode => c.stability.set_stability_for(mode == LocalMode::Local, p),
            }
            if !p.recommend(Some(c.vardb), c.ps, true, true) {
                return false;
            }
        }
        if self.stability_default != 0 {
            c.stability.set_stability(p);
            if !stability_test(p, self.stability_default) {
                return false;
            }
        }
        for (local, what) in [(true, self.stability_local), (false, self.stability_nonlocal)] {
            if what != 0 {
                c.stability.set_stability_for(local, p);
                if !stability_test(p, what) {
                    return false;
                }
            }
        }
        if self.instability != 0 {
            c.stability.set_stability_for(false, p);
            if !self.instability_test(c, p) {
                return false;
            }
        }
        if self.world || self.worldset {
            c.stability.set_stability(p);
            if self.world
                && !p.is_world()
                && (self.world_only_file || !p.is_world_sets())
                && (self.world_only_selected || !p.is_system())
            {
                return false;
            }
            if self.worldset
                && !p.is_world_sets()
                && (self.worldset_only_selected || !p.is_system())
            {
                return false;
            }
        }
        !self.marked || sc.marked_list.as_ref().is_none_or(|l| l.mask_matches(p))
    }

    fn instability_test(&self, c: &Context, p: &Package) -> bool {
        p.versions.iter().any(|v| {
            let mut have = 0;
            if v.is_hard_masked() {
                have |= stable::FULL | stable::NONMASKED;
            }
            if !v.is_stable() {
                have |= stable::FULL;
            }
            if v.is_unstable() {
                have |= stable::FULL | stable::TESTING;
            }
            self.instability & have == self.instability
                && c.vardb.is_installed_version(p, v, c.header) != 0
        })
    }
}

/// Is the redundancy r found under the conditions specified by t?
fn have_redundant(c: &Context, p: &Package, r: u32, t: &RedAtom) -> bool {
    let r = r & t.red;
    if r == 0 {
        return false;
    }
    if t.only & r != 0 && c.vardb.installed(p).is_empty() == (t.oins & r != 0) {
        return false;
    }
    let unrestricted = r & t.spc == 0;
    let uninstalled = r & t.ins == 0;
    if r & t.all == 0 {
        // some or some-installed or some-uninstalled
        return p.versions.iter().any(|v| {
            v.redundant & r != 0
                && (unrestricted || uninstalled == (c.vardb.is_installed_version(p, v, c.header) == 0))
        });
    }
    // all, all-installed or all-uninstalled
    let mut ret = false;
    let mut prev: Option<&Version> = None;
    for v in p.versions.iter().rev() {
        if v.redundant & r != 0 {
            // "all" should also mean at least once
            ret = true;
        } else if unrestricted {
            return false;
        } else {
            let mut installed = c.vardb.is_installed_version(p, v, c.header);
            // If in doubt about the overlay only consider as installed
            // if it is the highest version (and so usually from the last overlay)
            if installed < 0 && prev.is_some_and(|prev| v.cmp_basic(prev) == Equal) {
                installed = 0;
            }
            if uninstalled == (installed == 0) {
                return false;
            }
        }
        prev = Some(v);
    }
    ret
}

impl Obsolete {
    fn is_match(&self, sc: &SearchContext, p: &mut Package) -> bool {
        let c = &sc.context;
        let flags = self.red.0.red | self.red.1.red;
        let Some(user) = &c.ps.user_config else {
            return false;
        };
        if self.test_installed == 0 && flags == 0 {
            return false;
        }
        let nowarn = sc.nowarn_flags(p);
        let flags = flags & !nowarn.0;
        let test_ins = self.test_installed & !nowarn.1;
        let redundant = |p: &Package, flags: u32| {
            (0..u32::BITS).map(|i| 1 << i).filter(|bit| flags & bit != 0).any(|r| {
                have_redundant(c, p, r, &self.red.0) || have_redundant(c, p, r, &self.red.1)
            })
        };
        let r = flags & red::ALL_MASKSTUFF;
        if r != 0 && user.set_masks(c.ps, p, r, false) && redundant(p, r) {
            return true;
        }
        let r = flags & red::ALL_KEYWORDS;
        if r != 0 && user.set_keyflags(c.ps, p, r) && redundant(p, r) {
            return true;
        }
        for files in [
            red::DOUBLE_USE | red::IN_USE,
            red::DOUBLE_ENV | red::IN_ENV,
            red::DOUBLE_LICENSE | red::IN_LICENSE,
            red::DOUBLE_RESTRICT | red::IN_RESTRICT,
            red::DOUBLE_CFLAGS | red::IN_CFLAGS,
        ] {
            let r = flags & files;
            if r != 0 && user.check_files(c.ps, p, r) && redundant(p, r) {
                return true;
            }
        }
        if test_ins & ins::NONEXISTENT == 0 {
            return false;
        }
        if test_ins & ins::MASKED != 0 {
            user.set_masks(c.ps, p, 0, false);
            user.set_keyflags(c.ps, p, 0);
        }
        // Is there an installed version which is not available?
        !c.vardb.installed(p).iter().all(|i| {
            p.versions.iter().any(|v| {
                i.cmp_ext(v) == Equal
                    && (test_ins & ins::MASKED == 0 || (!v.is_hard_masked() && v.is_stable()))
                    && (test_ins & ins::OVERLAY == 0
                        || (c.vardb.read_overlay(p, i, c.header)
                            && i.overlay_key.get() == v.overlay_key))
            })
        })
    }
}
