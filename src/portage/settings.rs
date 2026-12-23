//! Portage's settings, e.g. masks, categories, overlay paths

use crate::config::PORTDIR_DEFAULT;
use crate::eixrc::{EixRc, getenv};
use crate::portage::mask::{Mask, MaskType};
use crate::portage::mask_list::MaskList;
use crate::portage::overlay::{OverlayIdent, RepoList};
use crate::portage::package::Package;
use crate::portage::profile::CascadingProfile;
use crate::portage::userconfig::UserConfig;
use crate::portage::version::{
    Parsed, SAVEEFFECTIVE_PROFILE, SAVEEFFECTIVE_USERPROFILE, SAVEKEY_ACCEPT, SAVEKEY_ARCH,
    SAVEMASK_FILE, SAVEMASK_PROFILE, mask,
};
use crate::tk::files::{is_file, normalize_path, pushback_files_recurse, pushback_lines};
use crate::tk::fmt::tr;
use crate::tk::parseerror::ParseError;
use crate::tk::strutil::{
    WordSet, atos, fnmatch, join, resolve_plus_minus, split, split_escaped, unescape_string, words,
};
use crate::tk::varsreader::{
    ALLOW_SOURCE, APPEND_VALUES, PORTAGE_ESCAPES, PORTAGE_SECTIONS, RECURSE, SUBST_VARS, Vars,
    VarsReader,
};
use crate::{die, say_error};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

/// Keys that should accumulate their content rather than replace
const ACCUMULATING: &[&str] =
    &["USE", "USE_EXPAND*", "CONFIG_*", "FEATURES", "ACCEPT_KEYWORDS"];

/// Environment variables which should take effect before reading profiles
const ENV_EARLY: [&str; 4] =
    ["PORTAGE_PROFILE", "PORTAGE_REPOSITORIES", "PORTDIR", "PORTDIR_OVERLAY"];

/// Environment variables which should add/override all other settings
const ENV_LATE: [&str; 8] = [
    "USE",
    "USE_EXPAND",
    "USE_EXPAND_HIDDEN",
    "CONFIG_PROTECT",
    "CONFIG_PROTECT_MASK",
    "FEATURES",
    "ARCH",
    "ACCEPT_KEYWORDS",
];

/// Indices of package sets
#[derive(Clone, Default)]
struct SetsList {
    system: bool,
    sets: Vec<usize>,
}

impl SetsList {
    /// Return true if something has changed
    fn add(&mut self, l: &SetsList) -> bool {
        let old = (self.system, self.sets.len());
        self.system |= l.system;
        for s in &l.sets {
            if !self.sets.contains(s) {
                self.sets.push(*s);
            }
        }
        old != (self.system, self.sets.len())
    }
}

pub struct PortageSettings {
    pub vars: Vars,
    pub parse_error: ParseError,
    pub accepted_keywords: Vec<String>,
    pub accepted_keywords_set: WordSet,
    /// ARCH for checks of package.accept_keywords
    pub local_arch_set: WordSet,
    auto_arch_set: WordSet,
    /// ARCH with ~ prepended to each keyword
    pub raised_arch: String,
    package_sets: MaskList,
    parent_sets: Vec<SetsList>,
    children_sets: Vec<SetsList>,
    /// Whether to upgrade to the highest slot, and the names of files with exceptions
    upgrade_policy: (bool, Vec<String>),
    upgrade_exceptions: OnceCell<MaskList>,
    expand_vars: OnceCell<HashMap<String, String>>,
    world_sets: Option<Vec<String>>,
    world_setslist: SetsList,
    /// The cascading profile, excluding local settings
    profile: CascadingProfile,
    recurse_sets: bool,
    make_globals: String,
    portage_repos_conf: String,
    pub eprefixconf: String,
    eprefix: String,
    eprefixportdir: String,
    eprefixoverlays: String,
    pub eprefixaccessoverlays: String,
    pub user_config: Option<UserConfig>,
    pub repos: RepoList,
    pub set_names: Vec<String>,
}

impl PortageSettings {
    pub fn new(
        rc: &EixRc,
        parse_error: ParseError,
        getlocal: bool,
        init_world: bool,
        print_profile_paths: bool,
    ) -> Self {
        let highest = rc.get_bool("UPGRADE_TO_HIGHEST_SLOT");
        let exceptions =
            rc.get(if highest { "SLOT_UPGRADE_FORBID" } else { "SLOT_UPGRADE_ALLOW" });
        let mut ps = PortageSettings {
            vars: Vars::from([("ARCH".to_string(), rc.get("DEFAULT_ARCH"))]),
            parse_error,
            accepted_keywords: Vec::new(),
            accepted_keywords_set: WordSet::new(),
            local_arch_set: WordSet::new(),
            auto_arch_set: WordSet::new(),
            raised_arch: String::new(),
            package_sets: MaskList::default(),
            parent_sets: Vec::new(),
            children_sets: Vec::new(),
            upgrade_policy: (highest, split_escaped(&exceptions)),
            upgrade_exceptions: OnceCell::new(),
            expand_vars: OnceCell::new(),
            world_sets: None,
            world_setslist: SetsList::default(),
            profile: CascadingProfile::new(init_world),
            recurse_sets: rc.get_bool("RECURSIVE_SETS"),
            make_globals: rc.get("MAKE_GLOBALS"),
            portage_repos_conf: rc.get("PORTAGE_REPOS_CONF"),
            eprefixconf: rc.eprefixconf.clone(),
            eprefix: rc.get("EPREFIX"),
            eprefixportdir: rc.get("EPREFIX_PORTDIR"),
            eprefixoverlays: rc.get("EPREFIX_OVERLAYS"),
            eprefixaccessoverlays: rc.get("EPREFIX_ACCESS_OVERLAYS"),
            user_config: None,
            repos: RepoList::default(),
            set_names: Vec::new(),
        };
        let source_prefix = rc.get("EPREFIX_SOURCE");
        ps.read_make_globals(&source_prefix);
        ps.read_make_conf_early(&source_prefix);
        for var in ENV_EARLY {
            ps.override_by(var, getenv(var));
        }
        ps.read_repos_conf(&source_prefix);

        let mut profile = CascadingProfile::new(init_world);
        if print_profile_paths {
            let mut append = rc.get("PRINT_APPEND");
            unescape_string(&mut append);
            profile.print_append = Some(append);
        }
        if rc.get_bool(if init_world { "SAVE_WORLD" } else { "CURRENT_WORLD" }) {
            let world = rc.get("EIX_WORLD");
            profile.use_world =
                profile.world.add_file(&world, MaskType::InWorld, false, false, &parse_error);
            ps.read_world_sets(&rc.get("EIX_WORLD_SETS"));
        }
        let portdir = ps.get("PORTDIR").to_string();
        profile.add_file(format!("{portdir}profiles/package.mask"), 0, false);
        profile.add_file(format!("{portdir}profiles/package.unmask"), 0, false);
        profile.add_profiles(&mut ps, None);
        if print_profile_paths {
            return ps;
        }
        profile.read_make_defaults(&mut ps);
        profile.read_files(&mut ps);
        let mut local_profile = getlocal.then(|| profile.clone());
        ps.add_overlay_profiles(&mut profile);
        if let Some(local) = &mut local_profile {
            let dir = format!("{}/etc/portage/profile", ps.eprefixconf);
            local.add_profiles(&mut ps, Some(&dir));
            ps.add_overlay_profiles(local);
            local.read_make_defaults(&mut ps);
            if !local.read_files(&mut ps) {
                // It does not differ; we do not need it
                local_profile = None;
            }
        } else {
            profile.read_make_defaults(&mut ps);
        }
        profile.read_files(&mut ps);
        ps.read_make_conf_late(&source_prefix);
        for var in ENV_LATE {
            ps.override_by(var, getenv(var));
        }
        ps.calc_keywords(rc.get_bool_text("ACCEPT_KEYWORDS_AS_ARCH", &["full"]));

        profile.finalize(&ps.raised_arch, &parse_error);
        ps.profile = profile;
        if getlocal {
            if let Some(local) = &mut local_profile {
                local.finalize(&ps.raised_arch, &parse_error);
            }
            ps.user_config = Some(UserConfig::new(&ps, local_profile));
        }
        let dirs = split_escaped(&rc.get("EIX_LOCAL_SETS"));
        ps.read_local_sets(&ps.expand_sets_dirs(dirs));
        ps
    }

    /// Expand relative pathnames and the magic "*" of EIX_LOCAL_SETS
    fn expand_sets_dirs(&self, dirs: Vec<String>) -> Vec<String> {
        let mut ret = Vec::new();
        for dir in dirs {
            if let Some(append) = dir.strip_prefix('*') {
                let paths = self.repos.iter().skip(1).filter_map(|r| r.path.as_ref());
                // The original inserts each path before the previous one.
                ret.extend(paths.rev().map(|p| format!("{p}{append}")));
            } else if dir.starts_with('/') {
                ret.push(dir);
            } else {
                ret.push(self.get("PORTDIR").to_string() + &dir);
            }
        }
        ret
    }

    fn calc_keywords(&mut self, as_arch: i32) {
        let mut arch_set = WordSet::new();
        let mut accepted = split(self.vars.entry("ARCH".to_string()).or_default());
        resolve_plus_minus(&mut arch_set, &accepted, None);
        accepted.extend(split(self.vars.entry("ACCEPT_KEYWORDS".to_string()).or_default()));
        self.accepted_keywords_set = arch_set.clone();
        resolve_plus_minus(&mut self.accepted_keywords_set, &accepted, None);
        self.accepted_keywords = self.accepted_keywords_set.iter().cloned().collect();
        let raised = arch_set.iter().filter(|a| !a.starts_with(['-', '~']));
        self.raised_arch = join(raised.map(|a| format!("~{a}")), " ");
        self.local_arch_set.clone_from(&arch_set);
        if as_arch != 0 {
            let plain = |k: &String| k.strip_prefix(['-', '~']).unwrap_or(k).to_string();
            self.local_arch_set = self.accepted_keywords_set.iter().map(plain).collect();
        }
        self.auto_arch_set = if as_arch < 0 { self.local_arch_set.clone() } else { arch_set };
    }

    pub fn get(&self, var: &str) -> &str {
        self.vars.get(var).map_or("", String::as_str)
    }

    fn override_by(&mut self, var: &str, value: Option<String>) {
        let Some(value) = value else {
            return;
        };
        let v = self.vars.entry(var.to_string()).or_default();
        if v.is_empty() || !ACCUMULATING.iter().any(|a| fnmatch(a, var)) {
            *v = value;
        } else {
            v.push('\n');
            v.push_str(&value);
        }
    }

    pub fn read_config(&mut self, name: &str, prefix: &str) {
        self.vars.insert("EPREFIX".to_string(), self.eprefix.clone());
        let flags = SUBST_VARS | APPEND_VALUES | ALLOW_SOURCE | PORTAGE_ESCAPES | RECURSE;
        let mut reader = VarsReader::new(flags);
        reader.incremental_keys = ACCUMULATING;
        reader.vars = std::mem::take(&mut self.vars);
        reader.source_prefix = prefix.to_string();
        if let Err(e) = reader.read(name, true) {
            say_error!("%s", e);
        }
        self.vars = reader.vars;
    }

    fn read_make_conf(&mut self, prefix: &str) {
        for name in ["/etc/make.conf", "/etc/portage/make.conf"] {
            self.read_config(&format!("{}{name}", self.eprefixconf), prefix);
        }
    }

    fn read_make_conf_early(&mut self, prefix: &str) {
        let old = self.vars.clone();
        self.read_make_conf(prefix);
        let mut make_conf = std::mem::replace(&mut self.vars, old);
        self.vars.insert("EPREFIX".to_string(), self.eprefix.clone());
        for var in ENV_EARLY {
            self.override_by(var, make_conf.remove(var));
        }
    }

    fn read_make_conf_late(&mut self, prefix: &str) {
        let profile = self.vars.remove("USE");
        self.read_make_conf(prefix);
        let make_conf = self.vars.get("USE").cloned();
        if let Some(u) = &make_conf {
            self.vars.insert("USE.make_conf".to_string(), u.clone());
        }
        if let Some(profile) = profile {
            let both = make_conf.map_or(profile.clone(), |m| format!("{profile}\n{m}"));
            self.vars.insert("USE".to_string(), both);
            self.vars.insert("USE.profile".to_string(), profile);
        }
    }

    fn read_make_globals(&mut self, prefix: &str) {
        let name = if is_file(&self.make_globals) {
            self.make_globals.clone()
        } else {
            format!("{}/etc/make.globals", self.eprefixconf)
        };
        self.read_config(&name, prefix);
    }

    fn read_repos_conf(&mut self, prefix: &str) {
        let mut conf = VarsReader::new(SUBST_VARS | PORTAGE_SECTIONS | RECURSE);
        conf.source_prefix = prefix.to_string();
        let repositories = self.vars.entry("PORTAGE_REPOSITORIES".to_string()).or_default();
        let have_repos = if !repositories.is_empty() {
            conf.readmem(repositories.as_bytes()).is_ok()
        } else {
            let user = format!("{}/etc/portage/repos.conf", self.eprefixconf);
            let mut ok = false;
            for file in [&self.portage_repos_conf, &user] {
                match conf.read(file, true) {
                    Ok(()) => ok = true,
                    Err(e) => say_error!(tr("error: %s"), e),
                }
            }
            ok
        };
        let conf = if have_repos { conf.vars } else { Vars::new() };
        let priority = |label: &str| conf.get(label).map(|p| atos(p));
        let mut main_repo = None;
        let mut main_priority = -1000;
        let mut portdir = self.get("PORTDIR").to_string();
        if portdir.is_empty() && have_repos {
            main_repo = conf.get("main-repo");
            let section = main_repo.map_or(String::new(), |r| format!(":{r}"));
            main_priority = priority(&format!("priority{section}")).unwrap_or(main_priority);
            if let Some(p) = conf.get(&format!("location{section}")) {
                portdir.clone_from(p);
            }
        }
        if portdir.is_empty() {
            portdir = PORTDIR_DEFAULT.to_string();
        }
        portdir = normalize_path(&(self.eprefixportdir.clone() + &portdir), true, true);
        self.vars.insert("PORTDIR".to_string(), portdir.clone());
        self.add_repo(&portdir, false, main_repo.map(String::as_str), main_priority);
        // Normalize overlays and erase duplicates
        self.add_repos(&split_escaped(self.get("PORTDIR_OVERLAY")), true);
        for (key, path) in &conf {
            if let Some(label) = key.strip_prefix("location:")
                && label != main_repo.map_or("", String::as_str)
            {
                let priority = priority(&format!("priority:{label}")).unwrap_or(0);
                self.add_repo(path, true, Some(label), priority);
            }
        }
        self.repos.sort();
        let overlays = join(self.repos.iter().skip(1).map(OverlayIdent::path), "\n");
        self.vars.insert("PORTDIR_OVERLAY".to_string(), overlays);
    }

    pub fn resolve_overlay_name(&self, path: &str, resolve: bool) -> String {
        if resolve {
            normalize_path(&(self.eprefixoverlays.clone() + path), true, false)
        } else {
            normalize_path(path, false, false)
        }
    }

    fn add_repo(
        &mut self,
        path: &str,
        resolve: bool,
        label: Option<&str>,
        priority: i64,
    ) {
        self.repos.add(OverlayIdent {
            path: Some(self.resolve_overlay_name(path, resolve)),
            label: label.map(str::to_string),
            priority,
        });
    }

    pub fn add_repos(&mut self, paths: &[String], resolve: bool) {
        for path in paths {
            self.add_repo(path, resolve, None, 0);
        }
    }

    fn read_world_sets(&mut self, file: &str) {
        let mut lines = Vec::new();
        if pushback_lines(file, &mut lines, false, false, 0).is_ok() {
            let sets = lines.iter().map(|l| l.strip_prefix('@').unwrap_or(l).to_string());
            self.world_sets = Some(sets.filter(|s| !s.is_empty()).collect());
        }
    }

    /// Set the world sets unless they are already known
    pub fn store_world_sets(&mut self, sets: &[String]) {
        if self.world_sets.is_none() {
            self.world_sets = Some(sets.iter().filter(|s| !s.is_empty()).cloned().collect());
            self.update_world_setslist();
        }
    }

    pub fn world_sets(&self) -> &[String] {
        self.world_sets.as_deref().unwrap_or_default()
    }

    /// The list for the set with this name
    fn setslist(&self, name: &str, recurse: bool) -> SetsList {
        if name == "system" {
            return SetsList { system: true, sets: Vec::new() };
        }
        let mut list = SetsList::default();
        if let Some(i) = self.set_names.iter().position(|s| s == name) {
            list.sets.push(i);
            if recurse {
                list.add(&self.children_sets[i]);
            }
        }
        list
    }

    fn update_world_setslist(&mut self) {
        let mut list = SetsList::default();
        for name in self.world_sets() {
            list.add(&self.setslist(name, self.recurse_sets));
        }
        self.world_setslist = list;
    }

    pub fn finalize(&self, p: &mut Package) {
        let world = &self.world_setslist;
        for v in &mut p.versions {
            if (world.system && v.maskflags & mask::SYSTEM != 0)
                || v.sets_indizes.iter().any(|i| world.sets.contains(i))
            {
                v.maskflags |= mask::WORLD_SETS;
            }
        }
        p.finalize_masks();
    }

    pub fn get_setnames(&self, p: &Package, also_nonlocal: bool) -> WordSet {
        let sets = p.versions.iter().flat_map(|v| &v.sets_indizes);
        let mut names: WordSet = sets.map(|i| self.set_names[*i].clone()).collect();
        if also_nonlocal {
            if p.is_system() {
                names.insert("system".to_string());
            }
            if p.is_profile() {
                names.insert("profile".to_string());
            }
        }
        names
    }

    fn read_local_sets(&mut self, dirs: &[String]) {
        // We ignore these sets, as they are filled differently:
        let mut known: HashSet<String> = ["system", "world"].map(String::from).into();
        let mut files = Vec::new();
        for dir in dirs {
            let mut names = Vec::new();
            // Nonexistent directories are ignored.
            let _ = pushback_files_recurse(dir, "", 0, &mut names, false);
            for name in names {
                if known.insert(name.clone()) {
                    files.push(format!("{}/{name}", dir.strip_suffix('/').unwrap_or(dir)));
                    self.set_names.push(name);
                }
            }
        }
        let mut child_names = Vec::new();
        for (i, file) in files.iter().enumerate() {
            child_names.push(self.grab_setmasks(file, i));
        }
        if self.recurse_sets {
            self.children_sets = vec![SetsList::default(); files.len()];
            self.parent_sets.clone_from(&self.children_sets);
            for (i, names) in child_names.iter().enumerate() {
                for name in names {
                    // As in the original, the children which are already known are added.
                    let list = self.setslist(name, true);
                    self.children_sets[i].add(&list);
                }
            }
            self.calc_parent_sets();
        }
        self.update_world_setslist();
    }

    fn calc_parent_sets(&mut self) {
        let mut changed = true;
        while changed {
            changed = false;
            for i in 0..self.children_sets.len() {
                for c in self.children_sets[i].sets.clone() {
                    self.parent_sets[c].add(&SetsList { system: false, sets: vec![i] });
                    let children = self.children_sets[c].clone();
                    if self.children_sets[i].add(&children) {
                        changed = true;
                        break;
                    }
                }
            }
        }
    }

    /// Read the masks of a set and return the names of the contained sets
    fn grab_setmasks(&mut self, file: &str, set: usize) -> Vec<String> {
        let mut contained = Vec::new();
        let mut lines = Vec::new();
        // An unreadable set is empty.
        let _ = pushback_lines(file, &mut lines, false, true, 0);
        for (i, line) in lines.iter().enumerate().filter(|l| !l.1.is_empty()) {
            let mut m = Mask::new(MaskType::None);
            m.set = set;
            let mut err = String::new();
            let r = m.parse(line, &mut err, 1, None);
            if r != Parsed::Ok {
                self.parse_error.output(file, i + 1, line, &err);
            }
            if r != Parsed::Error {
                if m.is_set() {
                    contained.push(m.name);
                } else {
                    self.package_sets.add(m);
                }
            }
        }
        contained
    }

    pub fn calc_local_sets(&self, p: &mut Package) {
        self.package_sets.apply_items(p, |v, m| {
            if !v.sets_indizes.contains(&m.set) {
                v.sets_indizes.push(m.set);
            }
        });
        if self.recurse_sets {
            for v in &mut p.versions {
                for i in v.sets_indizes.clone() {
                    for parent in &self.parent_sets[i].sets {
                        if !v.sets_indizes.contains(parent) {
                            v.sets_indizes.push(*parent);
                        }
                    }
                }
            }
        }
    }

    pub fn calc_allow_upgrade_slots(&self, p: &Package) -> bool {
        let (policy, files) = &self.upgrade_policy;
        let exceptions = self.upgrade_exceptions.get_or_init(|| {
            let mut list = MaskList::default();
            for file in files {
                list.add_file(file, MaskType::None, true, false, &self.parse_error);
            }
            list
        });
        *policy != exceptions.match_name(p)
    }

    /// The categories from /etc/portage/categories and the repositories, possibly with duplicates
    pub fn categories(&self) -> Vec<String> {
        let mut ret = Vec::new();
        let mut add = |file: String, warn: bool| {
            let mut lines = Vec::new();
            if let Err(e) = pushback_lines(&file, &mut lines, false, true, 0)
                && warn
            {
                say_error!("%s", e);
            }
            for (i, line) in lines.iter().enumerate() {
                // Remove trailing and leading /, see https://github.com/vaeth/eix/issues/8
                let s = line.trim_matches('/');
                let ok = |c: char| c.is_ascii_alphanumeric() || "+-_./,;!?*".contains(c);
                if s.chars().all(ok) {
                    ret.extend((!s.is_empty()).then(|| s.to_string()));
                } else {
                    self.parse_error.output(&file, i + 1, s, &tr("bad category name"));
                }
            }
        };
        add(format!("{}/etc/portage/categories", self.eprefixconf), false);
        for (i, repo) in self.repos.iter().enumerate() {
            if let Some(path) = &repo.path {
                let prefix = &self.eprefixaccessoverlays;
                add(format!("{prefix}{path}/profiles/categories"), i == 0);
            }
        }
        ret
    }

    fn add_overlay_profiles(&self, p: &mut CascadingProfile) {
        for (i, repo) in self.repos.iter().enumerate().skip(1) {
            if let Some(path) = &repo.path {
                let path = format!("{}{path}/profiles", self.eprefixaccessoverlays);
                p.add_file(format!("{path}/package.mask"), i, true);
                p.add_file(format!("{path}/package.unmask"), i, true);
                p.add_file(format!("{path}/make.defaults"), i, false);
            }
        }
    }

    /// Set stability according to arch or ACCEPT_KEYWORDS
    pub fn set_keyflags(&self, p: &mut Package, use_accepted_keywords: bool) {
        let (index, accepted) = if use_accepted_keywords {
            (SAVEKEY_ACCEPT, &self.accepted_keywords_set)
        } else {
            (SAVEKEY_ARCH, &self.auto_arch_set)
        };
        if p.restore_keyflags(index) {
            return;
        }
        self.effective_keywords_profile(p);
        for v in &mut p.versions {
            v.keyflags = v.get_keyflags(accepted);
            v.saved_keywords[index] = Some(v.keyflags);
        }
    }

    pub fn effective_keywords_profile(&self, p: &mut Package) {
        if !p.restore_accepted_effective(SAVEEFFECTIVE_PROFILE) {
            self.profile.apply_keywords(p, self);
            p.save_accepted_effective(SAVEEFFECTIVE_PROFILE);
        }
    }

    pub fn effective_keywords_userprofile(&self, p: &mut Package) {
        if !p.restore_accepted_effective(SAVEEFFECTIVE_USERPROFILE) {
            match self.user_config.as_ref().and_then(|u| u.profile.as_ref()) {
                Some(profile) => profile.apply_keywords(p, self),
                None => self.effective_keywords_profile(p),
            }
            p.save_accepted_effective(SAVEEFFECTIVE_USERPROFILE);
        }
    }

    pub fn set_masks(&self, p: &mut Package, filemask_is_profile: bool) {
        if filemask_is_profile {
            if !p.restore_maskflags(SAVEMASK_FILE) {
                die!(tr("internal error: Tried to restore nonlocal mask without saving"));
            }
        } else if !p.restore_maskflags(SAVEMASK_PROFILE) {
            self.profile.apply_masks(p, self);
            p.save_maskflags(SAVEMASK_PROFILE);
        }
    }

    /// Split a useflag into a USE_EXPAND variable and its value
    pub fn use_expand<'a>(&self, flag: &'a str) -> Option<(&str, &'a str)> {
        let vars = self.expand_vars.get_or_init(|| {
            let mut set = WordSet::new();
            resolve_plus_minus(&mut set, words(self.get("USE_EXPAND")), None);
            set.into_iter().map(|v| (v.to_ascii_lowercase(), v)).collect()
        });
        flag.match_indices('_')
            .take_while(|(i, _)| *i != 0 && i + 1 < flag.len())
            .find_map(|(i, _)| Some((vars.get(&flag[..i])?.as_str(), &flag[i + 1..])))
    }
}
