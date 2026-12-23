//! Cache method metadata and its variants: caches consisting of a file for each version

use super::reader::Reader;
use super::{Category, Env, Repo, add_version};
use crate::f;
use crate::portage::package::Package;
use crate::portage::version::Version;
use crate::tk::files::scandir;
use crate::tk::fmt::tr;
use crate::tk::strutil::{explode_atom, optional_append};

#[derive(Clone, Copy, PartialEq)]
enum Location {
    /// metadata/cache
    Metadata,
    /// metadata/md5-cache
    Md5,
    /// metadata/md5-cache or, if the category is not there, metadata/cache
    Md5Or,
    /// PORTAGE_CACHE_PATH/path of the repository
    Full,
    /// PORTAGE_CACHE_PATH/label of the repository
    Repository,
}
use Location::*;

const METADATA_PATH: &str = "metadata/cache";
const METADATAMD5_PATH: &str = "metadata/md5-cache";
const PORTAGE_CACHE_PATH: &str = "var/cache/edb/dep";

pub struct Metadata {
    pub name: String,
    location: Location,
    flat: bool,
    override_path: Option<String>,
    reader: Reader,
    /// Directory of the current category and the files there
    dir: String,
    files: Vec<String>,
}

impl Metadata {
    pub fn new(name: &str) -> Option<Self> {
        let (name, path) = match name.split_once(':') {
            Some((name, path)) => (name, Some(path.to_string())),
            None => (name, None),
        };
        let star = name.contains('*');
        let name = name.to_ascii_lowercase();
        let has = |s: &str| name.contains(s);
        let (location, flat) = if has("metadata") {
            match (has("flat"), has("assign")) {
                (false, false) if has("md5") => (Md5, false),
                _ if has("md5") && path.is_some() => (Md5, false),
                (flat, _) if has("md5") => (Md5Or, flat),
                (flat, assign) => (Metadata, !(assign && !flat || star)),
            }
        } else if has("repo") && (has("flat") || has("assign")) {
            (Repository, has("flat"))
        } else if name == "flat" || has("portage-2.0") {
            (Full, true)
        } else if name == "assign" || has("backport") || has("portage-2.1") {
            (Full, false)
        } else {
            return None;
        };
        let mut name = match location {
            Metadata => "metadata-",
            Md5 => "metadata-md5",
            Md5Or => "metadata-md5-or-",
            Repository => "repo-",
            Full => "",
        }
        .to_string();
        if location != Md5 {
            name.push_str(if flat { "flat" } else { "assign" });
        }
        if let Some(path) = &path {
            name = format!("{name}:{path}");
        }
        Some(Metadata {
            name,
            location,
            flat,
            override_path: path,
            reader: Reader::new(flat),
            dir: String::new(),
            files: Vec::new(),
        })
    }

    /// Is the cache in the repository itself?
    pub fn in_repo(&self) -> bool {
        matches!(self.location, Metadata | Md5 | Md5Or)
    }

    fn scan(&mut self) -> bool {
        let files = scandir(&self.dir, true, |n| !n.starts_with('.') && n.contains('-'));
        let ok = files.is_some();
        self.files = files.unwrap_or_default();
        ok
    }

    pub fn prepare_category(&mut self, repo: &Repo, category: &str) -> bool {
        let mut dir = match &self.override_path {
            Some(path) => path.clone(),
            None if self.in_repo() => {
                let mut dir = repo.port_prefix().to_string() + &repo.path;
                optional_append(&mut dir, '/');
                dir + if self.location == Metadata { METADATA_PATH } else { METADATAMD5_PATH }
            }
            None => {
                let mut dir = repo.cache_prefix().to_string();
                optional_append(&mut dir, '/');
                dir + PORTAGE_CACHE_PATH
            }
        };
        match self.location {
            Full => dir.push_str(&repo.path),
            Repository => {
                optional_append(&mut dir, '/');
                if repo.label.is_empty() {
                    // This is how paludis resolves a missing label
                    dir.push_str("x-");
                    dir.push_str(repo.path.rsplit('/').next().unwrap_or_default());
                } else {
                    dir.push_str(&repo.label);
                }
            }
            _ => {}
        }
        optional_append(&mut dir, '/');
        self.dir = dir + category;
        let found = self.scan();
        if self.location != Md5Or {
            return found;
        }
        if self.flat {
            self.reader = Reader::new(!found);
        }
        found || {
            let mut dir = repo.port_prefix().to_string() + &repo.path;
            optional_append(&mut dir, '/');
            self.dir = format!("{dir}{METADATA_PATH}/{category}");
            self.scan()
        }
    }

    fn file(&self, name: &str, version: &str) -> String {
        format!("{}/{name}-{version}", self.dir)
    }

    pub fn md5sum(&mut self, name: &str, version: &str) -> Option<&str> {
        self.reader.md5sum(&self.file(name, version))
    }

    pub fn mtime(&mut self, name: &str, version: &str) -> Option<i64> {
        self.reader.mtime(&self.file(name, version))
    }

    pub fn version_info(&mut self, env: &Env, name: &str, version: &str, v: &mut Version) {
        self.reader.version_info(env, &self.file(name, version), v);
    }

    pub fn package_info(&mut self, env: &Env, name: &str, version: &str, pkg: &mut Package) {
        self.reader.package_info(env, &self.file(name, version), pkg);
    }

    pub fn read_category(&mut self, env: &Env, repo: &Repo, category: &str, cat: &mut Category) {
        let files = std::mem::take(&mut self.files);
        let mut files = files.iter().peekable();
        while let Some(file) = files.next() {
            let Some((name, version)) = explode_atom(file) else {
                env.error(&f!(tr("cannot split \"%s\" into package and version"), file));
                continue;
            };
            let pkg = cat.entry(name.to_string());
            let pkg = pkg.or_insert_with(|| Package::new(category, name));
            // Read all versions of the package
            let mut newest = None;
            let mut current = Some(version);
            while let Some(version) = current {
                if let Some(mut v) = env.version(version, repo) {
                    self.version_info(env, name, version, &mut v);
                    if add_version(pkg, v) {
                        newest = Some(version);
                    }
                }
                let next = files.next_if(|f| explode_atom(f).is_some_and(|(n, _)| n == name));
                current = next.and_then(|f| explode_atom(f)).map(|(_, v)| v);
            }
            if let Some(version) = newest {
                self.package_info(env, name, version, pkg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Metadata;

    #[test]
    fn names() {
        for (name, expected) in [
            ("metadata", "metadata-flat"),
            ("metadata*", "metadata-assign"),
            ("metadata-flat*", "metadata-assign"),
            ("metadata-flat-assign", "metadata-flat"),
            ("metadata-md5", "metadata-md5"),
            ("METADATA-md5-or-flat", "metadata-md5-or-flat"),
            ("metadata-md5-or-assign:/x", "metadata-md5:/x"),
            ("repo-flat", "repo-flat"),
            ("portage-2.1", "assign"),
            ("flat:/a:b", "flat:/a:b"),
        ] {
            assert_eq!(Metadata::new(name).unwrap().name, expected);
        }
        assert!(Metadata::new("repo").is_none() && Metadata::new("flatx").is_none());
    }
}
