use crate::portage::settings::PortageSettings;
use crate::portage::vardb::{InstVersion, VarDbPkg};
use crate::portage::version::{IUseSet, Version, mask};
use std::cell::OnceCell;
use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Duplicates {
    #[default]
    None,
    /// Duplicate versions are somewhere
    Some,
    /// Duplicate versions are both in overlays
    Overlays,
}

/// The version indices of each slot, sorted with respect to the first version
type SlotList = Vec<(String, Vec<usize>)>;

/// A package with the sorted list of its versions
#[derive(Clone)]
pub struct Package {
    pub versions: Vec<Version>,
    pub duplicates: Duplicates,
    /// The largest overlay from which one of the version comes
    pub largest_overlay: usize,
    /// True if at least one slot is nonempty (different from "0")
    pub nontrivial_slots: bool,
    pub same_overlay_key: bool,
    pub at_least_two_overlays: bool,
    pub main_repo_key: bool,
    /// The union of the maskflags of the versions
    pub local_collects: u8,
    saved_collects: [u8; 5],
    pub category: String,
    pub name: String,
    pub desc: String,
    pub homepage: String,
    pub licenses: String,
    pub iuse: IUseSet,
    allow_upgrade_slots: OnceCell<bool>,
    slotlist: OnceCell<SlotList>,
    /// The subslot if it is the same for all versions
    unique_subslot: OnceCell<Option<String>>,
}

impl Default for Package {
    fn default() -> Self {
        Package::new("", "")
    }
}

/// The best version among those with the given indices
fn best_of(versions: &[Version], indices: impl DoubleEndedIterator<Item = usize>, unstable: bool) -> Option<usize> {
    indices.rev().find(|i| {
        let v = &versions[*i];
        !v.is_hard_masked() && (v.is_stable() || (unstable && v.is_unstable()))
    })
}

impl Package {
    pub fn new(category: &str, name: &str) -> Self {
        Package {
            versions: Vec::new(),
            duplicates: Duplicates::None,
            largest_overlay: 0,
            nontrivial_slots: false,
            same_overlay_key: true,
            at_least_two_overlays: false,
            main_repo_key: false,
            local_collects: 0,
            saved_collects: [0; 5],
            category: category.to_string(),
            name: name.to_string(),
            desc: String::new(),
            homepage: String::new(),
            licenses: String::new(),
            iuse: IUseSet::default(),
            allow_upgrade_slots: OnceCell::new(),
            slotlist: OnceCell::new(),
            unique_subslot: OnceCell::new(),
        }
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.category, self.name)
    }

    /// Insert a version for which only the basic version and the overlay need to be filled.
    /// After filling the rest, add_version_finalize() must be called with the returned index.
    pub fn add_version_start(&mut self, version: Version) -> usize {
        let mut check = match self.duplicates {
            Duplicates::Overlays => Duplicates::None,
            _ if version.overlay_key != 0 => Duplicates::Overlays,
            Duplicates::Some => Duplicates::None,
            Duplicates::None => Duplicates::Some,
        };
        let mut pos = None;
        for (i, v) in self.versions.iter().enumerate() {
            if pos.is_none() && version.cmp_ext(v) == Less {
                pos = Some(i);
            }
            if check == Duplicates::None {
                if pos.is_some() {
                    break;
                }
                continue;
            }
            if v.cmp_basic(&version) != Equal {
                continue;
            }
            if check == Duplicates::Overlays && v.overlay_key == 0 {
                self.duplicates = Duplicates::Some;
                continue;
            }
            self.duplicates = check;
            check = Duplicates::None;
        }
        let pos = pos.unwrap_or(self.versions.len());
        self.versions.insert(pos, version);
        pos
    }

    pub fn add_version_finalize(&mut self, index: usize) {
        let version = &self.versions[index];
        let key = version.overlay_key;
        self.main_repo_key |= key == 0;
        if self.versions.len() != 1 {
            if self.largest_overlay != key {
                self.same_overlay_key = false;
                self.at_least_two_overlays |= self.largest_overlay != 0 && key != 0;
                self.largest_overlay = self.largest_overlay.max(key);
            }
            self.local_collects |= version.maskflags;
        } else {
            // The original forgets here also that the version is from the main repository.
            self.main_repo_key = false;
            self.nontrivial_slots = false;
            self.same_overlay_key = true;
            self.at_least_two_overlays = false;
            self.largest_overlay = key;
            self.local_collects = version.maskflags;
        }
        self.nontrivial_slots |= !version.slot.is_empty();
        self.iuse.insert_set(&version.iuse);
        self.slotlist.take();
        self.unique_subslot.take();
    }

    pub fn add_version(&mut self, version: Version) {
        let i = self.add_version_start(version);
        self.add_version_finalize(i);
    }

    /// Is the version with this index the latest (or equal to it)?
    pub fn is_latest(&self, index: usize) -> bool {
        self.versions.last().is_some_and(|v| v.cmp_ext(&self.versions[index]) == Equal)
    }

    /// Call this after modifying system or world state of versions
    pub fn finalize_masks(&mut self) {
        self.local_collects = self.versions.iter().fold(0, |m, v| m | v.maskflags);
    }

    pub fn is_system(&self) -> bool {
        self.local_collects & mask::SYSTEM != 0
    }

    pub fn is_profile(&self) -> bool {
        self.local_collects & mask::IN_PROFILE != 0
    }

    pub fn is_world(&self) -> bool {
        self.local_collects & mask::WORLD != 0
    }

    pub fn is_world_sets(&self) -> bool {
        self.local_collects & mask::WORLD_SETS != 0
    }

    pub fn save_maskflags(&mut self, i: usize) {
        self.saved_collects[i] = self.local_collects;
        self.versions.iter_mut().for_each(|v| v.saved_masks[i] = Some(v.maskflags));
    }

    pub fn save_accepted_effective(&mut self, i: usize) {
        self.versions.iter_mut().for_each(|v| v.save_accepted_effective(i));
    }

    /// Return false if the flags have not been saved for some version
    pub fn restore_keyflags(&mut self, i: usize) -> bool {
        // As in the original, this and not restore_maskflags() restores local_collects.
        self.local_collects = self.saved_collects[i];
        self.versions.iter_mut().all(|v| match v.saved_keywords[i] {
            Some(k) => {
                v.keyflags = k;
                true
            }
            None => false,
        })
    }

    pub fn restore_maskflags(&mut self, i: usize) -> bool {
        self.versions.iter_mut().all(|v| match v.saved_masks[i] {
            Some(m) => {
                v.maskflags = m;
                true
            }
            None => false,
        })
    }

    pub fn restore_accepted_effective(&mut self, i: usize) -> bool {
        self.versions.iter_mut().all(|v| v.restore_accepted_effective(i))
    }

    pub fn slotlist(&self) -> &SlotList {
        self.slotlist.get_or_init(|| {
            let mut list = SlotList::new();
            for (i, v) in self.versions.iter().enumerate() {
                match list.iter_mut().find(|s| s.0 == v.slot) {
                    Some(s) => s.1.push(i),
                    None => list.push((v.slot.clone(), vec![i])),
                }
            }
            list
        })
    }

    pub fn calc_allow_upgrade_slots(&self, ps: &PortageSettings) -> bool {
        *self.allow_upgrade_slots.get_or_init(|| ps.calc_allow_upgrade_slots(self))
    }

    pub fn best(&self, unstable: bool) -> Option<usize> {
        best_of(&self.versions, 0..self.versions.len(), unstable)
    }

    pub fn best_slot(&self, slot: &str, unstable: bool) -> Option<usize> {
        let (_, list) = self.slotlist().iter().find(|s| s.0 == slot)?;
        best_of(&self.versions, list.iter().copied(), unstable)
    }

    pub fn best_slots(&self, unstable: bool) -> Vec<usize> {
        let best = |s: &(String, Vec<usize>)| best_of(&self.versions, s.1.iter().copied(), unstable);
        self.slotlist().iter().filter_map(best).collect()
    }

    /// Calculate list of uninstalled upgrade candidates
    pub fn best_slots_upgrade(&self, vardb: &VarDbPkg, ps: &PortageSettings, unstable: bool) -> Vec<usize> {
        let ins = vardb.installed(self);
        if ins.is_empty() {
            return Vec::new();
        }
        let mut need_best = false;
        let mut set = BTreeSet::new();
        for it in ins.iter() {
            if self.guess_slotname(it, Some(vardb), None) {
                let best = self.best_slot(&it.slot.borrow().0, unstable);
                set.extend(best.filter(|b| it.cmp_ext(&self.versions[*b]) != Equal));
            } else {
                need_best = true; // Perhaps the slot was removed
            }
        }
        if need_best || self.calc_allow_upgrade_slots(ps) {
            set.extend(self.best(unstable));
        }
        set.retain(|v| ins.iter().all(|i| i.cmp_ext(&self.versions[*v]) != Equal));
        set.into_iter().collect()
    }

    /// Is version an (installed or uninstalled) upgrade candidate?
    pub fn is_best_upgrade(
        &self,
        check_slots: bool,
        version: usize,
        vardb: &VarDbPkg,
        ps: &PortageSettings,
        unstable: bool,
    ) -> bool {
        let ins = vardb.installed(self);
        if ins.is_empty() {
            return false;
        }
        let mut need_best = !check_slots;
        if check_slots {
            for it in ins.iter() {
                if !self.guess_slotname(it, Some(vardb), None) {
                    need_best = true; // Perhaps the slot was removed
                } else if self.best_slot(&it.slot.borrow().0, unstable) == Some(version) {
                    return true;
                }
            }
            need_best = need_best || self.calc_allow_upgrade_slots(ps);
        }
        need_best && self.best(unstable) == Some(version)
    }

    /// Get the name of a slot of an installed version, possibly reading it from disk.
    /// Return true if a reasonable choice seems to be found
    /// (v.know_slot determines whether we had full success).
    pub fn guess_slotname(&self, v: &InstVersion, vardb: Option<&VarDbPkg>, force: Option<&str>) -> bool {
        if v.know_slot.get() {
            return true;
        }
        if let Some(vardb) = vardb {
            if vardb.care_slots() {
                if vardb.read_slot(self, v) {
                    return true;
                }
                if let Some(s) = force {
                    v.set_slotname(s);
                }
                return false;
            }
            // An overlay which is not read yet counts as the main repository.
            let key = v.overlay_key.get();
            let same = |m: &&Version| m.overlay_key == key && v.cmp_basic(m) == Equal;
            if let Some(m) = self.versions.iter().find(same) {
                *v.slot.borrow_mut() = (m.slot.clone(), m.subslot.clone());
                v.know_slot.set(true);
                return true;
            }
            if vardb.read_slot(self, v) {
                return true;
            }
        }
        if let [(slot, _)] = &self.slotlist()[..] {
            // There is only one slot, so the choice seems clear.
            // However, perhaps our package is from an old database
            // (e.g. in eix-diff) and so there might be new slots elsewhere
            // Therefore we better don't modify v.know_slot.
            let subslot = self.unique_subslot.get_or_init(|| {
                let first = &self.versions.first()?.subslot;
                self.versions.iter().all(|m| m.subslot == *first).then(|| first.clone())
            });
            *v.slot.borrow_mut() = (slot.clone(), subslot.clone().unwrap_or_default());
            return true;
        }
        if let Some(s) = force {
            v.set_slotname(s);
        }
        false
    }

    /// Has p a worse/missing best_slot?
    fn worse_best_slots(&self, p: &Package) -> bool {
        self.slotlist().iter().any(|(slot, list)| {
            let best = best_of(&self.versions, list.iter().copied(), false);
            best.is_some_and(|t| {
                let other = p.best_slot(slot, false);
                other.is_none_or(|o| self.versions[t].cmp_ext(&p.versions[o]) == Greater)
            })
        })
    }

    /// Compare best() version with that of p.
    fn compare_best(&self, p: &Package) -> Ordering {
        match (self.best(false), p.best(false)) {
            (Some(t), Some(o)) => self.versions[t].cmp_ext(&p.versions[o]),
            (t, o) => t.is_some().cmp(&o.is_some()),
        }
    }

    /// Has p a worse/missing best/best_slot?
    pub fn have_worse(&self, p: &Package, test_slots: bool) -> bool {
        if test_slots { self.worse_best_slots(p) } else { self.compare_best(p) == Greater }
    }

    /// Does p differ in at least one best/best_slot?
    pub fn differ(&self, p: &Package, test_slots: bool) -> bool {
        if test_slots {
            self.worse_best_slots(p) || p.worse_best_slots(self)
        } else {
            self.compare_best(p) != Equal
        }
    }

    /// Compare best_slots() versions with that installed in v.
    /// 0: All installed versions are best and (unless only_installed) one is installed
    ///    or nothing is installed and nothing can be installed
    /// 1: upgrade necessary but no downgrade
    /// -1: downgrade necessary but no upgrade
    /// 2: upgrade and downgrade necessary
    /// 4: (unless only_installed) nothing is installed, but one can be installed
    fn check_best_slots(&self, v: Option<&VarDbPkg>, only_installed: bool) -> i32 {
        let ins = v.map(|v| v.installed(self)).unwrap_or_default();
        if ins.is_empty() {
            return if !only_installed && self.best(false).is_some() { 4 } else { 0 };
        }
        let (mut downgrade, mut upgrade) = (false, false);
        for it in ins.iter() {
            if !self.guess_slotname(it, v, None) {
                // Perhaps the slot was removed:
                downgrade = true;
                upgrade |= self
                    .best(false)
                    .is_some_and(|b| it.cmp_ext(&self.versions[b]) == Less);
                continue;
            }
            let best = self.best_slot(&it.slot.borrow().0, false);
            match best.map(|b| it.cmp_ext(&self.versions[b])) {
                None | Some(Greater) => downgrade = true,
                Some(Less) => upgrade = true,
                Some(Equal) => {}
            }
        }
        match (upgrade, downgrade) {
            (true, true) => 2,
            (true, false) => 1,
            (false, true) => -1,
            (false, false) => 0,
        }
    }

    /// Compare best() version with that installed in v.
    /// 0: All installed versions are best and (unless only_installed) one is installed
    ///    or nothing is installed and nothing can be installed
    /// 1: upgrade necessary
    /// -1: downgrade necessary
    /// 3: (if test_slot) everything matches, but slots are different
    /// 4: (unless only_installed) nothing is installed, but one can be installed
    fn check_best(&self, v: Option<&VarDbPkg>, only_installed: bool, test_slot: bool) -> i32 {
        let best = self.best(false).map(|b| &self.versions[b]);
        let ins = v.map(|v| v.installed(self)).unwrap_or_default();
        if ins.is_empty() {
            return if !only_installed && best.is_some() { 4 } else { 0 };
        }
        let Some(best) = best else {
            return -1;
        };
        for it in ins.iter() {
            match best.cmp_basic(&it.basic) {
                Greater => continue,
                Less => return -1,
                Equal => {}
            }
            let same = !test_slot
                || (self.guess_slotname(it, v, None) && best.slot == it.slot.borrow().0);
            return if same { 0 } else { 3 };
        }
        1
    }

    /// Can we upgrade v or has v different slots?
    pub fn can_upgrade(&self, v: Option<&VarDbPkg>, ps: &PortageSettings, only_installed: bool, test_slots: bool) -> bool {
        if !test_slots {
            return self.check_best(v, only_installed, false) > 0;
        }
        (self.calc_allow_upgrade_slots(ps) && self.check_best(v, only_installed, true) > 0)
            || self.check_best_slots(v, only_installed) > 0
    }

    /// Must we downgrade v or has v different categories/slots?
    pub fn must_downgrade(&self, v: Option<&VarDbPkg>, test_slots: bool) -> bool {
        let c = self.check_best(v, true, test_slots);
        if c < 0 || c == 3 {
            return true;
        }
        test_slots && {
            let c = self.check_best_slots(v, true);
            c < 0 || c == 2
        }
    }

    /// Do we have an upgrade/downgrade recommendation?
    pub fn recommend(&self, v: Option<&VarDbPkg>, ps: &PortageSettings, only_installed: bool, test_slots: bool) -> bool {
        self.can_upgrade(v, ps, only_installed, test_slots) || self.must_downgrade(v, test_slots)
    }

    /// The current keyflags and maskflags to be passed to restore_flags()
    pub fn save_flags(&self) -> Vec<(u8, u8)> {
        self.versions.iter().map(|v| (v.keyflags, v.maskflags)).collect()
    }

    pub fn restore_flags(&mut self, saved: &[(u8, u8)]) {
        for (v, s) in self.versions.iter_mut().zip(saved) {
            (v.keyflags, v.maskflags) = *s;
        }
    }
}

/// Packages sorted by category and name
#[derive(Default)]
pub struct PackageTree(pub BTreeMap<String, BTreeMap<String, Package>>);

impl PackageTree {
    pub fn count_packages(&self) -> usize {
        self.0.values().map(BTreeMap::len).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portage::version::key;

    fn package(versions: &[(&str, &str, usize)]) -> Package {
        let mut p = Package::new("c", "n");
        for (s, slot, overlay) in versions {
            let mut v = Version::default();
            v.keyflags = key::STABLE;
            v.basic.parse(s, 1, &mut String::new());
            v.set_slotname(slot);
            v.overlay_key = *overlay;
            p.add_version(v);
        }
        p
    }

    #[test]
    fn add_versions() {
        let p = package(&[("2", "2", 0), ("1", "0", 0), ("3", "2", 1), ("1", "0", 2)]);
        let order: Vec<_> = p.versions.iter().map(|v| (v.full(), v.overlay_key)).collect();
        assert_eq!(order, [("1".into(), 0), ("1".into(), 2), ("2".into(), 0), ("3".into(), 1)]);
        assert!(p.duplicates == Duplicates::Some && p.nontrivial_slots && !p.same_overlay_key);
        assert_eq!(p.best_slots(false), [1, 3]);
        assert_eq!(p.largest_overlay, 2);
    }

    #[test]
    fn compare_packages() {
        let (a, b) = (package(&[("1", "0", 0), ("2", "2", 0)]), package(&[("1", "0", 0)]));
        assert!(a.have_worse(&b, true) && !b.have_worse(&a, true) && b.differ(&a, false));
    }
}
