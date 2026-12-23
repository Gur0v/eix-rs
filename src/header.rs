//! The program eix-header: print data from the header of a database

use crate::config::EIX_CACHEFILE;
use crate::db::{CURRENT, Database, DbHeader, OVTEST_ALL, OVTEST_NUMBER};
use crate::tk::fmt::{out, tr};
use crate::{say, say_error};

fn print_help(program: &str) {
    say!(tr(include_str!("help/header.txt")), program, EIX_CACHEFILE, program);
}

pub fn run(args: &[String], program: &str) -> i32 {
    let mut verbose = true;
    let mut options = Vec::new();
    if args.is_empty() {
        print_help(program);
        return 1;
    }
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(letters) = arg.strip_prefix('-').filter(|a| !a.is_empty()) else {
            print_help(program);
            return 1;
        };
        for (i, c) in letters.char_indices() {
            match c {
                '?' | 'H' | 'h' => {
                    if verbose {
                        print_help(program);
                    }
                    return 0;
                }
                'q' | 'C' | 'c' => {
                    verbose &= c != 'q';
                    options.push((c, ""));
                }
                _ => {
                    let rest = &letters[i + c.len_utf8()..];
                    let value =
                        if rest.is_empty() { args.next().map(String::as_str) } else { Some(rest) };
                    let Some(value) = value.filter(|_| "sflpo".contains(c)) else {
                        if verbose {
                            print_help(program);
                        }
                        return 1;
                    };
                    options.push((c, value));
                    break;
                }
            }
        }
    }
    execute(&options)
}

fn execute(options: &[(char, &str)]) -> i32 {
    let mut result = String::new();
    let mut verbose = true;
    let mut separator = "\0";
    let mut name = EIX_CACHEFILE;
    // The outer option is unset if the file must be opened
    let mut database: Option<Option<DbHeader>> = None;
    let mut ret = 0;
    for (option, arg) in options {
        match option {
            'q' => verbose = false,
            's' => separator = arg,
            'f' => {
                database = None;
                name = arg;
            }
            _ => {
                let header = database.get_or_insert_with(|| {
                    let header = open_database(name, verbose);
                    ret |= header.is_none() as i32;
                    header
                });
                if *option == 'C' {
                    if let Some(header) = header {
                        result.push_str(&header.version.to_string());
                    }
                    result.push_str(separator);
                }
                if matches!(option, 'C' | 'c') {
                    continue;
                }
                let data = header.as_ref().and_then(|h| overlay_data(h, arg, name, verbose));
                ret |= data.is_none() as i32;
                if verbose {
                    let (label, path) = data.unwrap_or_default();
                    for (needed, s) in [(*option != 'p', label), (*option != 'l', path)] {
                        if needed {
                            result.push_str(&s);
                            result.push_str(separator);
                        }
                    }
                }
            }
        }
    }
    out(&result);
    ret
}

fn open_database(name: &str, verbose: bool) -> Option<DbHeader> {
    let Some(mut db) = Some(name).filter(|n| !n.is_empty()).and_then(|n| Database::open(n).ok())
    else {
        if verbose {
            say_error!(tr("cannot open database file %s for reading (mode = 'rb')"), name);
        }
        return None;
    };
    let header = db.read_header(0).ok();
    if header.is_none() && verbose {
        let msg = "%s was created with an incompatible eix-update:\n\
                   It uses database format %s (current is %s).";
        say_error!(tr(msg), name, db.version, CURRENT);
    }
    header
}

/// The label and path of the overlay
fn overlay_data(h: &DbHeader, overlay: &str, name: &str, verbose: bool) -> Option<(String, String)> {
    let found = if overlay.is_empty() {
        h.find_overlay("0", None, 0, OVTEST_NUMBER)
    } else {
        h.find_overlay(overlay, None, 0, OVTEST_ALL)
    };
    match found.and_then(|i| h.overlays.get(i)) {
        Some(o) => Some((o.label().to_string(), o.path().to_string())),
        None if overlay.is_empty() => Some(Default::default()),
        None => {
            if verbose {
                say_error!(tr("cannot find overlay %s in %s"), overlay, name);
            }
            None
        }
    }
}
