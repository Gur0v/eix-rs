//! Files, directories, users and time.

use crate::f;
use crate::tk::fmt::tr;
use crate::tk::strutil::{fnmatch, trim};
use std::cell::Cell;
use std::ffi::{CStr, CString};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn cstr(s: &str) -> CString {
    CString::new(s.split('\0').next().unwrap_or("")).unwrap()
}

/// The text of an error like strerror(3).
pub fn errstr(e: &io::Error) -> String {
    match e.raw_os_error() {
        // SAFETY: strerror returns a valid string.
        Some(n) => unsafe { CStr::from_ptr(libc::strerror(n)) }.to_string_lossy().into_owned(),
        None => e.to_string(),
    }
}

/// Read a file as text; invalid UTF-8 is replaced.
// shortcut: non-UTF-8 bytes become U+FFFD, switch to byte strings if legacy encodings matter
pub fn read_text(path: &str) -> io::Result<String> {
    let b = std::fs::read(path)?;
    Ok(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

pub fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
}

pub fn is_file(path: &str) -> bool {
    Path::new(path).is_file()
}

/// A plain file and not a symlink.
pub fn is_pure_file(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub fn get_mtime(path: &str) -> Option<i64> {
    std::fs::metadata(path).ok().map(|m| m.mtime())
}

/// All names in the directory for which select is true, or None if it cannot be opened.
pub fn scandir(dir: &str, sorted: bool, select: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .map_while(Result::ok)
        .map(|d| d.file_name().to_string_lossy().into_owned())
        .filter(|n| select(n))
        .collect();
    if sorted {
        names.sort_unstable();
    }
    Some(names)
}

fn lines_of_file(
    file: &str,
    v: &mut Vec<String>,
    keep_empty: bool,
    keep_comments: i32,
) -> Result<(), String> {
    let text = match std::fs::File::open(file) {
        Err(e) => return Err(f!(tr("cannot open %s: %s"), file, errstr(&e))),
        Ok(_) => read_text(file).map_err(|e| f!(tr("error reading %s: %s"), file, errstr(&e)))?,
    };
    for line in text.split_terminator('\n') {
        let line = match line.find('#') {
            Some(x) if keep_comments == 0 || (keep_comments < 0 && x != 0) => &line[..x],
            _ => line,
        };
        let line = trim(line);
        if keep_empty || !line.is_empty() {
            v.push(line.to_string());
        }
    }
    Ok(())
}

/// Push every line of a file (or recursively of all files of a directory) into v.
/// keep_comments: 0 removes comments, -1 keeps only those at the beginning of the line, 1 keeps all.
pub fn pushback_lines(
    file: &str,
    v: &mut Vec<String>,
    recursive: bool,
    keep_empty: bool,
    keep_comments: i32,
) -> Result<(), String> {
    if !recursive {
        return lines_of_file(file, v, keep_empty, keep_comments);
    }
    let mut files = Vec::new();
    let mut r = pushback_files_recurse(file, "", 0, &mut files, true);
    for i in &files {
        if let Err(e) = lines_of_file(i, v, keep_empty, keep_comments) {
            r = Err(e);
        }
    }
    r
}

/// Bitmask: 0 = all, 1 = regular files, 2 = directories
fn is_only_type(file: &str, only_type: u8) -> bool {
    only_type == 0
        || (only_type & 1 != 0 && is_file(file))
        || (only_type & 2 != 0 && is_dir(file))
}

pub type Exclude = &'static [&'static str];
pub const RECURSE_EXCLUDE: Exclude = &["..", ".", "CVS", "RCS", "SCCS"];

thread_local! {
    // The original uses in recursive calls the exclude list of the previous pushback_files().
    static LAST_EXCLUDE: Cell<Exclude> = const { Cell::new(&[]) };
}

/// List a directory; None if it cannot be opened.
pub fn pushback_files(
    dir_path: &str,
    exclude: Exclude,
    only_type: u8,
    no_hidden: bool,
    full_path: bool,
) -> Option<Vec<String>> {
    LAST_EXCLUDE.set(exclude);
    let mut names = scandir(dir_path, true, |name| {
        !(no_hidden && (name.starts_with('.') || name.ends_with('~')))
            && !exclude.contains(&name)
            && is_only_type(&format!("{dir_path}/{name}"), only_type)
    })?;
    if full_path {
        for n in &mut names {
            n.insert_str(0, dir_path);
        }
    }
    Some(names)
}

pub fn pushback_files_recurse(
    dir_path: &str,
    subpath: &str,
    depth: u32,
    into: &mut Vec<String>,
    full_path: bool,
) -> Result<(), String> {
    if let Some(files) = pushback_files(dir_path, LAST_EXCLUDE.get(), 3, true, false) {
        let sep = if depth == 0 { "" } else { "/" };
        for it in &files {
            if depth == 100 {
                return Err(f!(tr("nesting level too deep in %s"), dir_path));
            }
            pushback_files_recurse(
                &format!("{dir_path}/{it}"),
                &format!("{subpath}{sep}{it}"),
                depth + 1,
                into,
                full_path,
            )?;
        }
    } else if depth != 0 || is_file(dir_path) {
        into.push(if full_path { dir_path } else { subpath }.to_string());
    }
    Ok(())
}

/// Normalize multiple and trailing slashes, resolving symlinks if desired.
pub fn normalize_path(path: &str, resolve: bool, want_slash: bool) -> String {
    let resolved = if resolve && !path.is_empty() {
        std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };
    let mut name = String::with_capacity(path.len() + 1);
    for c in resolved.as_deref().unwrap_or(path).chars() {
        if c != '/' || !name.ends_with('/') {
            name.push(c);
        }
    }
    if name.is_empty() {
        return name;
    }
    if name.ends_with('/') {
        if name.len() > 1 && !want_slash {
            name.pop();
        }
    } else if want_slash {
        name.push('/');
    }
    name
}

/// Whether the normalized filenames are identical (or match the pattern if glob).
pub fn same_filenames(mask: &str, name: &str, glob: bool, resolve_mask: bool) -> bool {
    let m = normalize_path(mask, resolve_mask, false);
    let n = normalize_path(name, false, false);
    if glob { fnmatch(&m, &n) } else { m == n }
}

pub fn filename_starts_with(mask: &str, name: &str, resolve_mask: bool) -> bool {
    normalize_path(name, false, true).starts_with(&normalize_path(mask, resolve_mask, true))
}

/// Whether the filename appears to be a "virtual" overlay.
pub fn is_virtual(name: &str) -> bool {
    !name.starts_with('/') || !is_dir(name)
}

pub fn get_uid_of(name: &str) -> Option<u32> {
    // SAFETY: a valid string is passed; the static result is copied immediately.
    unsafe { libc::getpwnam(cstr(name).as_ptr()).as_ref() }.map(|p| p.pw_uid)
}

pub fn get_gid_of(name: &str) -> Option<u32> {
    // SAFETY: a valid string is passed; the static result is copied immediately.
    unsafe { libc::getgrnam(cstr(name).as_ptr()).as_ref() }.map(|g| g.gr_gid)
}

/// Format a time according to strftime(3) and the locale.
pub fn date_conv(format: &str, date: i64) -> String {
    let mut buf = [0u8; 256];
    let format = cstr(format);
    // SAFETY: tm is initialized by localtime_r; strftime gets the true buffer size.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&date, &mut tm);
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// Lines and columns of the terminal at stdout.
pub fn get_geometry() -> Option<(u32, u32)> {
    // SAFETY: TIOCGWINSZ fills the passed winsize.
    let win = unsafe {
        let mut win: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut win) != 0 {
            return None;
        }
        win
    };
    (win.ws_row > 0 && win.ws_col > 0).then_some((win.ws_row.into(), win.ws_col.into()))
}
