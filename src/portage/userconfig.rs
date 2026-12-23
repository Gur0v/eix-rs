//! The user's settings in /etc/portage/package.*

use crate::die;
use crate::portage::mask::{Mask, MaskType};
use crate::portage::mask_list::{MaskList, PreList};
use crate::portage::package::Package;
use crate::portage::profile::CascadingProfile;
use crate::portage::settings::PortageSettings;
use crate::portage::version::{
    Parsed, SAVEKEY_ACCEPT, SAVEKEY_USER, SAVEMASK_FILE, SAVEMASK_USER, SAVEMASK_USERFILE,
    SAVEMASK_USERPROFILE, key, red,
};
use crate::tk::files::pushback_lines;
use crate::tk::fmt::tr;
use crate::tk::strutil::{WordSet, resolve_plus_minus, words};
use std::cell::OnceCell;
use std::collections::HashSet;

/// The files which are only checked for redundancy
const CHECK_FILES: [(&str, u32, u32); 5] = [
    ("use", red::DOUBLE_USE, red::IN_USE),
    ("env", red::DOUBLE_ENV, red::IN_ENV),
    ("license", red::DOUBLE_LICENSE, red::IN_LICENSE),
    ("accept_restrict", red::DOUBLE_RESTRICT, red::IN_RESTRICT),
    ("cflags", red::DOUBLE_CFLAGS, red::IN_CFLAGS),
];

pub struct UserConfig {
    masks: MaskList,
    accept_keywords: MaskList,
    checked: [OnceCell<MaskList>; 5],
    /// The cascading profile, including local settings (if it differs from the global one)
    pub profile: Option<CascadingProfile>,
}

/// What made a version stable
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Used {
    Nothing,
    Stable,
    Unstable,
    AlienStable,
    AlienUnstable,
    Everything,
}

fn read_version_file(ps: &PortageSettings, file: &str) -> MaskList {
    let mut list = MaskList::default();
    let mut lines = Vec::new();
    // Nonexistent files are just treated as empty.
    let _ = pushback_lines(file, &mut lines, true, true, 0);
    for (i, line) in lines.iter().enumerate().filter(|l| !l.1.is_empty()) {
        let (atom, args) = match line.split_once(['\t', ' ']) {
            Some((atom, _)) => (atom, true),
            None => (line.as_str(), false),
        };
        let mut m = Mask::new(MaskType::None);
        let mut err = String::new();
        let r = m.parse(atom, &mut err, 1, None);
        if r != Parsed::Ok {
            ps.parse_error.output(file, i + 1, line, &err);
        }
        if r != Parsed::Error {
            if args {
                m.keywords = "1".to_string();
            }
            list.add(m);
        }
    }
    list
}

fn apply_keyword(
    key: &str,
    keywords: &HashSet<&str>,
    kf: u8,
    arch: &WordSet,
    redundant: &mut u32,
    check: u32,
    shortcut: bool,
) -> Used {
    if key.starts_with('-') {
        *redundant |= check & red::STRANGE;
        return Used::Nothing;
    }
    let blank = key.strip_prefix('~').unwrap_or(key);
    let unstable = key.starts_with('~');
    let in_arch = || arch.contains(blank) || arch.contains(&format!("~{blank}"));
    let found = keywords.contains(key)
        || (!key.starts_with('*') && keywords.contains("*"))
        || (unstable && keywords.contains("~*"));
    if !found {
        match key {
            "**" => return Used::Everything,
            "*" if kf & key::SOMESTABLE != 0 => return Used::AlienStable,
            "~*" if kf & key::TILDESTARMATCH != 0 => return Used::AlienUnstable,
            "~*" => {
                *redundant |= check & red::STRANGE;
                return Used::Nothing;
            }
            _ => {}
        }
        // The keyword is strange if it occurs neither in ARCH nor in KEYWORDS (possibly with -/~).
        if check & red::STRANGE != 0
            && !in_arch()
            && !arch.contains(&format!("-{blank}"))
            && !keywords.contains(blank)
            && !keywords.contains(format!("~{blank}").as_str())
            && !keywords.contains(format!("-{blank}").as_str())
        {
            *redundant |= red::STRANGE;
        }
        return Used::Nothing;
    }
    match key {
        // We do not care what stabilized it
        _ if shortcut => Used::Stable,
        "~*" => Used::AlienUnstable,
        _ if unstable && in_arch() => Used::Unstable,
        _ if unstable => Used::AlienUnstable,
        "*" => Used::AlienStable,
        "**" => Used::Everything,
        _ if in_arch() => Used::Stable,
        _ => Used::AlienStable,
    }
}

impl UserConfig {
    pub fn new(ps: &PortageSettings, profile: Option<CascadingProfile>) -> Self {
        let path = |name: &str| format!("{}/etc/portage/package.{name}", ps.eprefixconf);
        let mut pre = PreList::default();
        let mut lines = Vec::new();
        for name in ["keywords", "accept_keywords"] {
            let file = path(name);
            // The lines read before an error are used with the next file.
            if pushback_lines(&file, &mut lines, true, true, 0).is_ok() {
                pre.handle_file(&lines, &file, None, true, false);
                lines.clear();
            }
        }
        let mut accept_keywords = MaskList::default();
        pre.initialize_keywords(&mut accept_keywords, &ps.raised_arch, &ps.parse_error);
        let mut masks = MaskList::default();
        masks.add_file(&path("mask"), MaskType::Mask, true, true, &ps.parse_error);
        masks.add_file(&path("unmask"), MaskType::Unmask, true, false, &ps.parse_error);
        UserConfig { masks, accept_keywords, checked: Default::default(), profile }
    }

    /// Check for redundancy in the files with useflags etc.
    /// Return true if something from a file with a requested check applied.
    pub fn check_files(&self, ps: &PortageSettings, p: &mut Package, check: u32) -> bool {
        let mut ret = false;
        for (i, (name, double, contained)) in CHECK_FILES.iter().enumerate() {
            if check & (double | contained) != 0 {
                let list = self.checked[i].get_or_init(|| {
                    let file = format!("{}/etc/portage/package.{name}", ps.eprefixconf);
                    read_version_file(ps, &file)
                });
                ret |= check_list(ps, p, list, check & double, check & contained);
            }
        }
        ret
    }

    fn set_profile_masks(&self, ps: &PortageSettings, p: &mut Package) {
        if p.restore_maskflags(SAVEMASK_USERPROFILE) {
            return;
        }
        match &self.profile {
            Some(profile) => profile.apply_masks(p, ps),
            None => ps.set_masks(p, false),
        }
        p.save_maskflags(SAVEMASK_USERPROFILE);
    }

    /// Return true if something from /etc/portage/package.* applied and check involves masks
    pub fn set_masks(
        &self,
        ps: &PortageSettings,
        p: &mut Package,
        check: u32,
        filemask_is_profile: bool,
    ) -> bool {
        let index = if filemask_is_profile { SAVEMASK_USERFILE } else { SAVEMASK_USER };
        if check & red::ALL_KEYWORDS == 0 && p.restore_maskflags(index) {
            return false;
        }
        if !filemask_is_profile {
            self.set_profile_masks(ps, p);
        } else if !p.restore_maskflags(SAVEMASK_FILE) {
            die!(tr("internal error: Tried to restore nonlocal mask without saving"));
        }
        let ret = self.masks.apply_masks(p, check);
        for v in &mut p.versions {
            for i in v.sets_indizes.clone() {
                self.masks.apply_set_masks(v, &ps.set_names[i]);
            }
        }
        ps.finalize(p);
        p.save_maskflags(index);
        ret
    }

    /// Return true if something from /etc/portage/package.* applied and check involves keywords
    pub fn set_keyflags(&self, ps: &PortageSettings, p: &mut Package, check: u32) -> bool {
        if check & red::ALL_KEYWORDS == 0 && p.restore_keyflags(SAVEKEY_USER) {
            return false;
        }
        ps.effective_keywords_userprofile(p);
        // The keywords from the files for each version
        let mut from_file: Vec<Vec<&str>> = vec![Vec::new(); p.versions.len()];
        let mut applied = false;
        for m in self.accept_keywords.get(p) {
            for (v, file) in p.versions.iter_mut().zip(&mut from_file).filter(|v| m.test(v.0)) {
                applied = true;
                file.extend(words(&m.keywords));
                if m.locally_double {
                    v.redundant |= check & red::DOUBLE_LINE;
                }
            }
        }
        let shortcut = check & (red::MIXED | red::WEAKER) == 0;
        for (v, file) in p.versions.iter_mut().zip(from_file) {
            // Calculate state of ACCEPT_KEYWORDS, taking into account
            // package.accept_keywords and sets from package.keywords
            let mut redundant = v.redundant;
            let mut kv: Vec<String> = Vec::new();
            kv.extend(words(&v.accepted_keywords).map(String::from));
            for i in &v.sets_indizes {
                for m in self.accept_keywords.get_setname(&ps.set_names[*i]) {
                    kv.extend(words(&m.keywords).map(String::from));
                }
            }
            let mut kf;
            if kv.is_empty() {
                kv.clone_from(&ps.accepted_keywords);
                kf = v.get_keyflags(&ps.accepted_keywords_set);
                v.saved_keywords[SAVEKEY_ACCEPT] = Some(kf);
            } else {
                let mut s = WordSet::new();
                resolve_plus_minus(&mut s, ps.accepted_keywords.iter().chain(&kv), None);
                kf = v.get_keyflags(&s);
                kv = s.into_iter().collect();
            }
            let originally_stable = kf & key::STABLE != 0;
            const OTHER: u32 = red::ALL_KEYWORDS & !(red::DOUBLE_LINE | red::IN_KEYWORDS);
            if applied && (!file.is_empty() || check & OTHER != 0) {
                // The accepted keywords without those from the files
                let mut without = WordSet::new();
                if !file.is_empty() {
                    redundant |= red::IN_KEYWORDS;
                    resolve_plus_minus(&mut without, &kv, None);
                    for minus in file.iter().filter_map(|k| k.strip_prefix('-')) {
                        without.remove(minus);
                    }
                    kv.extend(file.iter().map(|k| k.to_string()));
                }
                let keywords: HashSet<&str> = words(v.effective_keywords()).collect();
                let mut kv_set = WordSet::new();
                if check & red::DOUBLE != 0 {
                    let double = kv.len() != kv.iter().collect::<HashSet<_>>().len();
                    let useless =
                        resolve_plus_minus(&mut kv_set, &kv, Some(&ps.accepted_keywords_set));
                    if double || useless {
                        redundant |= red::DOUBLE;
                    }
                } else {
                    resolve_plus_minus(&mut kv_set, &kv, None);
                }
                if file.is_empty() {
                    std::mem::swap(&mut without, &mut kv_set);
                }
                // First apply the original keywords such that they do not trigger any -T alarm.
                let mut stable = false;
                let arch = &ps.local_arch_set;
                for k in &without {
                    let used = apply_keyword(k, &keywords, kf, arch, &mut redundant, 0, true);
                    stable |= used != Used::Nothing;
                    kv_set.remove(k);
                }
                // Now apply the remaining keywords
                let mut max_used = Used::Nothing;
                for k in &kv_set {
                    let used =
                        apply_keyword(k, &keywords, kf, arch, &mut redundant, check, shortcut);
                    if used == Used::Nothing {
                        continue;
                    }
                    if used > max_used {
                        max_used = used;
                    }
                    if stable || originally_stable {
                        redundant |= check & red::MIXED;
                    }
                    stable = true;
                }
                if check & red::WEAKER != 0 {
                    let needed = if originally_stable {
                        Used::Nothing
                    } else if kf & key::ARCHUNSTABLE != 0 {
                        Used::Unstable
                    } else if kf & key::ALIENSTABLE != 0 {
                        Used::AlienStable
                    } else if kf & key::ALIENUNSTABLE != 0 {
                        Used::AlienUnstable
                    } else {
                        Used::Everything
                    };
                    if max_used > needed {
                        redundant |= red::WEAKER;
                    }
                }
                if stable == originally_stable {
                    redundant |= red::NO_CHANGE;
                } else {
                    kf ^= key::STABLE;
                }
            }
            v.keyflags = kf;
            v.saved_keywords[SAVEKEY_USER] = Some(kf);
            v.redundant = redundant;
        }
        applied
    }
}

/// Return true if some mask from list applied
fn check_list(
    ps: &PortageSettings,
    p: &mut Package,
    list: &MaskList,
    double: u32,
    contained: u32,
) -> bool {
    let masks = list.get(p);
    let mut applied = !masks.is_empty();
    for v in &mut p.versions {
        let mut count = masks.iter().filter(|m| !m.keywords.is_empty() && m.test(v)).count();
        for i in &v.sets_indizes {
            let masks = list.get_setname(&ps.set_names[*i]);
            applied |= !masks.is_empty();
            count += masks.iter().filter(|m| !m.keywords.is_empty()).count();
        }
        if count > 0 {
            v.redundant |= contained;
        }
        if count > 1 {
            v.redundant |= double;
        }
    }
    applied
}
