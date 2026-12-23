//! Reading of single cache files

use super::{Env, set_version_info};
use crate::f;
use crate::portage::package::Package;
use crate::portage::version::Version;
use crate::tk::files::{errstr, read_text};
use crate::tk::fmt::tr;
use crate::tk::strutil::atos;
use std::collections::HashMap;
use std::io;

/// The variables corresponding to the lines of "flat" files
const FLAT: [&str; 16] = [
    "DEPEND",
    "RDEPEND",
    "SLOT",
    "SRC_URI",
    "RESTRICT",
    "HOMEPAGE",
    "LICENSE",
    "DESCRIPTION",
    "KEYWORDS",
    "IDEPEND",
    "IUSE",
    "REQUIRED_USE",
    "PDEPEND",
    "BDEPEND",
    "EAPI",
    "PROPERTIES",
];

type Vars = HashMap<String, String>;

/// Reads files consisting of VARIABLE=value lines or of a line for each variable of FLAT
#[derive(Default)]
pub struct Reader {
    pub flat: bool,
    /// The last file with its content or the error message
    last: Option<(String, Result<Vars, String>)>,
}

fn cannot_read(file: &str, e: &str) -> String {
    f!(tr("cannot read cache file %s: %s"), file, e)
}

fn read_assign(file: &str) -> Result<Vars, String> {
    let text = read_text(file).map_err(|e| cannot_read(file, &errstr(&e)))?;
    let vars = text.split('\n').filter_map(|l| l.split_once('='));
    Ok(vars.map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

impl Reader {
    pub fn new(flat: bool) -> Self {
        Reader { flat, last: None }
    }

    fn assign(&mut self, file: &str) -> &Result<Vars, String> {
        if self.last.as_ref().is_none_or(|l| l.0 != file) {
            self.last = Some((file.to_string(), read_assign(file)));
        }
        &self.last.as_ref().unwrap().1
    }

    /// Read a "flat" file, complaining if it has less than the given number of lines
    fn flat(env: &Env, file: &str, lines: usize) -> Vars {
        let (text, error) = match read_text(file) {
            Ok(text) => (text, errstr(&io::Error::from_raw_os_error(0))),
            Err(e) => {
                env.error(&f!(tr("cannot open %s: %s"), file, errstr(&e)));
                (String::new(), errstr(&e))
            }
        };
        if text.split('\n').count() < lines {
            env.error(&cannot_read(file, &error));
        }
        let vars = FLAT.into_iter().zip(text.split('\n'));
        vars.map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// Call the function with the variables, unless the file is unreadable
    fn with_vars(&mut self, env: &Env, file: &str, lines: usize, f: impl FnOnce(&Vars)) {
        if self.flat {
            return f(&Self::flat(env, file, lines));
        }
        match self.assign(file) {
            Ok(vars) => f(vars),
            Err(e) => env.error(e),
        }
    }

    pub fn md5sum(&mut self, file: &str) -> Option<&str> {
        if self.flat {
            return None;
        }
        self.assign(file).as_ref().ok()?.get("_md5_").map(String::as_str)
    }

    pub fn mtime(&mut self, file: &str) -> Option<i64> {
        if self.flat {
            return None;
        }
        self.assign(file).as_ref().ok()?.get("_mtime_").map(|t| atos(t)).filter(|t| *t != 0)
    }

    pub fn version_info(&mut self, env: &Env, file: &str, version: &mut Version) {
        self.with_vars(env, file, 8, |vars| {
            set_version_info(version, |k| vars.get(k).cloned().unwrap_or_default());
        });
    }

    /// Read the data which is not specific to a version
    pub fn package_info(&mut self, env: &Env, file: &str, pkg: &mut Package) {
        let flat = self.flat;
        self.with_vars(env, file, 5, |vars| {
            // Lines missing in a flat file do not erase the data of a previous overlay.
            let set = |k, field: &mut String| match vars.get(k) {
                Some(v) => field.clone_from(v),
                None if flat => {}
                None => field.clear(),
            };
            set("HOMEPAGE", &mut pkg.homepage);
            set("LICENSE", &mut pkg.licenses);
            set("DESCRIPTION", &mut pkg.desc);
        });
    }
}
