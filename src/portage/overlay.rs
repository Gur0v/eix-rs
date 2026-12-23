use crate::tk::files::{filename_starts_with, normalize_path, pushback_lines, same_filenames};
use crate::tk::varsreader::{PORTAGE_SECTIONS, RECURSE, SUBST_VARS, VarsReader};
use std::ops::{Deref, DerefMut};

#[derive(Clone, Default)]
pub struct OverlayIdent {
    pub path: Option<String>,
    pub label: Option<String>,
    pub priority: i64,
}

/// Read the label of the repository at path
pub fn read_label(path: &str) -> String {
    let mut conf = VarsReader::new(SUBST_VARS | PORTAGE_SECTIONS | RECURSE);
    if conf.read(&format!("{path}/metadata/layout.conf"), true).is_ok()
        && let Some(name) = conf.get("repo-name")
        && !name.is_empty()
    {
        return name.clone();
    }
    let mut lines = Vec::new();
    // An unreadable file means that there is no label.
    let _ = pushback_lines(&format!("{path}/profiles/repo_name"), &mut lines, false, false, 0);
    lines.into_iter().next().unwrap_or_default()
}

impl OverlayIdent {
    pub fn new(path: &str, label: &str) -> Self {
        OverlayIdent {
            path: Some(path.to_string()),
            label: Some(label.to_string()),
            ..Default::default()
        }
    }

    pub fn path(&self) -> &str {
        self.path.as_deref().unwrap_or_default()
    }

    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or_default()
    }

    /// Make sure that the label is known, possibly reading it (from another path)
    pub fn read_label(&mut self, path: Option<&str>) {
        if self.label.is_none() {
            let path = path.or(self.path.as_deref());
            self.label = Some(path.map(read_label).unwrap_or_default());
        }
    }

    pub fn human_readable(&self) -> String {
        match self.label() {
            "" => self.path().to_string(),
            label => format!("\"{label}\" {}", self.path()),
        }
    }

    pub fn name(&self) -> &str {
        if self.label().is_empty() { self.path() } else { self.label() }
    }
}

/// The repositories; the first one is the main repository
#[derive(Clone, Default)]
pub struct RepoList(Vec<OverlayIdent>);

impl Deref for RepoList {
    type Target = Vec<OverlayIdent>;
    fn deref(&self) -> &Vec<OverlayIdent> {
        &self.0
    }
}

impl DerefMut for RepoList {
    fn deref_mut(&mut self) -> &mut Vec<OverlayIdent> {
        &mut self.0
    }
}

impl RepoList {
    pub fn get_path(&mut self, label: &str) -> Option<String> {
        for r in self.0.iter_mut().filter(|r| r.path.is_some()) {
            r.read_label(None);
            if r.label() == label {
                return r.path.clone();
            }
        }
        None
    }

    /// With parent_ok find the longest path which is a parent of search.
    pub fn find_filename(&self, search: &str, parent_ok: bool) -> Option<usize> {
        let s = normalize_path(search, true, parent_ok);
        let known = |i: &usize| self.0[*i].path.is_some();
        let mut all = (0..self.0.len()).filter(known);
        if parent_ok {
            all.filter(|i| filename_starts_with(self.0[*i].path(), &s, false))
                .max_by_key(|i| self.0[*i].path().len())
        } else {
            all.find(|i| same_filenames(self.0[*i].path(), &s, false, false))
        }
    }

    pub fn set_priority(&mut self, overlay: &mut OverlayIdent) {
        let by_label = overlay.label.as_ref().and_then(|l| self.get_path(l));
        let Some(path) = by_label.or_else(|| overlay.path.clone()) else {
            return;
        };
        if let Some(i) = self.find_filename(&path, false) {
            overlay.priority = self.0[i].priority;
        }
    }

    /// Add the overlay unless its path is already in the list
    pub fn add(&mut self, s: OverlayIdent) {
        if let Some(i) = self.find_filename(s.path(), false) {
            let r = &mut self.0[i];
            r.priority = s.priority;
            r.label = r.label.take().or(s.label);
            return;
        }
        self.0.push(s);
    }

    /// Sort everything except for the first by priority, label, and path
    pub fn sort(&mut self) {
        if let Some(rest) = self.0.get_mut(1..) {
            rest.sort_by(|a, b| {
                (a.priority, a.label(), a.path()).cmp(&(b.priority, b.label(), b.path()))
            });
        }
    }
}
