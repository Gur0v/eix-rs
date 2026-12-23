//! The program eix-diff: print the differences of two databases

use crate::db::{Database, DbHeader, PackageReader};
use crate::drop_permissions::drop_permissions;
use crate::eix::{init_db_flags, open_vardb, redirect_stdout_to_null};
use crate::eixrc::EixRc;
use crate::output::parser::Node;
use crate::output::print::{Context, Entity, PrintFormat};
use crate::portage::package::Package;
use crate::portage::settings::PortageSettings;
use crate::portage::stability::SetStability;
use crate::tk::args::{Kind::*, Param, opt, read_args};
use crate::tk::color::ansi_palette;
use crate::tk::fmt::{out, tr};
use crate::tk::parseerror::ParseError;
use crate::{die, say, say_error};
use std::cell::{Cell, RefCell};
use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::io::IsTerminal;

fn open_db(file: &str, ps: &mut PortageSettings) -> (Database, DbHeader) {
    let Ok(mut db) = Database::open(file) else {
        die!(tr("cannot open database file %s for reading (mode = 'rb')"), file);
    };
    let mut header = match db.read_header(37) {
        Ok(header) => header,
        Err(e) => die!(tr("error in database file %s: %s"), file, e),
    };
    header.set_priorities(ps);
    ps.store_world_sets(&header.world_sets);
    (db, header)
}

/// One of the two databases
struct Side<'a> {
    reader: PackageReader<'a>,
    format: &'a PrintFormat<'a>,
    context: Context<'a>,
    /// The format to print packages which are only here
    nodes: Vec<Node>,
    /// Packages to be printed at the end
    delayed: Option<Vec<Package>>,
    finished: bool,
    error: Option<String>,
}

impl Side<'_> {
    fn read(&mut self) -> Option<Package> {
        if self.finished {
            return None;
        }
        match self.reader.next().and_then(|have| have.then(|| self.reader.release()).transpose()) {
            Ok(Some(mut p)) => {
                self.context.stability.set_stability(&mut p);
                return Some(p);
            }
            Ok(None) => {}
            Err(e) => self.error = Some(e),
        }
        self.finished = true;
        None
    }

    fn print(&self, mut p: Package) {
        self.format.print(&self.context, &self.nodes, Entity::Package(&mut p), false);
    }

    /// Handle a package which is only here
    fn handle(&mut self, p: Package) {
        match &mut self.delayed {
            Some(delayed) => delayed.push(p),
            None => self.print(p),
        }
    }

    fn finish(&mut self) {
        for p in self.delayed.take().unwrap_or_default() {
            self.print(p);
        }
        while let Some(p) = self.read() {
            self.print(p);
        }
    }
}

fn compare(a: &Package, b: &Package) -> Ordering {
    (&a.category, &a.name).cmp(&(&b.category, &b.name))
}

/// Call changed for the old and new package, if a package is in both databases.
fn diff(old: &mut Side, new: &mut Side, mut changed: impl FnMut(Package, Package)) {
    let mut packages = (old.read(), new.read());
    loop {
        packages = match packages {
            (Some(o), Some(n)) => match compare(&o, &n) {
                Equal => {
                    changed(o, n);
                    (old.read(), new.read())
                }
                Less => {
                    old.handle(o);
                    (old.read(), Some(n))
                }
                Greater => {
                    new.handle(n);
                    (Some(o), new.read())
                }
            },
            (o, n) => {
                o.into_iter().for_each(|o| old.handle(o));
                n.into_iter().for_each(|n| new.handle(n));
                break;
            }
        }
    }
    old.finish();
    new.finish();
}

pub fn run(args: &[String], program: &str) -> i32 {
    let rc = EixRc::new("DIFF_");
    if !drop_permissions(&rc) {
        return 1;
    }
    init_db_flags(&rc);
    let flag = |value| Cell::new(value);
    let quick = flag(rc.get_bool("QUICKMODE"));
    let care = flag(rc.get_bool("CAREMODE"));
    let deps_installed = flag(rc.get_bool("DEPS_INSTALLED"));
    let quiet = flag(rc.get_bool("QUIETMODE"));
    let is_tty = std::io::stdout().is_terminal();
    let no_color = flag(rc.get_bool("NOCOLORS") || (!rc.get_bool("FORCE_COLORS") && !is_tty));
    let [help, version, dump, dump_defaults, known_vars, ansi] = [const { Cell::new(false) }; 6];
    let print = RefCell::new(None);
    let params = read_args(
        args,
        &[
            opt("help", 'h' as i32, True(&help)),
            opt("version", 'V' as i32, True(&version)),
            opt("dump", 300, True(&dump)),
            opt("dump-defaults", 301, True(&dump_defaults)),
            opt("print", 303, Str(&print)),
            opt("known-vars", 302, True(&known_vars)),
            opt("nocolor", 'n' as i32, True(&no_color)),
            opt("force-color", 'F' as i32, False(&no_color)),
            opt("quick", 'Q' as i32, Flip(&quick)),
            opt("care", 304, True(&care)),
            // The name is from the original, although the help text claims something else.
            opt("deps_installed", 305, True(&deps_installed)),
            opt("quiet", 'q' as i32, Flip(&quiet)),
            opt("ansi", 306, True(&ansi)),
        ],
    );
    if ansi.get() {
        ansi_palette();
    }
    if let Some(var) = &*print.borrow() {
        return !rc.print_var(var) as i32;
    }
    if help.get() {
        say!(tr(include_str!("help/diff.txt")), program);
        return 0;
    }
    if version.get() {
        say!("%s", crate::VERSION);
        return 0;
    }
    if known_vars.get() {
        rc.known_vars();
        return 0;
    }
    if dump.get() || dump_defaults.get() {
        rc.dump_defaults(dump_defaults.get());
        return 0;
    }
    if quiet.get() && !redirect_stdout_to_null() {
        return 1;
    }
    let mut files = params.into_iter().map_while(|p| match p {
        Param::Arg(a) => Some(a),
        Param::Opt(_) => None,
    });
    let old_file = files.next().unwrap_or_else(|| rc.get("EIX_PREVIOUS"));
    let new_file = files.next().unwrap_or_else(|| rc.get("EIX_CACHEFILE"));

    let mut new_format = PrintFormat::new(&rc);
    new_format.no_color = no_color.get();
    new_format.setup_colors();
    let [nodes_new, nodes_delete, nodes_changed] =
        ["DIFF_FORMAT_NEW", "DIFF_FORMAT_DELETE", "DIFF_FORMAT_CHANGED"].map(|name| {
            new_format.parse_format(&rc.get(name)).unwrap_or_else(|e| {
                die!(tr("problems while parsing %s: %s"), name, e);
            })
        });
    let mut ps = PortageSettings::new(&rc, ParseError::default(), true, false, false);
    let vardb = open_vardb(&rc, quick.get(), care.get(), deps_installed.get());
    new_format.recommend_mode = rc.get_local_mode("RECOMMEND_LOCAL_MODE");
    let (mut new_db, new_header) = open_db(&new_file, &mut ps);
    let (mut old_db, old_header) = open_db(&old_file, &mut ps);
    let mut old_format = new_format.clone();
    old_format.set_virtuals(&old_header);
    new_format.set_virtuals(&new_header);

    let stability = |filemask_is_profile| SetStability {
        ps: &ps,
        local: rc.get_bool("LOCAL_PORTAGE_CONFIG"),
        filemask_is_profile,
        always_accept_keywords: rc.get_bool("ALWAYS_ACCEPT_KEYWORDS"),
    };
    let (old_stability, new_stability) = (stability(true), stability(false));
    let only_installed = rc.get_bool("DIFF_ONLY_INSTALLED");
    let slots = !rc.get_bool("DIFF_NO_SLOTS");
    let delayed = rc.get_bool("DIFF_SEPARATE_DELETED").then(Vec::new);
    let mut old = Side {
        reader: PackageReader::new(&mut old_db, &old_header, Some(&ps)),
        format: &old_format,
        context: Context { header: &old_header, vardb: &vardb, ps: &ps, stability: &old_stability },
        nodes: nodes_delete,
        delayed: delayed.clone(),
        finished: false,
        error: None,
    };
    let new_context =
        Context { header: &new_header, vardb: &vardb, ps: &ps, stability: &new_stability };
    let mut new = Side {
        reader: PackageReader::new(&mut new_db, &new_header, Some(&ps)),
        format: &new_format,
        context: new_context,
        nodes: nodes_new,
        delayed,
        finished: false,
        error: None,
    };
    diff(&mut old, &mut new, |mut old, mut new| {
        let differ = if only_installed {
            new.recommend(Some(&vardb), &ps, true, slots)
        } else {
            new.differ(&old, slots)
        };
        if differ {
            let entity = Entity::Diff(&mut old, &mut new);
            new_format.print(&new_context, &nodes_changed, entity, false);
        }
    });
    let error = old.error.or(new.error);
    if let Some(e) = &error {
        say_error!("%s", e);
    }
    out(&new_format.color_end);
    error.is_some() as i32
}
