//! The database of installed packages

use crate::db::{DbHeader, OVTEST_LABEL};
use crate::portage::package::Package;
use crate::portage::version::{
    BasicVersion, BinPkg, Depend, ExtVersion, IUseSet, Parsed, USE_DEPEND, Version, calc_restrict,
    full_slot, long_slot,
};
use crate::say_error;
use crate::tk::files::{get_mtime, pushback_lines, scandir};
use crate::tk::strutil::{
    WordSet, atos, explode_atom, insertion_sort, join, slot_subslot_full, words,
};
use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;

/// The useflags of an installed version
#[derive(Default)]
pub struct InstUse {
    /// IUSE in natural order
    pub iuse: Vec<String>,
    pub used: WordSet,
}

/// An installed version. The data are only read when they are needed.
#[derive(Default)]
pub struct InstVersion {
    pub basic: BasicVersion,
    /// The slot and subslot; the default "0" is always stored as ""
    pub slot: RefCell<(String, String)>,
    pub know_slot: Cell<bool>,
    read_failed: Cell<bool>,
    pub overlay_key: Cell<usize>,
    /// Whether the overlay could be determined
    overlay: OnceCell<bool>,
    pub reponame: RefCell<String>,
    eapi: OnceCell<String>,
    inst_use: OnceCell<InstUse>,
    /// The restrict and properties flags
    restricted: OnceCell<(u16, u8)>,
    date: OnceCell<i64>,
    depend: OnceCell<Depend>,
    pub bin: BinPkg,
}

impl Deref for InstVersion {
    type Target = BasicVersion;
    fn deref(&self) -> &BasicVersion {
        &self.basic
    }
}

impl InstVersion {
    pub fn set_slotname(&self, s: &str) {
        *self.slot.borrow_mut() = slot_subslot_full(s);
    }

    pub fn long_fullslot(&self) -> String {
        let s = self.slot.borrow();
        full_slot(long_slot(&s.0), &s.1)
    }

    /// Compare, considering the overlay only if it is known
    pub fn cmp_ext(&self, right: &ExtVersion) -> Ordering {
        self.basic.cmp_basic(&right.basic).then_with(|| {
            let key = self.overlay_key.get();
            if self.overlay.get() != Some(&true) || key == right.overlay_key {
                return Ordering::Equal;
            }
            (0, key).cmp(&(right.priority, right.overlay_key))
        })
    }
}

pub struct VarDbPkg {
    directory: String,
    get_slots: bool,
    care_of_slots: bool,
    care_of_deps: bool,
    get_restrictions: bool,
    care_of_restrictions: bool,
    use_build_time: bool,
    /// 1: check, 0: do not check, -1: check, but fall back to the only possible overlay
    pub check_installed_overlays: i32,
    /// The packages of each category which was already read
    installed: RefCell<HashMap<String, HashMap<String, Rc<Vec<InstVersion>>>>>,
}

impl VarDbPkg {
    pub fn new(
        directory: String,
        get_slots: bool,
        care_of_slots: bool,
        care_of_deps: bool,
        get_restrictions: bool,
        care_of_restrictions: bool,
        use_build_time: bool,
    ) -> Self {
        VarDbPkg {
            directory,
            get_slots: get_slots || care_of_slots,
            care_of_slots,
            care_of_deps,
            get_restrictions,
            care_of_restrictions,
            use_build_time,
            check_installed_overlays: 0,
            installed: RefCell::default(),
        }
    }

    pub fn care_slots(&self) -> bool {
        self.care_of_slots
    }

    /// The installed versions of the package
    pub fn installed(&self, p: &Package) -> Rc<Vec<InstVersion>> {
        let mut installed = self.installed.borrow_mut();
        if !installed.contains_key(&p.category) {
            installed.insert(p.category.clone(), self.read_category(&p.category));
        }
        installed[&p.category].get(&p.name).cloned().unwrap_or_default()
    }

    fn read_category(&self, category: &str) -> HashMap<String, Rc<Vec<InstVersion>>> {
        let mut ret: HashMap<_, Vec<InstVersion>> = HashMap::new();
        let dir = format!("{}{category}", self.directory);
        for entry in scandir(&dir, false, |n| !n.starts_with('.')).unwrap_or_default() {
            let Some((name, version)) = explode_atom(&entry) else {
                continue;
            };
            let mut inst = InstVersion::default();
            let mut err = String::new();
            let r = inst.basic.parse(version, 1, &mut err);
            if r != Parsed::Ok {
                say_error!("%s", err);
            }
            if r != Parsed::Error {
                ret.entry(name.to_string()).or_default().push(inst);
            }
        }
        ret.into_iter()
            .map(|(name, mut v)| {
                insertion_sort(&mut v, |a, b| a.cmp_basic(b));
                (name, Rc::new(v))
            })
            .collect()
    }

    fn dir(&self, p: &Package, v: &BasicVersion) -> String {
        format!("{}{}/{}-{}", self.directory, p.category, p.name, v.full())
    }

    /// The nonempty lines of the file; None if it cannot be read
    fn lines(&self, p: &Package, v: &BasicVersion, file: &str) -> Option<Vec<String>> {
        let mut lines = Vec::new();
        let path = format!("{}/{file}", self.dir(p, v));
        pushback_lines(&path, &mut lines, false, false, 1).ok()?;
        Some(lines)
    }

    /// Test if a particular version is installed from the correct overlay.
    /// Return 1 (yes) or 0 (no) or -1 (might be - overlay unclear)
    pub fn is_installed_version(&self, p: &Package, v: &Version, header: &DbHeader) -> i32 {
        let ins = self.installed(p);
        match ins.iter().find(|i| i.cmp_basic(v) == Ordering::Equal) {
            None => 0,
            Some(i) if !self.read_overlay(p, i, header) => -1,
            Some(i) => (i.overlay_key.get() == v.overlay_key) as i32,
        }
    }

    /// The matching available version
    pub fn get_available<'a>(
        &self,
        p: &'a Package,
        v: &InstVersion,
        header: &DbHeader,
    ) -> Option<&'a Version> {
        p.versions.iter().find(|it| {
            it.cmp_basic(v) == Ordering::Equal
                && (!self.read_slot(p, v) || {
                    let slot = v.slot.borrow();
                    it.slot == slot.0 && it.subslot == slot.1
                })
                && (!self.read_overlay(p, v, header) || it.overlay_key == v.overlay_key.get())
        })
    }

    /// Return true if the overlay is known
    pub fn read_overlay(&self, p: &Package, v: &InstVersion, header: &DbHeader) -> bool {
        *v.overlay.get_or_init(|| {
            let check = self.check_installed_overlays;
            // Do not really check if the package is only at one overlay.
            if check == 0 && p.same_overlay_key {
                v.overlay_key.set(p.largest_overlay);
                return true;
            }
            let label = self.read_overlay_label(p, v);
            v.reponame.borrow_mut().clone_from(&label);
            let key = if !label.is_empty() {
                header.find_overlay(&label, None, 0, OVTEST_LABEL)
            } else if check < 0 && p.same_overlay_key {
                Some(p.largest_overlay)
            } else {
                None
            };
            v.overlay_key.set(key.unwrap_or(v.overlay_key.get()));
            key.is_some()
        })
    }

    pub fn read_overlay_label(&self, p: &Package, v: &BasicVersion) -> String {
        let lines = |file| self.lines(p, v, file).unwrap_or_default();
        lines("repository").into_iter().chain(lines("REPOSITORY")).next().unwrap_or_default()
    }

    pub fn read_slot(&self, p: &Package, v: &InstVersion) -> bool {
        if v.know_slot.get() {
            return true;
        }
        if !self.get_slots || v.read_failed.get() {
            return false;
        }
        let Some(lines) = self.lines(p, v, "SLOT") else {
            // As in the original, only the next call will report the failure.
            v.read_failed.set(true);
            return true;
        };
        match lines.first() {
            Some(s) if s != "0" => v.set_slotname(s),
            _ => v.set_slotname(""),
        }
        v.know_slot.set(true);
        true
    }

    pub fn read_eapi<'a>(&self, p: &Package, v: &'a InstVersion) -> &'a str {
        v.eapi.get_or_init(|| {
            let line = self.lines(p, v, "EAPI").and_then(|l| l.into_iter().next());
            line.unwrap_or_else(|| "0".to_string())
        })
    }

    pub fn read_use<'a>(&self, p: &Package, v: &'a InstVersion) -> &'a InstUse {
        let strip = |s: &str| s.trim_start_matches(['+', '-']).to_string();
        v.inst_use.get_or_init(|| {
            let (Some(iuse), Some(used)) = (self.lines(p, v, "IUSE"), self.lines(p, v, "USE"))
            else {
                return InstUse::default();
            };
            let mut set = IUseSet::default();
            iuse.iter().flat_map(|l| words(l)).for_each(|w| set.insert_word(&strip(w)));
            let used = used.iter().flat_map(|l| words(l)).map(strip);
            InstUse {
                iuse: set.natural().iter().map(|(name, _)| name.to_string()).collect(),
                used: used.filter(|u| set.contains(u)).collect(),
            }
        })
    }

    /// The restrict and properties flags
    pub fn read_restricted(&self, p: &Package, v: &InstVersion, header: &DbHeader) -> (u16, u8) {
        if !self.get_restrictions {
            return (0, 0);
        }
        *v.restricted.get_or_init(|| {
            let available = self.get_available(p, v, header);
            let (restrict, properties) =
                available.map_or((0, 0), |av| (av.restrict, av.properties));
            if available.is_some() && !self.care_of_restrictions {
                return (restrict, properties);
            }
            // It is OK if the file does not exist: Portage does this if RESTRICT is not set.
            let lines = self.lines(p, v, "RESTRICT").unwrap_or_default();
            (calc_restrict(&join(lines, " ")), properties)
        })
    }

    pub fn read_date(&self, p: &Package, v: &InstVersion) -> i64 {
        *v.date.get_or_init(|| {
            let lines = self.use_build_time.then(|| self.lines(p, v, "BUILD_TIME")).flatten();
            let date = lines.unwrap_or_default().iter().map(|l| atos(l)).find(|d| *d != 0);
            date.or_else(|| get_mtime(&self.dir(p, v))).unwrap_or(0)
        })
    }

    pub fn read_depend<'a>(
        &self,
        p: &Package,
        v: &'a InstVersion,
        header: &DbHeader,
    ) -> &'a Depend {
        v.depend.get_or_init(|| {
            if USE_DEPEND.load(Relaxed)
                && !self.care_of_deps
                && let Some(av) = self.get_available(p, v, header)
            {
                return av.depend.clone();
            }
            let mut depend = Depend::default();
            let files = ["DEPEND", "RDEPEND", "PDEPEND", "BDEPEND", "IDEPEND"];
            depend.set(files.map(|f| join(self.lines(p, v, f).unwrap_or_default(), " ")), true);
            depend
        })
    }
}
