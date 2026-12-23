//! Cache method sqlite: read the database of portage's sqlite module

use super::{Env, Repo};
use crate::portage::package::PackageTree;
use crate::tk::fmt::tr;

#[cfg(not(feature = "sqlite"))]
pub fn read(env: &Env, _: &Repo, _: bool, _: &mut PackageTree) -> bool {
    env.error(&tr(
        "cache method sqlite is not compiled in.\n\
         Recompile eix, using configure option --with-sqlite to add sqlite support",
    ));
    false
}

#[cfg(feature = "sqlite")]
pub use with_sqlite::read;

#[cfg(feature = "sqlite")]
mod with_sqlite {
    use super::*;
    use crate::cache::{add_version, set_version_info};
    use crate::f;
    use crate::portage::package::Package;
    use crate::tk::files::cstr;
    use crate::tk::strutil::explode_atom;
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::ptr::null_mut;

    type Callback =
        extern "C" fn(*mut c_void, c_int, *const *const c_char, *const *const c_char) -> c_int;

    #[link(name = "sqlite3")]
    unsafe extern "C" {
        fn sqlite3_open(file: *const c_char, db: *mut *mut c_void) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_free(p: *mut c_void);
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            callback: Callback,
            arg: *mut c_void,
            error: *mut *mut c_char,
        ) -> c_int;
    }

    /// The variables with their default column; the actual column is found by its name.
    const COLUMNS: [(&str, usize); 17] = [
        ("portage_package_key", 1),
        ("BDEPEND", 2),
        ("DEPEND", 4),
        ("DESCRIPTION", 5),
        ("EAPI", 6),
        ("HOMEPAGE", 7),
        ("IDEPEND", 8),
        ("IUSE", 10),
        ("KEYWORDS", 11),
        ("LICENSE", 12),
        ("PDEPEND", 13),
        ("PROPERTIES", 14),
        ("RDEPEND", 16),
        ("REQUIRED_USE", 17),
        ("RESTRICT", 18),
        ("SLOT", 19),
        ("SRC_URI", 20),
    ];

    struct Row {
        names: Vec<String>,
        values: Vec<String>,
    }

    impl Row {
        fn column(&self, (name, default): (&str, usize)) -> usize {
            self.names.iter().rposition(|n| n == name).unwrap_or(default)
        }

        fn get(&self, name: &str) -> String {
            let column = COLUMNS.iter().find(|c| c.0 == name).map(|c| self.column(*c));
            column.and_then(|c| self.values.get(c)).cloned().unwrap_or_default()
        }
    }

    type RowFn<'a> = &'a mut dyn FnMut(Row);

    extern "C" fn callback(
        arg: *mut c_void,
        count: c_int,
        values: *const *const c_char,
        names: *const *const c_char,
    ) -> c_int {
        let strings = |p: *const *const c_char| {
            let string = |i| {
                // SAFETY: sqlite passes arrays with count strings, some of which can be NULL.
                let s = unsafe { *p.add(i) };
                if s.is_null() {
                    return String::new();
                }
                // SAFETY: as above
                unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
            };
            (0..count as usize).map(string).collect()
        };
        // SAFETY: for_each_row() passes this pointer.
        let f = unsafe { &mut *arg.cast::<RowFn>() };
        f(Row { names: strings(names), values: strings(values) });
        0
    }

    fn for_each_row(file: &str, mut f: RowFn) -> Result<(), String> {
        let name = cstr(file);
        let mut db = null_mut();
        let mut msg = null_mut();
        // SAFETY: all pointers are valid during the calls; msg is NULL or an allocated string.
        unsafe {
            if sqlite3_open(name.as_ptr(), &mut db) != 0 {
                sqlite3_close(db);
                return Err(f!(tr("cannot open cache file %s"), file));
            }
            let sql = c"select * from portage_packages";
            let arg = (&raw mut f).cast();
            let ret = sqlite3_exec(db, sql.as_ptr(), callback, arg, &mut msg);
            sqlite3_close(db);
            if ret == 0 {
                return Ok(());
            }
            let text = if msg.is_null() {
                String::new()
            } else {
                CStr::from_ptr(msg).to_string_lossy().into_owned()
            };
            sqlite3_free(msg.cast());
            Err(f!(tr("sqlite error: %s"), text))
        }
    }

    pub fn read(env: &Env, repo: &Repo, add_categories: bool, tree: &mut PackageTree) -> bool {
        let file = format!("{}/var/cache/edb/dep{}", repo.cache_prefix(), repo.path);
        let mut failed = false;
        let result = for_each_row(&(file.trim_end_matches('/').to_string() + ".sqlite"), &mut |row| {
            if !failed && let Err(e) = add_row(env, repo, add_categories, tree, &row) {
                failed = true;
                env.error(&e);
            }
        });
        if let Err(e) = &result {
            env.error(e);
        }
        result.is_ok() && !failed
    }

    fn add_row(
        env: &Env,
        repo: &Repo,
        add_categories: bool,
        tree: &mut PackageTree,
        row: &Row,
    ) -> Result<(), String> {
        let missing = |c: &(&str, usize)| row.column(*c) >= row.values.len();
        if missing(&COLUMNS[0]) {
            return Err(tr("sqlite dataset does not contain a package name"));
        }
        let key = row.get(COLUMNS[0].0);
        if COLUMNS.iter().any(|c| c.0 != "PROPERTIES" && missing(c)) {
            return Err(f!(tr("sqlite dataset for %s is too small"), key));
        }
        let Some((category, name_version)) = key.split_once('/') else {
            return Err(f!(tr("\"%s\" not of the form package/category-version"), key));
        };
        let cat = match tree.0.get_mut(category) {
            Some(cat) => cat,
            None if add_categories => tree.0.entry(category.to_string()).or_default(),
            None => return Ok(()),
        };
        let Some((name, version)) = explode_atom(name_version) else {
            env.error(&f!(tr("cannot split \"%s\" into package and version"), name_version));
            return Ok(());
        };
        let pkg = cat.entry(name.to_string()).or_insert_with(|| Package::new(category, name));
        if let Some(mut v) = env.version(version, repo) {
            set_version_info(&mut v, |name| row.get(name));
            if add_version(pkg, v) {
                pkg.homepage = row.get("HOMEPAGE");
                pkg.licenses = row.get("LICENSE");
                pkg.desc = row.get("DESCRIPTION");
            }
        }
        Ok(())
    }
}
