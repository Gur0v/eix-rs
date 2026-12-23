//! Cache methods parse and ebuild: read or execute the ebuilds unless another cache is current

use super::ebuild::{Ebuild, ebuild_vars, execute};
use super::metadata::Metadata;
use super::reader::Reader;
use super::{Category, Env, Repo, set_version_info};
use crate::eixrc::EixRc;
use crate::f;
use crate::portage::package::Package;
use crate::tk::files::{get_mtime, scandir};
use crate::tk::fmt::tr;
use crate::tk::md5::verify_md5sum;
use crate::tk::regex::Regex;
use crate::tk::strutil::{explode_atom, join, split_at, words};
use crate::tk::varsreader::{ONLY_KEYWORDS_SLOT, SUBST_VARS, VarsReader};

pub struct ParseCache {
    parse: bool,
    /// Do not substitute variables when parsing
    nosubst: bool,
    /// Name of the method to execute ebuilds, if this is allowed
    ebuild: Option<&'static str>,
    /// Execute ebuild.sh directly instead of calling ebuild
    ebuild_sh: bool,
    portage3_0_24: bool,
    /// Caches which are preferred if they are current
    further: Vec<Metadata>,
    dir: String,
    packages: Vec<String>,
}

fn selector(name: &str) -> bool {
    !name.starts_with('.') && name != "CVS"
}

/// The position of the .ebuild suffix
fn ebuild_pos(env: &Env, file: &str) -> Option<usize> {
    if file.len() <= ".ebuild".len() {
        return None;
    }
    if let Some(name) = file.strip_suffix(".ebuild") {
        return Some(name.len());
    }
    let regex = env.eapi_suffix.get_or_init(|| {
        let eapi = env.rc.get("EAPI_REGEX");
        (!eapi.is_empty()).then(|| Regex::new(&format!("\\.ebuild-({eapi})$"), 0))
    });
    regex.as_ref()?.find(file).map(|(start, _)| start)
}

impl ParseCache {
    pub fn new(name: &str, rc: &EixRc) -> Option<Self> {
        let names = split_at(name, true, "#", true);
        let (methods, further) = names.split_first()?;
        let (mut parse, mut nosubst, mut ebuild) = (false, false, None);
        for method in split_at(methods, false, "|", true) {
            match method.as_str() {
                "parse" | "parse*" => (parse, nosubst) = (true, method.ends_with('*')),
                "ebuild" | "ebuild*" => ebuild = Some(method.ends_with('*')),
                _ => return None,
            }
        }
        if !parse && ebuild.is_none() {
            return None;
        }
        let portage3_0_24 = rc.get_bool("EBUILD_PORTAGE3_0_24");
        Some(ParseCache {
            parse,
            nosubst,
            ebuild: ebuild.map(|sh| match (sh, portage3_0_24) {
                (true, true) => "ebuild*3.0.24",
                (true, false) => "ebuild*legacy",
                (false, true) => "ebuild-3.0.24",
                (false, false) => "ebuild-legacy",
            }),
            ebuild_sh: ebuild.is_some_and(|sh| sh || portage3_0_24),
            portage3_0_24,
            further: further.iter().map(|n| Metadata::new(n)).collect::<Option<_>>()?,
            dir: String::new(),
            packages: Vec::new(),
        })
    }

    fn parse_name(&self) -> &'static str {
        if self.nosubst { "parse*" } else { "parse" }
    }

    pub fn name(&self) -> String {
        let methods = self.parse.then(|| self.parse_name()).into_iter().chain(self.ebuild);
        let further = self.further.iter().map(|f| f.name.clone());
        join(std::iter::once(join(methods, "|")).chain(further), "#")
    }

    pub fn prepare_category(&mut self, repo: &Repo, category: &str) -> bool {
        for f in &mut self.further {
            f.prepare_category(repo, category);
        }
        self.dir = format!("{}{}/{category}", repo.port_prefix(), repo.path);
        let packages = scandir(&self.dir, true, selector);
        let ok = packages.is_some();
        self.packages = packages.unwrap_or_default();
        ok
    }

    pub fn read_category(&mut self, env: &Env, repo: &Repo, category: &str, cat: &mut Category) {
        for name in std::mem::take(&mut self.packages) {
            let dir = format!("{}/{name}", self.dir);
            let Some(files) = scandir(&dir, true, selector) else {
                continue;
            };
            let old = cat.remove(&name);
            let mut have_info = old.is_some();
            let mut pkg = old.unwrap_or_else(|| Package::new(category, &name));
            for file in files {
                self.read_ebuild(env, repo, &dir, &file, &mut pkg, &mut have_info);
            }
            if have_info {
                cat.insert(name, pkg);
            }
        }
    }

    /// have_info tells whether the data which is not specific to a version is known
    fn read_ebuild(
        &mut self,
        env: &Env,
        repo: &Repo,
        dir: &str,
        file: &str,
        pkg: &mut Package,
        have_info: &mut bool,
    ) {
        let Some(pos) = ebuild_pos(env, file) else {
            return;
        };
        let Some((_, version)) = explode_atom(&file[..pos]) else {
            env.error(&f!(tr("cannot split filename of ebuild %s/%s"), dir, file));
            return;
        };
        let Some(v) = env.version(version, repo) else {
            return;
        };
        let i = pkg.add_version_start(v);
        let read_info = !*have_info || pkg.is_latest(i);
        let path = format!("{dir}/{file}");
        let mut ebuild_time = None;
        let name = pkg.name.clone();
        let current = self.further.iter_mut().find_map(|cache| {
            if let Some(md5sum) = cache.md5sum(&name, version) {
                return verify_md5sum(&path, md5sum).then_some(cache);
            }
            let time = cache.mtime(&name, version)?;
            let ebuild_time = ebuild_time.get_or_insert_with(|| get_mtime(&path));
            ebuild_time.is_none_or(|t| time >= t).then_some(cache)
        });
        if let Some(cache) = current {
            verbose(env, pkg, i, &cache.name);
            cache.version_info(env, &name, version, &mut pkg.versions[i]);
            if read_info {
                cache.package_info(env, &name, version, pkg);
                *have_info = true;
            }
        } else {
            *have_info |= self.parse_or_execute(env, repo, dir, &path, pkg, i, read_info);
        }
        pkg.add_version_finalize(i);
    }

    /// Return true if the data which is not specific to a version was parsed.
    /// As in the original, data which comes only from an executed ebuild does not count.
    #[allow(clippy::too_many_arguments)]
    fn parse_or_execute(
        &self,
        env: &Env,
        repo: &Repo,
        dir: &str,
        path: &str,
        pkg: &mut Package,
        i: usize,
        read_info: bool,
    ) -> bool {
        let mut ok = self.parse;
        if ok || self.ebuild_sh {
            let mut flags = if read_info { 0 } else { ONLY_KEYWORDS_SLOT };
            if !self.nosubst {
                flags |= SUBST_VARS;
            }
            let mut ebuild = VarsReader::new(flags);
            if !self.nosubst {
                ebuild.vars = ebuild_vars(env, repo, pkg, &pkg.versions[i], dir, path);
            }
            if let Err(e) = ebuild.read(path, false) {
                env.error(&f!(tr("cannot properly parse %s: %s"), path, e));
            }
            if ok {
                ok = self.set_parsed(&ebuild, pkg, i, read_info);
            }
            pkg.versions[i].eapi = ebuild.get("EAPI").cloned().unwrap_or_else(|| "0".to_string());
        }
        verbose(env, pkg, i, if ok { self.parse_name() } else { self.ebuild.unwrap_or_default() });
        if !ok {
            let version = &pkg.versions[i];
            let ebuild = Ebuild { path, dir, eapi: &version.eapi, pkg, version };
            if let Some(file) = execute(env, repo, self.ebuild_sh, &ebuild) {
                let mut reader = Reader::new(!self.portage3_0_24);
                reader.version_info(env, &file.path, &mut pkg.versions[i]);
                reader.package_info(env, &file.path, pkg);
            } else {
                env.error(&f!(tr("cannot properly execute %s"), path));
            }
        }
        self.parse && read_info
    }

    /// Return false if the ebuild should better be executed (and if this is allowed).
    fn set_parsed(&self, ebuild: &VarsReader, pkg: &mut Package, i: usize, info: bool) -> bool {
        let get = |name| ebuild.get(name).map(|s| join(words(s), " ")).unwrap_or_default();
        set_version_info(&mut pkg.versions[i], |name| match name {
            // The original has this bug.
            "BDEPEND" => get("IDEPEND"),
            "IDEPEND" => String::new(),
            _ => get(name),
        });
        let mut needed = vec!["KEYWORDS", "SLOT", "IUSE"];
        if info {
            pkg.homepage = get("HOMEPAGE");
            pkg.licenses = get("LICENSE");
            pkg.desc = get("DESCRIPTION");
            needed.extend(["HOMEPAGE", "LICENSE", "DESCRIPTION"]);
        }
        let uncertain = |name: &&str| {
            ebuild.get(name).is_none_or(|s| s.contains('`') || s.contains("$("))
        };
        self.ebuild.is_none() || !(get("SLOT").is_empty() || needed.iter().any(uncertain))
    }
}

fn verbose(env: &Env, pkg: &Package, i: usize, method: &str) {
    if env.verbose {
        env.error(&format!("{}-{}: {method}", pkg.full_name(), pkg.versions[i].full()));
    }
}
