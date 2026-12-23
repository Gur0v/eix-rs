//! The program eix-update: create the database

use crate::cache::{Cache, Env, add_cache, read_all_categories};
use crate::config::EIX_CACHEFILE;
use crate::db::{Database, DbHeader, serialize};
use crate::drop_permissions::drop_permissions;
use crate::eix::{init_db_flags, redirect_stdout_to_null};
use crate::eixrc::EixRc;
use crate::portage::overlay::OverlayIdent;
use crate::portage::package::PackageTree;
use crate::portage::settings::PortageSettings;
use crate::portage::version::SAVEMASK_FILE;
use crate::tk::args::{Kind::*, opt, read_args};
use crate::tk::files::{is_virtual, same_filenames};
use crate::tk::fmt::{tr, trn, trnp, trp};
use crate::tk::parseerror::ParseError;
use crate::tk::percent::PercentStatus;
use crate::tk::statusline::Statusline;
use crate::tk::strutil::{escape_string, fnmatch, join, split_escaped, words};
use crate::{die, f, say, say_error};
use std::cell::{Cell, RefCell};
use std::io::{IsTerminal, Write};

/// A path or pattern of a repository
struct Pathname {
    name: String,
    /// Does name have to be resolved?
    resolve: bool,
}

impl Pathname {
    fn new(name: impl Into<String>, resolve: bool) -> Self {
        Pathname { name: name.into(), resolve }
    }

    fn matches(&self, s: &str) -> bool {
        if self.resolve { fnmatch(&self.name, s) } else { self.name == s }
    }

    fn resolved(&self, ps: &PortageSettings) -> String {
        ps.resolve_overlay_name(&self.name, self.resolve)
    }
}

/// Paths together with a method or label
type Pairs = Vec<(Pathname, String)>;

fn pairs(rc: &EixRc, var: &str, msg: &str) -> Pairs {
    let words = split_escaped(&rc.get(var));
    if !words.len().is_multiple_of(2) {
        die!(tr(msg), var);
    }
    words.chunks(2).map(|p| (Pathname::new(&p[0], true), p[1].clone())).collect()
}

fn override_list(rc: &EixRc, var: &str) -> Pairs {
    pairs(rc, var, "%s must be a list of the form DIRECTORY METHOD")
}

fn pathnames(names: Vec<String>) -> impl Iterator<Item = Pathname> {
    names.into_iter().map(|n| Pathname::new(n, true))
}

/// The paths and labels of the virtual overlays in the database
fn virtuals(cachefile: &str, eprefix_virtual: &str) -> Vec<(String, String)> {
    let Ok(mut db) = Database::open(cachefile) else {
        say!(tr("KEEP_VIRTUALS is ignored: there is no previous %s"), cachefile);
        return Vec::new();
    };
    say!(tr("Adding virtual overlays from %s..."), cachefile);
    let Ok(header) = db.read_header(0) else {
        let msg = "warning: KEEP_VIRTUALS ignored because database format has changed";
        say_error!("%s", tr(msg));
        return Vec::new();
    };
    let overlays = header.overlays.iter();
    let paths = overlays.map(|o| (format!("{eprefix_virtual}{}", o.path()), o.label().to_string()));
    paths.filter(|(path, _)| is_virtual(path)).collect()
}

fn contains(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|p| same_filenames(p, path, true, false))
}

/// Calculate and export the new PORTDIR_OVERLAY
fn export_portdir_overlay(ps: &mut PortageSettings, add: &[String], excluded: &[String]) {
    let old = split_escaped(ps.get("PORTDIR_OVERLAY"));
    let mut overlays = old.clone();
    for path in add {
        if !overlays.iter().any(|o| same_filenames(o, path, false, true)) {
            overlays.push(path.clone());
        }
    }
    overlays.retain(|o| !contains(excluded, o));
    if overlays != old {
        let value = join(overlays, " ");
        // SAFETY: we are single-threaded.
        unsafe { std::env::set_var("PORTDIR_OVERLAY", &value) };
        ps.vars.insert("PORTDIR_OVERLAY".to_string(), value);
    }
}

pub fn run(args: &[String], program: &str) -> i32 {
    let rc = EixRc::new("UPDATE_");
    if !drop_permissions(&rc) {
        return 1;
    }
    init_db_flags(&rc);
    let cachefile = rc.get("EIX_CACHEFILE");
    let is_tty = std::io::stdout().is_terminal();
    let term = rc.get("TERM");
    let known_term = |var| words(&rc.get(var)).any(|t| term.starts_with(t));
    let default = |no, force, default: bool| {
        Cell::new(!rc.get_bool(no) && (rc.get_bool(force) || default))
    };
    let percentage = default("NOPERCENTAGE", "FORCE_PERCENTAGE", is_tty);
    let status =
        default("NOSTATUSLINE", "FORCE_STATUSLINE", is_tty && known_term("TERM_STATUSLINE"));
    let verbose = Cell::new(rc.get_bool("UPDATE_VERBOSE"));
    let [quiet, dump, dump_defaults, known_vars, help, version] =
        [const { Cell::new(false) }; 6];
    let (print, output) = (RefCell::new(None), RefCell::new(None));
    let [exclude_args, add_args] = [const { RefCell::new(Vec::new()) }; 2];
    let [method_args, repo_args] = [const { RefCell::new(Vec::new()) }; 2];
    let params = read_args(
        args,
        &[
            opt("quiet", 'q' as i32, Flip(&quiet)),
            opt("dump", 260, True(&dump)),
            opt("dump-defaults", 261, True(&dump_defaults)),
            opt("print", 263, Str(&print)),
            opt("known-vars", 262, True(&known_vars)),
            opt("help", 'h' as i32, True(&help)),
            opt("version", 'V' as i32, True(&version)),
            opt("nostatus", 'H' as i32, False(&status)),
            opt("nocolor", 'n' as i32, False(&percentage)),
            opt("force-color", 'F' as i32, True(&percentage)),
            opt("force-status", 264, True(&status)),
            opt("verbose", 'v' as i32, True(&verbose)),
            opt("exclude-overlay", 'x' as i32, StrList(&exclude_args)),
            opt("add-overlay", 'a' as i32, StrList(&add_args)),
            opt("override-method", 'm' as i32, PairList(&method_args)),
            opt("repo-name", 'r' as i32, PairList(&repo_args)),
            opt("output", 'o' as i32, Str(&output)),
        ],
    );
    let print_help = || say!(tr(include_str!("help/update.txt")), program, EIX_CACHEFILE);
    if !params.is_empty() {
        print_help();
        return 1;
    }
    if let Some(var) = &*print.borrow() {
        return !rc.print_var(var) as i32;
    }
    if known_vars.get() {
        rc.known_vars();
        return 0;
    }
    if help.get() {
        print_help();
        return 0;
    }
    if version.get() {
        say!("%s", crate::VERSION);
        return 0;
    }
    if dump.get() || dump_defaults.get() {
        rc.dump_defaults(dump_defaults.get());
        return 0;
    }
    if quiet.get() && !redirect_stdout_to_null() {
        return 1;
    }
    let output = output.take();
    let mut statusline = Statusline {
        active: status.get(),
        soft: status.get() && known_term("TERM_SOFTSTATUSLINE"),
        program: program.to_string(),
        exit: rc.get("EXIT_STATUSLINE"),
        header: String::new(),
    };
    say!("%s", tr("Reading Portage settings..."));
    let mut ps = PortageSettings::new(&rc, ParseError::default(), false, true, false);

    let mut overrides = override_list(&rc, "CACHE_METHOD");
    let mut excluded: Vec<_> = pathnames(split_escaped(&rc.get("EXCLUDE_OVERLAY"))).collect();
    let mut add: Vec<_> = pathnames(split_escaped(&rc.get("ADD_OVERLAY"))).collect();
    let mut labels = Pairs::new();
    if rc.get_bool("KEEP_VIRTUALS") {
        for (path, label) in virtuals(&cachefile, &rc.get("EPREFIX_VIRTUAL")) {
            let method = format!("eix*::{}", escape_string(&path, ":"));
            overrides.push((Pathname::new(&path, false), method));
            labels.push((Pathname::new(&path, false), label));
            add.push(Pathname::new(path, false));
        }
    }
    overrides.extend(override_list(&rc, "OVERRIDE_CACHE_METHOD"));
    excluded.extend(pathnames(exclude_args.take()));
    add.extend(pathnames(add_args.take()));
    overrides.extend(method_args.take().into_iter().map(|(p, m)| (Pathname::new(p, true), m)));
    // Contrary to the other lists, the variable takes precedence over the arguments.
    labels.extend(repo_args.take().into_iter().map(|(p, l)| (Pathname::new(p, false), l)));
    let msg = "%s must be a list of the form DIR-PATTERN OVERLAY-LABEL";
    labels.extend(pairs(&rc, "REPO_NAMES", msg));

    let excluded: Vec<_> = excluded.iter().map(|p| p.resolved(&ps)).collect();
    let mut add: Vec<_> = add.iter().map(|p| p.resolved(&ps)).collect();
    add.retain(|p| !contains(&excluded, p));
    let overrides: Vec<_> = overrides.into_iter().map(|(p, m)| (p.resolved(&ps), m)).collect();
    if rc.get_bool("EXPORT_PORTDIR_OVERLAY") {
        export_portdir_overlay(&mut ps, &add, &excluded);
    }

    let mut caches = Vec::new();
    let mut add_repo = |path: &str, prefix, method| {
        if let Err(e) = add_cache(&mut caches, &rc, path, prefix, rc.get(method), &overrides) {
            say_error!("%s", e);
        }
    };
    let portdir = ps.get("PORTDIR").to_string();
    if contains(&excluded, &portdir) {
        say!(tr("Excluded PORTDIR: %s"), portdir);
    } else {
        add_repo(&portdir, None, "PORTDIR_CACHE_METHOD");
    }
    ps.add_repos(&add, false);
    for repo in ps.repos.iter().skip(1) {
        if contains(&excluded, repo.path()) {
            say!(tr("Excluded overlay %s"), repo.human_readable());
        } else {
            let prefix = rc.get_nonempty("EPREFIX_ACCESS_OVERLAYS");
            add_repo(repo.path(), prefix, "OVERLAY_CACHE_METHOD");
        }
    }

    let update = Update {
        env: Env::new(&rc, &ps, verbose.get()),
        percentage: percentage.get(),
        labels: &labels,
        excluded: &excluded,
        override_umask: output.is_none(),
        file: output.unwrap_or(cachefile),
    };
    say!(tr("Building database (%s)..."), update.file);
    if let Err(e) = update.run(caches, &mut statusline) {
        say_error!("%s", e);
        statusline.failure();
        return 1;
    }
    statusline.success();
    0
}

struct Update<'a> {
    env: Env<'a>,
    percentage: bool,
    labels: &'a Pairs,
    /// Paths and labels of excluded repositories
    excluded: &'a [String],
    file: String,
    override_umask: bool,
}

impl Update<'_> {
    fn run(&self, mut caches: Vec<Cache>, statusline: &mut Statusline) -> Result<(), String> {
        let ps = self.env.ps;
        let mut header = DbHeader { world_sets: ps.world_sets().to_vec(), ..Default::default() };
        // Unneeded caches must be removed before reading, because some read data for others.
        caches.retain_mut(|cache| {
            let path = &cache.repo.path;
            let label = self.labels.iter().rfind(|(p, _)| p.matches(path)).map(|l| l.1.clone());
            let mut overlay = OverlayIdent { path: Some(path.clone()), label, ..Default::default() };
            overlay.read_label(Some(&cache.prefixed_path()));
            let label = overlay.label().to_string();
            if self.excluded.contains(&label) {
                let msg = tr("Excluding \"%s\" %s (cache: %s)");
                say!(msg, label, cache.human_readable_path(), cache.method_name());
                return false;
            }
            cache.repo.key = header.overlays.len();
            cache.repo.label = label;
            header.overlays.push(overlay);
            true
        });

        let mut tree = PackageTree::default();
        for category in ps.categories() {
            tree.0.entry(category).or_default();
        }
        for i in 0..caches.len() {
            let cache = &caches[i];
            let (key, label) = (cache.repo.key, &cache.repo.label);
            let (path, method) = (cache.human_readable_path(), cache.method_name());
            say!(tr("[%s] \"%s\" %s (cache: %s)"), key, label, path, method);
            statusline.print(&f!(trp("Statusline eix-update", "[%s] %s"), key, label));
            self.read(&mut caches, i, &mut tree);
        }

        statusline.print(&trp("Statusline eix-update", "Analyzing"));
        say!("%s", tr("Applying masks..."));
        for p in tree.0.values_mut().flat_map(|c| c.values_mut()) {
            for v in &mut p.versions {
                v.reponame = header.overlay(v.overlay_key).label().to_string();
            }
            ps.set_masks(p, false);
            p.save_maskflags(SAVEMASK_FILE);
        }
        say!("%s", tr("Calculating hash tables..."));
        header.size = tree.0.len();
        header.prep_hashs(&tree);
        let file = &self.file;
        statusline.print(&f!(trp("Statusline eix-update", "Creating %s"), file));
        say!(tr("Writing database file %s..."), file);
        self.write(&serialize(&header, &tree))?;
        let msg = trn(
            "Database contains %s packages in %s category",
            "Database contains %s packages in %s categories",
            header.size,
        );
        say!(msg, tree.count_packages(), header.size);
        Ok(())
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        // SAFETY: umask() cannot fail.
        let old_umask = self.override_umask.then(|| unsafe { libc::umask(2) });
        let file = std::fs::File::create(&self.file);
        if let Some(mask) = old_umask {
            // SAFETY: as above
            unsafe { libc::umask(mask) };
        }
        let mut file = file.map_err(|_| {
            f!(tr("cannot open database file %s for writing (mode = 'wb')"), self.file)
        })?;
        // Without support for locking we have to write anyway.
        let _ = file.lock();
        file.write_all(data).map_err(|_| tr("error while writing to database"))
    }

    /// Read the repository of caches[i] into the tree
    fn read(&self, caches: &mut [Cache], i: usize, tree: &mut PackageTree) {
        let status = &self.env.status;
        let percent = |s: &str| trp("Percent", s);
        if caches[i].reads_all_categories() {
            *status.borrow_mut() = PercentStatus::new(&percent("     Reading Packages..."), None);
            let ok = read_all_categories(caches, i, &self.env, tree);
            status.borrow_mut().finish(&percent(if ok { "Finished" } else { "ABORTED!" }));
            return;
        }
        let total = tree.0.len();
        *status.borrow_mut() = if self.percentage {
            PercentStatus::new(&percent("     Reading category %s|%s (%s%%)"), Some(total))
        } else {
            let msg = trnp(
                "Percent",
                "     Reading %s category of packages...",
                "     Reading up to %s categories of packages...",
                total,
            );
            PercentStatus::new(&f!(msg, total), None)
        };
        let mut is_empty = true;
        for (name, category) in &mut tree.0 {
            let found = caches[i].prepare_category(name);
            if self.percentage {
                status.borrow_mut().next();
                if found {
                    status.borrow_mut().print(&f!(percent(": %s..."), name));
                }
            }
            if found {
                is_empty = false;
                caches[i].read_category(&self.env, name, category);
            }
        }
        let msg = percent(if is_empty { "EMPTY!" } else { "Finished" });
        status.borrow_mut().finish(&if self.percentage { format!(" {msg}") } else { msg });
    }
}
