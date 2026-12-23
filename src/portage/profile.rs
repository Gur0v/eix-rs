//! Cascading profiles as pointed to by /etc/make.profile

use crate::portage::mask::MaskType;
use crate::portage::mask_list::{MaskList, PreList};
use crate::portage::package::Package;
use crate::portage::settings::PortageSettings;
use crate::portage::version::mask;
use crate::say_error;
use crate::tk::files::{is_dir, normalize_path, pushback_files, pushback_lines};
use crate::tk::fmt::{out, tr};
use crate::tk::parseerror::ParseError;
use std::collections::HashSet;

#[derive(Clone)]
struct ProfileFile {
    name: String,
    repo: usize,
    /// Restrict the masks to the repository
    only_repo: bool,
}

#[derive(Clone, Default)]
pub struct CascadingProfile {
    /// If set, print the profile paths, each with this string appended
    pub print_append: Option<String>,
    pub use_world: bool,
    init_world: bool,
    pub world: MaskList,
    files: Vec<ProfileFile>,
    system: MaskList,
    profile: MaskList,
    masks: MaskList,
    unmasks: MaskList,
    keywords: MaskList,
    accept_keywords: MaskList,
    pre_system: PreList,
    pre_profile: PreList,
    pre_masks: PreList,
    pre_unmasks: PreList,
    pre_keywords: PreList,
    pre_accept_keywords: PreList,
}

impl CascadingProfile {
    pub fn new(init_world: bool) -> Self {
        CascadingProfile { init_world, ..Default::default() }
    }

    pub fn add_file(&mut self, name: String, repo: usize, only_repo: bool) {
        self.files.push(ProfileFile { name, repo, only_repo });
    }

    /// Add all files from the profile and its parents
    fn add_profile(
        &mut self,
        ps: &mut PortageSettings,
        profile: &str,
        sourced: &mut HashSet<String>,
    ) -> bool {
        let truename = normalize_path(profile, true, true);
        if let Some(append) = &self.print_append
            && is_dir(&truename)
        {
            out(&truename);
            out(if append.is_empty() { "\0" } else { append });
        }
        if truename.is_empty() {
            return false;
        }
        if !sourced.insert(truename.clone()) {
            say_error!(tr("Recursion in cascading profile"));
            return false;
        }
        let file = format!("{truename}parent");
        let mut parents = Vec::new();
        // A missing file means that there is no parent.
        let _ = pushback_lines(&file, &mut parents, false, false, 0);
        for parent in parents {
            let path = if parent.starts_with('/') {
                parent
            } else if let Some((repo, subpath)) = parent.split_once(':') {
                let path = if repo.is_empty() {
                    ps.repos.find_filename(&truename, true).and_then(|i| ps.repos[i].path.clone())
                } else {
                    ps.repos.get_path(repo)
                };
                let Some(path) = path else {
                    say_error!(tr("warning: ignoring parent %s of file %s"), parent, file);
                    continue;
                };
                format!("{path}/profiles/{subpath}")
            } else {
                format!("{truename}{parent}")
            };
            self.add_profile(ps, &path, sourced);
        }
        sourced.remove(&truename);
        let files = pushback_files(&truename, &["parent", "..", "."], 3, true, true);
        let ret = files.is_some();
        for f in files.unwrap_or_default() {
            self.add_file(f, 0, false);
        }
        ret
    }

    /// Add all files of the given or default profile
    pub fn add_profiles(&mut self, ps: &mut PortageSettings, dir: Option<&str>) {
        let sourced = &mut HashSet::new();
        if let Some(dir) = dir {
            self.add_profile(ps, dir, sourced);
            return;
        }
        // This is a known variable even if it is unset.
        let profile = ps.vars.entry("PORTAGE_PROFILE".to_string()).or_default().clone();
        if !profile.is_empty() && self.add_profile(ps, &profile, sourced) {
            return;
        }
        for link in ["/etc/make.profile", "/etc/portage/make.profile"] {
            let path = format!("{}{link}", ps.eprefixconf);
            if self.add_profile(ps, &path, sourced) {
                return;
            }
        }
    }

    pub fn read_make_defaults(&self, ps: &mut PortageSettings) {
        for f in self.files.iter().filter(|f| f.name.ends_with("/make.defaults")) {
            ps.read_config(&f.name, "");
        }
    }

    /// Read all mask/system files which have been added and clear the list of files.
    /// Return true if at least one file changed data.
    pub fn read_files(&mut self, ps: &mut PortageSettings) -> bool {
        let mut changed = false;
        for file in std::mem::take(&mut self.files) {
            let Some((_, base)) = file.name.rsplit_once('/') else {
                continue;
            };
            let base = base.strip_suffix(".d").unwrap_or(base);
            let (keep_comments, pre) = match base {
                "packages" => (false, None),
                "package.mask" => (true, Some(&mut self.pre_masks)),
                "package.unmask" => (false, Some(&mut self.pre_unmasks)),
                "package.keywords" => (false, Some(&mut self.pre_keywords)),
                "package.accept_keywords" => (false, Some(&mut self.pre_accept_keywords)),
                _ => continue,
            };
            let overlay = &mut ps.repos[file.repo];
            overlay.read_label(None);
            let repo = Some(overlay.label()).filter(|l| file.only_repo && !l.is_empty());
            let mut lines = Vec::new();
            // Nonexistent files are just treated as empty.
            let _ = pushback_lines(&file.name, &mut lines, true, true, -(keep_comments as i32));
            changed |= match pre {
                Some(pre) => {
                    let only_add = base == "package.accept_keywords";
                    pre.handle_file(&lines, &file.name, repo, only_add, keep_comments)
                }
                None => self.read_packages(&lines, &file.name, repo),
            };
        }
        changed
    }

    fn read_packages(&mut self, lines: &[String], name: &str, repo: Option<&str>) -> bool {
        let file_system = self.pre_system.push_name(name, repo);
        let file_profile = self.pre_profile.push_name(name, repo);
        let mut changed = false;
        for (i, line) in lines.iter().enumerate().filter(|l| !l.1.is_empty()) {
            // lines beginning with '*' are system-packages
            changed |= match line.strip_prefix('-') {
                Some("*") => self.pre_system.remove_all() || self.pre_profile.remove_all(),
                Some(rest) if rest.starts_with('*') => self.pre_system.remove_line(rest),
                Some(rest) => self.pre_profile.remove_line(rest),
                None if line.starts_with('*') => {
                    self.pre_system.add_line(line, file_system, i + 1)
                }
                None => self.pre_profile.add_line(line, file_profile, i + 1),
            };
        }
        changed
    }

    /// Fill the MaskLists. All files must have been read when this is called.
    pub fn finalize(&mut self, raised_arch: &str, parse_error: &ParseError) {
        for (pre, list, kind) in [
            (&mut self.pre_system, &mut self.system, MaskType::InSystem),
            (&mut self.pre_profile, &mut self.profile, MaskType::InProfile),
            (&mut self.pre_masks, &mut self.masks, MaskType::Mask),
            (&mut self.pre_unmasks, &mut self.unmasks, MaskType::Unmask),
        ] {
            pre.initialize(list, kind, parse_error, |_, _| ());
        }
        self.pre_keywords.initialize(
            &mut self.keywords,
            MaskType::None,
            parse_error,
            |m, args| m.keywords = args.join(" "),
        );
        self.pre_accept_keywords.initialize_keywords(
            &mut self.accept_keywords,
            raised_arch,
            parse_error,
        );
    }

    pub fn apply_masks(&self, p: &mut Package, ps: &PortageSettings) {
        let keep = if self.init_world || self.use_world { 0 } else { mask::WORLD };
        p.versions.iter_mut().for_each(|v| v.maskflags &= keep);
        let world = self.use_world.then_some(&self.world);
        let lists = [&self.profile, &self.system, &self.masks, &self.unmasks];
        for list in lists.into_iter().chain(world) {
            list.apply_masks(p, 0);
        }
        // Now we must also apply the set-items of the above lists:
        for v in &mut p.versions {
            for i in v.sets_indizes.clone() {
                for list in lists.into_iter().chain(world) {
                    list.apply_set_masks(v, &ps.set_names[i]);
                }
            }
        }
        ps.finalize(p);
    }

    pub fn apply_keywords(&self, p: &mut Package, ps: &PortageSettings) {
        p.versions.iter_mut().for_each(|v| v.reset_accepted_effective());
        if self.keywords.is_empty() && self.accept_keywords.is_empty() {
            return;
        }
        self.keywords.apply_items(p, |v, m| v.modify_effective_keywords(&m.keywords));
        self.accept_keywords.apply_items(p, |v, m| v.add_accepted_keywords(&m.keywords));
        for v in &mut p.versions {
            for i in v.sets_indizes.clone() {
                let name = &ps.set_names[i];
                for m in self.keywords.get_setname(name) {
                    v.modify_effective_keywords(&m.keywords);
                }
                for m in self.accept_keywords.get_setname(name) {
                    v.add_accepted_keywords(&m.keywords);
                }
            }
        }
    }
}
