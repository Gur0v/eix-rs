//! The cache methods: various ways to read the packages of a repository

mod ebuild;
mod eixcache;
mod metadata;
mod parse;
mod reader;
mod sqlite;

use crate::eixrc::EixRc;
use crate::portage::package::{Package, PackageTree};
use crate::portage::settings::PortageSettings;
use crate::portage::version::{
    IUseSet, Parsed, USE_DEPEND, USE_REQUIRED_USE, USE_SRC_URI, Version, calc_properties,
    calc_restrict,
};
use crate::say_error;
use crate::tk::files::same_filenames;
use crate::tk::percent::PercentStatus;
use crate::tk::regex::Regex;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;

pub type Category = BTreeMap<String, Package>;

/// What the cache methods need for reading
pub struct Env<'a> {
    pub rc: &'a EixRc,
    pub ps: &'a PortageSettings,
    pub verbose: bool,
    pub status: RefCell<PercentStatus>,
    /// PORTAGE_BIN_PATH and PORTAGE_PYM_PATH, if portage could be asked for them
    portage_paths: OnceCell<Option<[String; 2]>>,
    /// Matches the end of ebuild names with an eapi in the suffix (GLEP 55)
    eapi_suffix: OnceCell<Option<Regex>>,
}

impl<'a> Env<'a> {
    pub fn new(rc: &'a EixRc, ps: &'a PortageSettings, verbose: bool) -> Self {
        Env {
            rc,
            ps,
            verbose,
            status: RefCell::default(),
            portage_paths: OnceCell::new(),
            eapi_suffix: OnceCell::new(),
        }
    }

    fn error(&self, msg: &str) {
        let mut status = self.status.borrow_mut();
        status.interprint_start();
        say_error!("%s", msg);
        status.interprint_end();
    }

    /// Create a version, reporting errors
    fn version(&self, version: &str, repo: &Repo) -> Option<Version> {
        let mut v = Version::default();
        let mut err = String::new();
        let r = v.basic.parse(version, 1, &mut err);
        if r != Parsed::Ok {
            self.error(&err);
        }
        v.overlay_key = repo.key;
        (r != Parsed::Error).then_some(v)
    }
}

/// The repository which is read
#[derive(Default)]
pub struct Repo {
    pub path: String,
    pub label: String,
    /// Number of the overlay in the database
    pub key: usize,
    /// Prefix for paths of cache files
    cache_prefix: Option<String>,
    /// Prefix for paths of the repository
    port_prefix: Option<String>,
}

impl Repo {
    fn cache_prefix(&self) -> &str {
        self.cache_prefix.as_deref().unwrap_or_default()
    }

    fn port_prefix(&self) -> &str {
        self.port_prefix.as_deref().unwrap_or_default()
    }
}

enum Method {
    Sqlite { add_categories: bool },
    Parse(parse::ParseCache),
    Eix(eixcache::EixCache),
    Metadata(metadata::Metadata),
}

impl Method {
    fn new(name: &str, rc: &EixRc) -> Option<Method> {
        if let "sqlite" | "sqlite*" = name {
            return Some(Method::Sqlite { add_categories: name.ends_with('*') });
        }
        parse::ParseCache::new(&(name.to_string() + &rc.get("CACHE_METHOD_PARSE")), rc)
            .map(Method::Parse)
            .or_else(|| eixcache::EixCache::new(name).map(Method::Eix))
            .or_else(|| metadata::Metadata::new(name).map(Method::Metadata))
    }
}

pub struct Cache {
    pub repo: Repo,
    method: Method,
}

impl Cache {
    /// The name of the method for output
    pub fn method_name(&self) -> String {
        match &self.method {
            Method::Sqlite { add_categories: false } => "sqlite".to_string(),
            Method::Sqlite { add_categories: true } => "sqlite*".to_string(),
            Method::Parse(p) => p.name(),
            Method::Eix(e) => e.name.clone(),
            Method::Metadata(m) => m.name.clone(),
        }
    }

    fn prefix(&self) -> Option<&str> {
        let port = match &self.method {
            Method::Parse(_) => true,
            Method::Metadata(m) => m.in_repo(),
            _ => false,
        };
        if port { self.repo.port_prefix.as_deref() } else { self.repo.cache_prefix.as_deref() }
    }

    pub fn prefixed_path(&self) -> String {
        self.prefix().unwrap_or_default().to_string() + &self.repo.path
    }

    pub fn human_readable_path(&self) -> String {
        match self.prefix() {
            Some(prefix) => format!("{} in {prefix}", self.repo.path),
            None => self.repo.path.clone(),
        }
    }

    /// Can only all categories be read at once?
    pub fn reads_all_categories(&self) -> bool {
        matches!(self.method, Method::Sqlite { .. } | Method::Eix(_))
    }

    /// Return false if a trivial check shows that the category is empty.
    pub fn prepare_category(&mut self, category: &str) -> bool {
        match &mut self.method {
            Method::Parse(p) => p.prepare_category(&self.repo, category),
            Method::Metadata(m) => m.prepare_category(&self.repo, category),
            _ => false,
        }
    }

    /// Read the category for which prepare_category() was called
    pub fn read_category(&mut self, env: &Env, name: &str, category: &mut Category) {
        match &mut self.method {
            Method::Parse(p) => p.read_category(env, &self.repo, name, category),
            Method::Metadata(m) => m.read_category(env, &self.repo, name, category),
            _ => {}
        }
    }
}

/// Read all categories of caches[i]; return false if this was incomplete.
pub fn read_all_categories(
    caches: &mut [Cache],
    i: usize,
    env: &Env,
    tree: &mut PackageTree,
) -> bool {
    match &caches[i].method {
        Method::Sqlite { add_categories } => {
            sqlite::read(env, &caches[i].repo, *add_categories, tree)
        }
        Method::Eix(_) => eixcache::read(caches, i, env, tree),
        _ => true,
    }
}

/// Add a repository unless it is already there.
/// The last matching (directory pattern, method) pair overrides the method.
pub fn add_cache(
    caches: &mut Vec<Cache>,
    rc: &EixRc,
    path: &str,
    port_prefix: Option<String>,
    method: String,
    overrides: &[(String, String)],
) -> Result<(), String> {
    if caches.iter().any(|c| same_filenames(path, &c.repo.path, false, false)) {
        return Ok(());
    }
    let name = overrides.iter().rfind(|o| same_filenames(&o.0, path, true, false));
    let name = name.map_or(&method, |o| &o.1);
    let Some(method) = Method::new(name, rc) else {
        let msg = crate::tk::fmt::tr("unknown cache %s for directory %s");
        return Err(crate::f!(msg, name, path));
    };
    let repo = Repo {
        path: path.to_string(),
        cache_prefix: rc.get_nonempty("EPREFIX_PORTAGE_CACHE"),
        port_prefix,
        ..Default::default()
    };
    caches.push(Cache { repo, method });
    Ok(())
}

/// Fill in the data of a version, getting the content of each variable.
fn set_version_info(v: &mut Version, mut get: impl FnMut(&'static str) -> String) {
    v.eapi = get("EAPI");
    v.set_slotname(&get("SLOT"));
    v.full_keywords = get("KEYWORDS");
    v.restrict = calc_restrict(&get("RESTRICT"));
    v.properties = calc_properties(&get("PROPERTIES"));
    v.iuse = IUseSet::default();
    v.iuse.insert(&get("IUSE"));
    if USE_REQUIRED_USE.load(Relaxed) {
        v.required_use = get("REQUIRED_USE");
    }
    if USE_DEPEND.load(Relaxed) {
        let depend = ["DEPEND", "RDEPEND", "PDEPEND", "BDEPEND", "IDEPEND"].map(&mut get);
        v.depend.set(depend, false);
    }
    if USE_SRC_URI.load(Relaxed) {
        v.src_uri = get("SRC_URI");
    }
}

/// Add the version; return true if it is the latest.
fn add_version(pkg: &mut Package, version: Version) -> bool {
    let i = pkg.add_version_start(version);
    pkg.add_version_finalize(i);
    pkg.is_latest(i)
}
