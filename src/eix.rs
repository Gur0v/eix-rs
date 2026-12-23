//! The program eix: search in the database

use crate::config::{EIX_CACHEFILE, EIX_REMOTECACHEFILE1, EIX_REMOTECACHEFILE2};
use crate::db::{Database, DbHeader, PackageReader};
use crate::drop_permissions::drop_permissions;
use crate::eixrc::{EixRc, LocalMode, istrue};
use crate::output::print::{Context, Entity, PrintFormat};
use crate::output::proto::PrintProto;
use crate::output::xml::PrintXml;
use crate::portage::mask::{Mask, MaskType};
use crate::portage::package::Package;
use crate::portage::settings::PortageSettings;
use crate::portage::stability::SetStability;
use crate::portage::vardb::VarDbPkg;
use crate::portage::version::{Parsed, USE_DEPEND, USE_REQUIRED_USE, USE_SRC_URI};
use crate::search::algorithm::sort_by_distance;
use crate::search::cli::{ARG_OPTIONS, OPTIONS, parse_cli, read_pipe};
use crate::search::packagetest::{PackageTest, SearchContext, field};
use crate::tk::args::{Kind, Opt, opt, read_args};
use crate::tk::color::{self, ansi_palette, print_palette};
use crate::tk::files::{pushback_files, pushback_lines};
use crate::tk::fmt::{flush, out, tr, trn};
use crate::tk::parseerror::ParseError;
use crate::tk::strutil::{explode_atom, split_escaped, words};
use crate::{f, say, say_error};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeSet, HashSet};
use std::io::IsTerminal;
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone, Copy, PartialEq)]
enum OverlayMode {
    UsedRenumbered,
    Used,
    AllIfAny,
    All,
    None,
}

#[derive(Default)]
struct Options {
    ansi: Cell<bool>,
    palette256: Cell<bool>,
    palette256b: Cell<bool>,
    palette256d: Cell<bool>,
    palette256d0: Cell<bool>,
    palette256d1: Cell<bool>,
    palette256l: Cell<bool>,
    palette256l0: Cell<bool>,
    palette256l1: Cell<bool>,
    quiet: Cell<bool>,
    nowarn: Cell<bool>,
    quick: Cell<bool>,
    care: Cell<bool>,
    deps_installed: Cell<bool>,
    no_color: Cell<bool>,
    version_lines: Cell<bool>,
    slot_sorted: Cell<bool>,
    verbose: Cell<bool>,
    compact: Cell<bool>,
    normal: Cell<bool>,
    help: Cell<bool>,
    version: Cell<bool>,
    pure_packages: Cell<bool>,
    only_names: Cell<bool>,
    brief: Cell<bool>,
    brief2: Cell<bool>,
    dump: Cell<bool>,
    dump_defaults: Cell<bool>,
    known_vars: Cell<bool>,
    xml: Cell<bool>,
    proto: Cell<bool>,
    test_unused: Cell<bool>,
    /// Accepted for compatibility
    debug: Cell<bool>,
    ignore_etc_portage: Cell<bool>,
    remote: Cell<bool>,
    remote2: Cell<bool>,
    all_eapis: Cell<bool>,
    all_iuse: Cell<bool>,
    all_keywords: Cell<bool>,
    all_slots: Cell<bool>,
    all_licenses: Cell<bool>,
    all_depends: Cell<bool>,
    profile_paths: Cell<bool>,
    world_sets: Cell<bool>,
    color: RefCell<Option<String>>,
    print: RefCell<Option<String>>,
    format: RefCell<Option<String>>,
    cache_file: RefCell<Option<String>>,
}

impl Options {
    fn table(&self) -> Vec<Opt<'_>> {
        use Kind::*;
        let mut table: Vec<Opt> = [
            ("ansi", '\0', True(&self.ansi)),
            ("256", '\0', True(&self.palette256)),
            ("256d", '\0', True(&self.palette256d)),
            ("256d0", '\0', True(&self.palette256d0)),
            ("256d1", '\0', True(&self.palette256d1)),
            ("256l", '\0', True(&self.palette256l)),
            ("256l0", '\0', True(&self.palette256l0)),
            ("256l1", '\0', True(&self.palette256l1)),
            ("256b", '\0', True(&self.palette256b)),
            ("quiet", 'q', Flip(&self.quiet)),
            ("nowarn", '\0', Flip(&self.nowarn)),
            ("quick", 'Q', Flip(&self.quick)),
            ("care", '\0', True(&self.care)),
            ("deps-installed", '\0', True(&self.deps_installed)),
            ("nocolor", 'n', True(&self.no_color)),
            ("force-color", 'F', False(&self.no_color)),
            ("color", '\0', Str(&self.color)),
            ("versionlines", 'l', Flip(&self.version_lines)),
            ("versionsort", 'x', Flip(&self.slot_sorted)),
            ("pure-packages", '*', Flip(&self.pure_packages)),
            ("only-names", '#', Flip(&self.only_names)),
            ("brief", '0', Flip(&self.brief)),
            ("brief2", '\0', Flip(&self.brief2)),
            ("verbose", 'v', True(&self.verbose)),
            ("compact", 'c', True(&self.compact)),
            ("normal", 'N', True(&self.normal)),
            ("xml", '\0', Flip(&self.xml)),
            ("proto", '\0', Flip(&self.proto)),
            ("help", 'h', True(&self.help)),
            ("version", 'V', True(&self.version)),
            ("dump", '\0', True(&self.dump)),
            ("dump-defaults", '\0', True(&self.dump_defaults)),
            ("known-vars", '\0', True(&self.known_vars)),
            ("test-non-matching", 't', True(&self.test_unused)),
            ("debug", '\0', True(&self.debug)),
            ("print-all-eapis", '\0', True(&self.all_eapis)),
            ("print-all-useflags", '\0', True(&self.all_iuse)),
            ("print-all-keywords", '\0', True(&self.all_keywords)),
            ("print-all-slots", '\0', True(&self.all_slots)),
            ("print-all-licenses", '\0', True(&self.all_licenses)),
            ("print-all-depends", '\0', True(&self.all_depends)),
            ("print-world-sets", '\0', True(&self.world_sets)),
            ("print-profile-paths", '\0', True(&self.profile_paths)),
            ("ignore-etc-portage", '\0', True(&self.ignore_etc_portage)),
            ("print", '\0', Str(&self.print)),
            ("format", '\0', Str(&self.format)),
            ("cache-file", '\0', Str(&self.cache_file)),
            ("remote", 'R', Flip(&self.remote)),
            ("remote2", 'Z', Flip(&self.remote2)),
        ]
        .into_iter()
        .chain(OPTIONS.iter().map(|o| (o.0, o.1, Keep)))
        .chain(ARG_OPTIONS.iter().map(|o| (*o, '\0', KeepStrOpt)))
        .map(|(long, short, kind)| opt(long, short as i32, kind))
        .collect();
        for (i, o) in table.iter_mut().enumerate().filter(|o| o.1.short == 0) {
            o.short = 256 + i as i32;
        }
        table
    }

    fn palette(&self) -> u8 {
        use color::*;
        if self.palette256.get() {
            return PALETTE_L0 | PALETTE_L1 | PALETTE_D0 | PALETTE_D1 | PALETTE_B;
        }
        [
            (&self.palette256b, PALETTE_B),
            (&self.palette256d, PALETTE_D0 | PALETTE_D1),
            (&self.palette256d0, PALETTE_D0),
            (&self.palette256d1, PALETTE_D1),
            (&self.palette256l, PALETTE_L0 | PALETTE_L1),
            (&self.palette256l0, PALETTE_L0),
            (&self.palette256l1, PALETTE_L1),
        ]
        .iter()
        .filter(|p| p.0.get())
        .fold(0, |p, q| p | q.1)
    }

    /// The name and content of the format string
    fn format(&self, rc: &EixRc) -> (&'static str, String) {
        if self.only_names.get() {
            return ("--only-names", "<category>/<name>\n".to_string());
        }
        if let Some(format) = self.format.take() {
            return ("--format", format);
        }
        let default = rc.get("DEFAULT_FORMAT").to_ascii_lowercase();
        let unspecified = !self.normal.get() && !self.verbose.get() && !self.compact.get();
        let use_format = |b: bool, s: &str| (!self.normal.get() && b) || (unspecified && default.contains(s));
        let name = if use_format(self.verbose.get(), "verb") {
            "FORMAT_VERBOSE"
        } else if use_format(self.compact.get(), "comp") {
            "FORMAT_COMPACT"
        } else {
            "FORMAT"
        };
        (name, rc.get(name))
    }
}

fn overlay_mode(rc: &EixRc) -> OverlayMode {
    let s = rc.get("OVERLAYS_LIST");
    [
        ("if", OverlayMode::AllIfAny),
        ("number", OverlayMode::UsedRenumbered),
        ("used", OverlayMode::Used),
        ("no", OverlayMode::None),
        ("false", OverlayMode::None),
    ]
    .iter()
    .find(|m| s.contains(m.0))
    .map_or(OverlayMode::All, |m| m.1)
}

/// Print the used overlays; return false if there are none.
pub fn print_overlay_table(format: &PrintFormat, header: &DbHeader, main: bool, only_used: bool) -> bool {
    let used = format.overlay_used.borrow().clone();
    let mut printed = false;
    for (i, overlay) in header.overlays.iter().enumerate().skip(!main as usize) {
        if i != 0 && only_used && !used[i - 1] {
            continue;
        }
        say!(
            "%s %s%s%s",
            format.overlay_keytext(i, false).as_str(),
            format.color_overlayname,
            overlay.human_readable(),
            format.color_overlaynameend
        );
        printed = true;
    }
    printed
}

/// Let all further output vanish; print an error and return false on failure.
pub fn redirect_stdout_to_null() -> bool {
    flush();
    let null = std::fs::OpenOptions::new().write(true).open("/dev/null");
    // SAFETY: both file descriptors are valid.
    if null.is_ok_and(|n| unsafe { libc::dup2(n.as_raw_fd(), 1) } == 1) {
        return true;
    }
    say_error!(tr("cannot redirect to \"%s\""), "/dev/null");
    false
}

/// Set the flags defining which data is stored in the database.
pub fn init_db_flags(rc: &EixRc) {
    USE_DEPEND.store(rc.get_bool("DEP"), Relaxed);
    USE_REQUIRED_USE.store(rc.get_bool("REQUIRED_USE"), Relaxed);
    USE_SRC_URI.store(rc.get_bool("SRC_URI"), Relaxed);
}

fn var_db_pkg(rc: &EixRc) -> String {
    rc.get("EPREFIX_INSTALLED") + "/var/db/pkg/"
}

pub fn open_vardb(rc: &EixRc, quick: bool, care: bool, deps_installed: bool) -> VarDbPkg {
    let mut vardb = VarDbPkg::new(
        var_db_pkg(rc),
        !quick,
        care,
        deps_installed,
        rc.get_bool("RESTRICT_INSTALLED"),
        rc.get_bool("CARE_RESTRICT_INSTALLED"),
        rc.get_bool("USE_BUILD_TIME"),
    );
    vardb.check_installed_overlays = rc.get_bool_text("CHECK_INSTALLED_OVERLAYS", &["repository"]);
    vardb
}

enum Printer {
    Xml(PrintXml),
    Proto(PrintProto),
}

pub fn run(args: &[String], program: &str) -> i32 {
    let rc = EixRc::new("EIX_");
    if !drop_permissions(&rc) {
        return 1;
    }
    let is_tty = std::io::stdout().is_terminal();
    let o = Options::default();
    init_db_flags(&rc);
    o.quick.set(rc.get_bool("QUICKMODE"));
    o.quiet.set(rc.get_bool("QUIETMODE"));
    o.care.set(rc.get_bool("CAREMODE"));
    o.deps_installed.set(rc.get_bool("DEPS_INSTALLED"));
    let remote_default = rc.get_integer("REMOTE_DEFAULT");
    o.remote.set(remote_default == 1);
    o.remote2.set(remote_default == 2);
    let mut format = PrintFormat::new(&rc);
    o.no_color.set(rc.get_bool("NOCOLORS") || (!rc.get_bool("FORCE_COLORS") && !is_tty));
    o.version_lines.set(rc.get_bool("STYLE_VERSION_LINES"));
    o.slot_sorted.set(!rc.get_bool("STYLE_VERSION_SORTED"));
    format.recommend_mode = rc.get_local_mode("RECOMMEND_LOCAL_MODE");
    let mut overlay_mode = overlay_mode(&rc);

    let table = o.table();
    let params = read_args(args, &table);
    if let Some(color) = &*o.color.borrow() {
        let auto = color.get(..2).is_some_and(|c| c.eq_ignore_ascii_case("au"));
        o.no_color.set(if auto { !is_tty } else { !istrue(color) });
    }
    if o.ansi.get() {
        ansi_palette();
    }
    if let Some(var) = &*o.print.borrow() {
        return !rc.print_var(var) as i32;
    }
    if o.known_vars.get() {
        rc.known_vars();
        return 0;
    }
    if o.dump.get() || o.dump_defaults.get() {
        rc.dump_defaults(o.dump_defaults.get());
        return 0;
    }
    if o.help.get() {
        let help = tr(include_str!("help/eix.txt"));
        say!(help, program, EIX_CACHEFILE, EIX_REMOTECACHEFILE1, EIX_REMOTECACHEFILE2);
        return 0;
    }
    let mut tool = "eix-update";
    let cachefile = o.cache_file.take().unwrap_or_else(|| {
        let mut file = String::new();
        if o.remote.get() && !(remote_default == 1 && o.remote2.get()) {
            file = rc.get("EIX_REMOTE1");
            tool = "eix-remote add1/update1";
        } else if o.remote2.get() {
            file = rc.get("EIX_REMOTE2");
            tool = "eix-remote add2/update2";
        }
        if file.is_empty() { rc.get("EIX_CACHEFILE") } else { file }
    });
    if o.version.get() {
        say!("%s", crate::VERSION);
        return 0;
    }
    if o.quiet.get() {
        o.pure_packages.set(true);
        if !redirect_stdout_to_null() {
            return 1;
        }
    }
    if o.palette() != 0 {
        print_palette(o.palette());
        return 0;
    }
    let mut only_printed = rc.get_bool("COUNT_ONLY_PRINTED");
    if o.xml.get() || o.proto.get() {
        only_printed = false;
        o.no_color.set(true);
    }
    if o.only_names.get() {
        o.no_color.set(true);
    }
    if o.xml.get() || o.proto.get() || o.only_names.get() {
        o.pure_packages.set(true);
    }
    format.no_color = o.no_color.get();
    format.style_version_lines = o.version_lines.get();
    format.slot_sorted = o.slot_sorted.get();
    let (format_name, format_string) = o.format(&rc);
    let nodes = match format.parse_format(&format_string) {
        Ok(nodes) => nodes,
        Err(e) => {
            say_error!(tr("problems while parsing %s: %s"), format_name, e);
            return 1;
        }
    };
    format.setup_colors();
    if o.pure_packages.get() {
        overlay_mode = OverlayMode::None;
    }
    let parse_error = ParseError { tacit: o.nowarn.get() };
    let mut ps = PortageSettings::new(&rc, parse_error, true, false, o.profile_paths.get());
    if o.profile_paths.get() {
        return 0;
    }
    let vardb = open_vardb(&rc, o.quick.get(), o.care.get(), o.deps_installed.get());
    let Ok(mut db) = Database::open(&cachefile) else {
        let msg = "cannot open database file %s for reading\nDid you forget to create it with \"%s\"?";
        say_error!(tr(msg), cachefile, tool);
        return 1;
    };
    let Ok(mut header) = db.read_header(0) else {
        let msg = "%s was created with an incompatible eix-update:\n\
                   It uses database format %s (current is %s).\n\
                   Please run \"%s\" and try again.";
        say_error!(tr(msg), cachefile, db.version, crate::db::CURRENT, tool);
        return 1;
    };
    for (print, hash) in [
        (&o.all_eapis, &header.eapi_hash),
        (&o.all_iuse, &header.iuse_hash),
        (&o.all_keywords, &header.keywords_hash),
        (&o.all_slots, &header.slot_hash),
        (&o.all_licenses, &header.license_hash),
    ] {
        if print.get() {
            hash.output();
            return 0;
        }
    }
    if o.all_depends.get() {
        header.depend_hash.output_depends();
        return 0;
    }
    if o.world_sets.get() {
        ps.world_sets().iter().for_each(|s| say!("%s", s));
        return 0;
    }
    ps.store_world_sets(&header.world_sets);
    header.set_priorities(&mut ps);
    format.set_virtuals(&header);
    let mut local_mode = LocalMode::Default;
    if !rc.get_bool("LOCAL_PORTAGE_CONFIG") {
        o.ignore_etc_portage.set(true);
        local_mode = LocalMode::NonLocal;
    } else if !o.ignore_etc_portage.get() {
        local_mode = LocalMode::Local;
    }
    // Avoid redundant remasking
    if format.recommend_mode == local_mode {
        format.recommend_mode = LocalMode::Default;
    }
    let stability = SetStability {
        ps: &ps,
        local: !o.ignore_etc_portage.get(),
        filemask_is_profile: false,
        always_accept_keywords: rc.get_bool("ALWAYS_ACCEPT_KEYWORDS"),
    };
    let name = |n| table.iter().find(|o| o.short == n).map_or("", |o| o.long);
    let (tree, pipe) = parse_cli(&rc, &ps, &header, &params, name);
    let marked_list = pipe.and_then(read_pipe).map(Rc::new);
    let pipe_test = marked_list.is_some().then(|| {
        let mut test = PackageTest::default();
        test.marked = true;
        test.field = field::CATEGORY_NAME;
        test.finalize(&rc, "");
        test
    });
    let context = Context { header: &header, vardb: &vardb, ps: &ps, stability: &stability };
    let search = SearchContext {
        context,
        rc: &rc,
        format: &format,
        parse_error,
        marked_list: marked_list.clone(),
        pipe_test,
        nowarn: OnceCell::new(),
    };

    // All packages if they are tested, otherwise only those which match
    let mut packages: Vec<Package> = Vec::new();
    let mut matches: Vec<usize> = Vec::new();
    let mut reader = PackageReader::new(&mut db, &header, Some(&ps));
    let mut read = || -> Result<(), String> {
        let mut add_rest = false;
        while reader.next()? {
            let is_match = !add_rest && tree.is_match(&search, &mut reader)?;
            if is_match {
                matches.push(packages.len());
                if only_printed && (o.brief.get() || (o.brief2.get() && matches.len() > 1)) {
                    add_rest = true;
                }
            }
            if is_match || o.test_unused.get() {
                packages.push(reader.release()?);
            }
            if add_rest && !o.test_unused.get() {
                break;
            }
        }
        Ok(())
    };
    if let Err(e) = read() {
        say_error!("%s", e);
        return 1;
    }
    if o.test_unused.get() {
        test_unused(&rc, &packages, parse_error);
    }
    sort_by_distance(&mut matches, &packages);
    format.marked_list = marked_list;
    *format.overlay_used.borrow_mut() = vec![false; header.overlays.len()];
    if o.quiet.get() {
        overlay_mode = OverlayMode::None;
    }
    let mut printer = None;
    if !matches.is_empty() {
        if o.xml.get() {
            if o.proto.get() {
                say_error!(tr("--xml and --proto must not be specified simultaneously"));
                return 1;
            }
            printer = Some(Printer::Xml(PrintXml::start(&rc)));
        } else if o.proto.get() {
            printer = Some(Printer::Proto(PrintProto::default()));
        }
    }
    let mut have_printed = false;
    let mut over_limit = false;
    let limit_var = if o.compact.get() { "EIX_LIMIT_COMPACT" } else { "EIX_LIMIT" };
    let limit = if is_tty { rc.get_integer(limit_var) as usize } else { 0 };
    let mut count = 0;
    let mut have_overlay = false;
    // Return false if no more packages should be printed
    let mut print = |p: &mut Package| {
        let reached_limit = limit != 0 && count >= limit;
        if format.print(&context, &nodes, Entity::Package(p), reached_limit) {
            have_printed = true;
            count += 1;
            over_limit |= reached_limit;
            return !(o.brief.get() || (o.brief2.get() && count > 1));
        }
        true
    };
    for i in &matches {
        let p = &mut packages[*i];
        stability.set_stability(p);
        match &mut printer {
            Some(Printer::Xml(xml)) => {
                xml.package(&context, &format, p);
                continue;
            }
            Some(Printer::Proto(proto)) => {
                proto.package(&context, &format, p);
                continue;
            }
            None => {}
        }
        if p.largest_overlay != 0 {
            have_overlay = true;
            if matches!(overlay_mode, OverlayMode::Used | OverlayMode::UsedRenumbered) {
                let mut used = format.overlay_used.borrow_mut();
                p.versions.iter().filter(|v| v.overlay_key != 0).for_each(|v| used[v.overlay_key - 1] = true);
            }
        }
        if overlay_mode != OverlayMode::UsedRenumbered && !print(p) {
            break;
        }
    }
    if overlay_mode == OverlayMode::UsedRenumbered {
        let mut n = 0;
        let mut translate = |used: &bool| {
            n += *used as usize;
            if *used { n } else { 0 }
        };
        let translations = format.overlay_used.borrow().iter().map(&mut translate).collect();
        *format.overlay_translations.borrow_mut() = Some(translations);
        for i in &matches {
            if !print(&mut packages[*i]) {
                break;
            }
        }
    }
    let need_table = match overlay_mode {
        OverlayMode::All => true,
        OverlayMode::None => false,
        _ => have_overlay || format.overlay_used.borrow().contains(&true),
    };
    let only_used = matches!(overlay_mode, OverlayMode::Used | OverlayMode::UsedRenumbered);
    let printed_overlay = need_table
        && print_overlay_table(&format, &header, overlay_mode == OverlayMode::All, only_used);
    have_printed |= printed_overlay;
    match printer {
        Some(Printer::Xml(xml)) => xml.finish(),
        Some(Printer::Proto(proto)) => proto.finish(),
        None => {}
    }
    if !only_printed {
        count = matches.len();
    }
    let count_always = rc.get_bool_text("PRINT_COUNT_ALWAYS", &["never"]);
    if !o.pure_packages.get() && count_always >= 0 {
        let text = if count_always != 0 || count > 1 {
            if printed_overlay {
                out("\n");
            }
            Some(f!(trn("Found %s match", "Found %s matches", count), count))
        } else if count == 0 {
            Some(tr("No matches found"))
        } else {
            None
        };
        if let Some(text) = text {
            have_printed = true;
            say!("%s%s%s", format.color_numbertext, text, format.color_numbertextend);
        }
    }
    if have_printed {
        out(&format.color_end);
        if over_limit {
            let msg = trn(
                "Only %s match displayed on terminal\nSet %s=0 to show all matches",
                "Only %s matches displayed on terminal\nSet %s=0 to show all matches",
                limit,
            );
            say!(msg, limit, limit_var);
        }
    }
    match count {
        0 => rc.get_integer("NOFOUND_STATUS") as i32,
        1 => 0,
        _ => rc.get_integer("MOREFOUND_STATUS") as i32,
    }
}

fn test_unused(rc: &EixRc, packages: &[Package], parse_error: ParseError) {
    let empty = rc.get_bool("TEST_FOR_EMPTY");
    // The wrong name for RESTRICT is from the original.
    for (test, file, nonexistent, test_empty) in [
        ("KEYWORDS", "package.keywords", "KEYWORDS_NONEXISTENT", false),
        ("KEYWORDS", "package.accept_keywords", "KEYWORDS_NONEXISTENT", false),
        ("MASK", "package.mask", "MASK_NONEXISTENT", false),
        ("UNMASK", "package.unmask", "UNMASK_NONEXISTENT", false),
        ("USE", "package.use", "USE_NONEXISTENT", empty),
        ("ENV", "package.env", "ENV_NONEXISTENT", empty),
        ("LICENSE", "package.license", "LICENSE_NONEXISTENT", empty),
        ("RESTRICT", "package.accept_restrict", "LICENSE_RESTRICT", empty),
        ("CFLAGS", "package.cflags", "CFLAGS_NONEXISTENT", empty),
    ] {
        if rc.get_bool(&format!("TEST_{test}")) {
            let file = format!("{}/etc/portage/{file}", rc.eprefixconf);
            print_unused(&file, &rc.get(nonexistent), packages, test_empty, parse_error);
        }
    }
    if rc.get_bool("TEST_REMOVED") {
        print_removed(&var_db_pkg(rc), &rc.get("INSTALLED_NONEXISTENT"), packages);
    }
}

/// Read all words from the files
fn read_excludes(files: &str) -> HashSet<String> {
    let mut lines = Vec::new();
    for file in split_escaped(files) {
        // Nonexistent files are treated as empty.
        let _ = pushback_lines(&file, &mut lines, true, false, 0);
    }
    lines.iter().flat_map(|l| words(l)).map(str::to_string).collect()
}

fn print_words(words: &[String]) {
    words.iter().for_each(|w| say!("%s", w));
    say!("--");
}

fn print_unused(
    file: &str,
    exclude_files: &str,
    packages: &[Package],
    test_empty: bool,
    parse_error: ParseError,
) {
    let mut lines = Vec::new();
    let _ = pushback_lines(file, &mut lines, true, true, 0);
    let mut excludes = None;
    let mut unused = Vec::new();
    for (i, line) in lines.iter().enumerate().filter(|l| !l.1.is_empty()) {
        let end = line.find(['\t', ' ']);
        let name = &line[..end.unwrap_or(line.len())];
        if excludes.get_or_insert_with(|| read_excludes(exclude_files)).contains(name) {
            continue;
        }
        if end.is_some() || !test_empty {
            let mut m = Mask::new(MaskType::None);
            let mut err = String::new();
            if m.parse(name, &mut err, 0, None) != Parsed::Ok {
                parse_error.output(file, i + 1, line, &err);
                continue;
            }
            if packages.iter().any(|p| m.is_match(p)) {
                continue;
            }
        }
        unused.push(line.clone());
    }
    let msg = match (unused.is_empty(), test_empty) {
        (true, true) => "No non-matching or empty entries in %s",
        (true, false) => "No non-matching entries in %s",
        (false, true) => "Non-matching or empty entries in %s:",
        (false, false) => "Non-matching entries in %s:",
    };
    say!(tr(msg), file);
    if !unused.is_empty() {
        print_words(&unused);
    }
}

fn print_removed(var_db_pkg: &str, exclude_files: &str, packages: &[Package]) {
    let names: BTreeSet<_> = packages.iter().map(|p| (p.category.as_str(), p.name.as_str())).collect();
    let mut excludes = None;
    let mut removed = Vec::new();
    let directories = |dir: &str| pushback_files(dir, &[], 2, true, false).unwrap_or_default();
    for category in directories(var_db_pkg) {
        for dir in directories(&format!("{var_db_pkg}{category}/")) {
            let Some((name, _)) = explode_atom(&dir) else { continue };
            if names.contains(&(category.as_str(), name)) {
                continue;
            }
            let full = format!("{category}/{name}");
            let excludes = excludes.get_or_insert_with(|| read_excludes(exclude_files));
            if !excludes.contains(name) && !excludes.contains(&full) {
                removed.push(full);
            }
        }
    }
    if removed.is_empty() {
        say!(tr("The names of all installed packages are in the database."));
    } else {
        say!(tr("The following installed packages are not in the database:"));
        print_words(&removed);
    }
}
