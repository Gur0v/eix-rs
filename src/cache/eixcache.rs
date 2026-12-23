//! Cache method eix: read (an overlay of) another database

use super::{Cache, Env, Method};
use crate::config::EIX_CACHEFILE;
use crate::db::{Attribute, Database, DbHeader, OVTEST_ALL, OVTEST_LABEL, PackageReader};
use crate::f;
use crate::portage::package::{Package, PackageTree};
use crate::portage::version::Version;
use crate::tk::files::errstr;
use crate::tk::fmt::tr;
use crate::tk::strutil::split_at;

pub struct EixCache {
    pub name: String,
    file: String,
    /// Label, path, or number of the overlay; "~" means the same label or path; "*" means all
    overlay: String,
    /// The number of this overlay in the file
    overlay_key: usize,
    add_categories: bool,
    /// The data was already read (or failed to be read) together with that of another cache.
    slave: bool,
    error: String,
}

impl EixCache {
    pub fn new(name: &str) -> Option<Self> {
        let mut args = split_at(name, true, ":", false);
        if args.len() > 3 || !args.first()?.to_ascii_lowercase().contains("eix") {
            return None;
        }
        args.resize(3, String::new());
        let [name, file, overlay] = args.try_into().unwrap();
        let add_categories = name.contains('*');
        let mut name = if add_categories { "eix*" } else { "eix" }.to_string();
        if !file.is_empty() {
            name = format!("{name} {file}");
        }
        if !overlay.is_empty() {
            name = format!("{name} [{overlay}]");
        }
        Some(EixCache {
            name,
            file,
            overlay,
            overlay_key: 0,
            add_categories,
            slave: false,
            error: String::new(),
        })
    }
}

impl Cache {
    fn eix(&mut self) -> &mut EixCache {
        match &mut self.method {
            Method::Eix(e) => e,
            _ => unreachable!("only called for method eix"),
        }
    }

    /// The database if this has method eix
    fn eix_file(&self) -> Option<String> {
        let Method::Eix(e) = &self.method else {
            return None;
        };
        let file = if e.file.is_empty() { EIX_CACHEFILE } else { &e.file };
        Some(self.repo.cache_prefix().to_string() + file)
    }

    fn find_overlay(&mut self, header: &DbHeader, file: &str, env: &Env) -> Result<(), String> {
        let overlay = self.eix().overlay.clone();
        let find = |name: &str, mode| {
            header.find_overlay(name, Some(env.ps.get("PORTDIR")), 0, mode)
        };
        self.eix().overlay_key = match overlay.as_str() {
            "" | "*" => return Ok(()),
            "~" => {
                let (label, path) = (&self.repo.label, &self.repo.path);
                (!label.is_empty())
                    .then(|| find(label, OVTEST_LABEL))
                    .flatten()
                    .or_else(|| find(path, OVTEST_LABEL))
                    .ok_or_else(|| {
                        let msg = tr("cache file %s does not contain overlay \"%s\" [%s]");
                        f!(msg, file, label, path)
                    })?
            }
            name => find(name, OVTEST_ALL)
                .ok_or_else(|| f!(tr("cache file %s does not contain overlay %s"), file, name))?,
        };
        Ok(())
    }

    /// Add those versions of p which are in the overlay
    fn add_eix_package(&mut self, p: &Package, tree: &mut PackageTree) {
        let key = self.repo.key;
        let e = self.eix();
        if !e.error.is_empty() {
            return;
        }
        let category = match tree.0.get_mut(&p.category) {
            Some(c) => c,
            None if e.add_categories => tree.0.entry(p.category.clone()).or_default(),
            None => return,
        };
        let wanted = |v: &&Version| e.overlay == "*" || v.overlay_key == e.overlay_key;
        let mut versions = p.versions.iter().filter(wanted).peekable();
        if versions.peek().is_none() {
            return;
        }
        let pkg = category.entry(p.name.clone());
        let pkg = pkg.or_insert_with(|| Package::new(&p.category, &p.name));
        for old in versions {
            let mut v = Version::default();
            v.ext = old.ext.clone();
            v.overlay_key = key;
            v.full_keywords = old.full_keywords.clone();
            v.iuse = old.iuse.clone();
            v.required_use = old.required_use.clone();
            if super::add_version(pkg, v) {
                pkg.homepage = p.homepage.clone();
                pkg.licenses = p.licenses.clone();
                pkg.desc = p.desc.clone();
            }
        }
        pkg.iuse.insert_set(&p.iuse);
    }
}

/// Read the data for caches[i] and simultaneously for all caches using the same file.
pub fn read(caches: &mut [Cache], i: usize, env: &Env, tree: &mut PackageTree) -> bool {
    let this = caches[i].eix();
    if this.slave {
        if !this.error.is_empty() {
            env.error(&this.error);
        }
        return this.error.is_empty();
    }
    let file = caches[i].eix_file();
    let group: Vec<_> = (0..caches.len()).filter(|j| caches[*j].eix_file() == file).collect();
    for j in &group {
        let e = caches[*j].eix();
        e.slave |= *j != i;
        e.error.clear();
    }
    match read_group(caches, i, &group, &file.unwrap_or_default(), env, tree) {
        Ok(ok) => ok,
        Err(msg) => {
            for j in group {
                let e = caches[j].eix();
                if e.error.is_empty() {
                    e.error.clone_from(&msg);
                }
            }
            // The original really outputs this twice.
            env.error(&caches[i].eix().error);
            env.error(&caches[i].eix().error);
            false
        }
    }
}

fn read_group(
    caches: &mut [Cache],
    i: usize,
    group: &[usize],
    file: &str,
    env: &Env,
    tree: &mut PackageTree,
) -> Result<bool, String> {
    let mut db = Database::open(file)
        .map_err(|e| f!(tr("cannot read cache file %s: %s"), file, errstr(&e)))?;
    let error = |e: String| f!(tr("error in file %s: %s"), file, e);
    let header = db.read_header(0).map_err(error)?;
    let mut success = false;
    for j in group {
        match caches[*j].find_overlay(&header, file, env) {
            Ok(()) => success = true,
            Err(e) => {
                if *j == i {
                    env.error(&e);
                }
                caches[*j].eix().error = e;
            }
        }
    }
    if !success {
        return Ok(false);
    }
    let mut reader = PackageReader::new(&mut db, &header, None);
    while reader.next().map_err(error)? {
        let pkg = reader.read(Attribute::All).map_err(error)?;
        for j in group {
            caches[*j].add_eix_package(pkg, tree);
        }
    }
    Ok(true)
}
