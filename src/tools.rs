//! The programs eix-drop-permissions, masked-packages, and versionsort

use crate::drop_permissions::drop_permissions;
use crate::eixrc::EixRc;
use crate::portage::mask::{Mask, MaskType};
use crate::portage::mask_list::{MaskList, PreList};
use crate::portage::version::{BasicVersion, Parsed};
use crate::tk::args::{Kind::*, Param, opt, read_args};
use crate::tk::files::pushback_lines;
use crate::tk::fmt::{out, tr};
use crate::tk::parseerror::ParseError;
use crate::tk::strutil::{explode_atom, insertion_sort, trim, words};
use crate::{die, f, say, say_error};
use std::cell::Cell;
use std::ffi::{CString, OsString};
use std::io::Read;
use std::os::unix::ffi::OsStringExt;

pub fn drop_permissions_and_exec(mut args: Vec<OsString>, program: &str) -> i32 {
    let rc = EixRc::new("DROP_");
    if args.first().is_some_and(|a| a == "--") {
        args.remove(0);
    }
    if args.is_empty() {
        say!(tr(include_str!("help/drop-permissions.txt")), program);
        return 1;
    }
    if !drop_permissions(&rc) {
        return 1;
    }
    let args: Vec<CString> =
        args.into_iter().map(|a| CString::new(a.into_vec()).unwrap()).collect();
    let mut pointers: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
    pointers.push(std::ptr::null());
    // SAFETY: pointers is a NULL-terminated list of valid strings.
    unsafe { libc::execv(pointers[0], pointers.as_ptr()) };
    say_error!(tr("failed to execute %s"), args[0].to_string_lossy());
    1
}

/// Reads files, an empty name or "-" meaning stdin
#[derive(Default)]
struct FileReader {
    stdin_count: usize,
}

impl FileReader {
    /// Return the name used in error messages and the lines
    fn read(&mut self, name: &str) -> (String, Vec<String>) {
        let mut lines = Vec::new();
        if !name.is_empty() && name != "-" {
            // Nonexistent files are treated as empty.
            let _ = pushback_lines(name, &mut lines, true, true, 0);
            return (name.to_string(), lines);
        }
        self.stdin_count += 1;
        if self.stdin_count != 1 {
            return (f!("(stdin%s)", self.stdin_count), lines);
        }
        let mut data = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut data);
        let data = String::from_utf8_lossy(&data);
        let line = |l: &str| trim(l.split('#').next().unwrap_or_default()).to_string();
        (tr("(stdin)"), data.split('\n').map(line).collect())
    }
}

pub fn masked_packages(args: &[String], program: &str) -> i32 {
    let [help, quiet, nowarn] = [const { Cell::new(false) }; 3];
    let params = read_args(
        args,
        &[
            opt("help", 'h' as i32, Flip(&help)),
            opt("quiet", 'q' as i32, Flip(&quiet)),
            opt("nowarn", 'Q' as i32, Flip(&nowarn)),
            opt("file", 'f' as i32, KeepStrOpt),
            opt("read-file", 'F' as i32, KeepStrOpt),
            opt("mask", 'm' as i32, KeepStr),
        ],
    );
    if help.get() {
        say!(tr(include_str!("help/masked-packages.txt")), program);
        return 0;
    }
    let mut files = FileReader::default();
    let mut pre = PreList::default();
    // The index of the pseudo file for masks and the number of these masks
    let mut arg_file = None;
    let mut arg_nr = 0;
    let mut packages = Vec::new();
    let mut params = params.into_iter();
    while let Some(p) = params.next() {
        let option = match p {
            Param::Arg(package) => {
                packages.push(package);
                continue;
            }
            Param::Opt(o) => o as u8,
        };
        let arg = match params.next() {
            Some(Param::Arg(arg)) => arg,
            _ => String::new(),
        };
        match option {
            b'f' => {
                let (name, lines) = files.read(&arg);
                pre.handle_file(&lines, &name, None, false, false);
            }
            b'F' => {
                let (_, lines) = files.read(&arg);
                packages.extend(lines.iter().flat_map(|l| words(l)).map(str::to_string));
            }
            _ => {
                let file = *arg_file.get_or_insert_with(|| pre.push_name("(arg)", None));
                arg_nr += 1;
                match arg.strip_prefix('-') {
                    Some(arg) => pre.remove_line(arg),
                    None => pre.add_line(&arg, file, arg_nr),
                };
            }
        }
    }
    let mut masks = MaskList::default();
    let parse_error = ParseError { tacit: nowarn.get() };
    pre.initialize(&mut masks, MaskType::Mask, &parse_error, |_, _| {});
    for package in &packages {
        let mut m = Mask::new(MaskType::Pseudomask);
        let mut err = String::new();
        if m.parse(package, &mut err, 1, None) == Parsed::Error {
            say_error!(tr("warning: ignoring \"%s\": %s"), package, err);
            continue;
        }
        let mut p = m.to_package();
        if masks.apply_masks(&mut p, 0) && p.versions.iter().any(|v| v.is_hard_masked()) {
            if quiet.get() {
                return 0;
            }
            say!("%s", package);
        }
    }
    quiet.get() as i32
}

/// Split into name and version
fn split_name(s: &str) -> (&str, &str) {
    let Some(split) = explode_atom(s) else {
        die!(tr("cannot determine version of \"%s\""), s);
    };
    split
}

/// Get the version from a version or from a string containing the package name
fn get_version(s: &str) -> &str {
    let is_version = BasicVersion::default().parse(s, 0, &mut String::new()) == Parsed::Ok;
    if is_version { s } else { split_name(s).1 }
}

fn parse_version(s: &str) -> BasicVersion {
    let mut b = BasicVersion::default();
    let mut err = String::new();
    let r = b.parse(s, 1, &mut err);
    if r != Parsed::Ok {
        say_error!("%s", err);
        if r != Parsed::Garbage {
            crate::tk::fmt::exit(1);
        }
    }
    b
}

pub fn versionsort(args: &[String]) -> i32 {
    match args {
        [] => return 0,
        [s] => {
            out(get_version(s));
            return 0;
        }
        _ => {}
    }
    let version = |s: &str| parse_version(get_version(s));
    let name = |s: &str, format: fn(&BasicVersion) -> String| {
        let (name, version) = split_name(s);
        format!("{name}-{}", format(&parse_version(version)))
    };
    let print: Option<&dyn Fn(&str) -> String> = match args[0].as_str() {
        "-f" => Some(&|s| name(s, BasicVersion::full)),
        "-p" => Some(&|s| name(s, BasicVersion::plain)),
        "-n" => Some(&|s| split_name(s).0.to_string()),
        "-V" => Some(&|s| version(s).full()),
        "-r" => Some(&|s| version(s).revision()),
        "-v" => Some(&|s| version(s).plain()),
        _ => None,
    };
    if let Some(print) = print {
        for s in &args[1..] {
            out(&print(s));
            if args.len() != 2 {
                out("\n");
            }
        }
        return 0;
    }
    let mut versions: Vec<_> = args.iter().map(|s| version(s)).collect();
    insertion_sort(&mut versions, BasicVersion::cmp_basic);
    versions.iter().for_each(|v| say!("%s", v.full()));
    0
}
