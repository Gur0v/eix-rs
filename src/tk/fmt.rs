//! Translated printf-like messages and buffered standard output.

use std::ffi::{CStr, CString, c_char, c_int, c_ulong};
use std::fmt::Display;
use std::io::{IsTerminal, Write};
use std::sync::Mutex;

unsafe extern "C" {
    fn gettext(msgid: *const c_char) -> *mut c_char;
    fn ngettext(msgid: *const c_char, plural: *const c_char, n: c_ulong) -> *mut c_char;
    fn bindtextdomain(domain: *const c_char, dir: *const c_char) -> *mut c_char;
    fn textdomain(domain: *const c_char) -> *mut c_char;
}

pub fn init_i18n() {
    let dir = CString::new(crate::config::LOCALEDIR).unwrap();
    // SAFETY: all arguments are valid NUL-terminated strings; we are single-threaded.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        bindtextdomain(c"eix".as_ptr(), dir.as_ptr());
        textdomain(c"eix".as_ptr());
    }
}

/// Translate a message which depends on a number.
pub fn trn(msg: &str, plural: &str, n: usize) -> String {
    let (c, p) = (CString::new(msg).unwrap(), CString::new(plural).unwrap());
    // SAFETY: ngettext returns either an argument or a valid string of the catalogue.
    let s = unsafe { CStr::from_ptr(ngettext(c.as_ptr(), p.as_ptr(), n as c_ulong)) };
    s.to_string_lossy().into_owned()
}

/// Translate a message.
pub fn tr(msg: &str) -> String {
    let c = CString::new(msg).unwrap();
    // SAFETY: gettext returns either its argument or a valid string of the catalogue.
    unsafe { CStr::from_ptr(gettext(c.as_ptr())) }.to_string_lossy().into_owned()
}

/// Translate a message with a context.
pub fn trp(context: &str, msg: &str) -> String {
    let id = format!("{context}\u{4}{msg}");
    let t = tr(&id);
    if t == id { msg.to_string() } else { t }
}

/// Translate a message with a context which depends on a number.
pub fn trnp(context: &str, msg: &str, plural: &str, n: usize) -> String {
    let prefix = format!("{context}\u{4}");
    let t = trn(&format!("{prefix}{msg}"), plural, n);
    t.strip_prefix(&prefix).map(str::to_string).unwrap_or(t)
}

fn internal_error(msg: &str, template: &str) -> ! {
    eprintln!("{} \"{template}\"", tr(msg));
    exit(1)
}

/// Substitute `%s`, `%d`, `%N$s` in a template known only at runtime.
/// Too few or too many arguments are an internal error, as in the original.
pub fn subst(template: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;
    let bad = || -> ! { internal_error("internal error: bad format specification", template) };
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    let mut implicit = 0;
    let mut wanted = 0;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix('%') {
            // The original outputs nothing for this.
            rest = r;
            continue;
        }
        let mut num = implicit;
        implicit += 1;
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            let Some(e) = rest.find('$') else { bad() };
            match rest[..e].parse::<usize>() {
                Ok(n) if n > 0 => num = n - 1,
                _ => bad(),
            }
            rest = &rest[e + 1..];
        }
        if !rest.starts_with(['s', 'd']) {
            bad();
        }
        rest = &rest[1..];
        wanted = wanted.max(num + 1);
        match args.get(num) {
            Some(a) => {
                let _ = write!(out, "{a}");
            }
            None => internal_error("internal error: too few arguments passed for", template),
        }
    }
    out.push_str(rest);
    if wanted < args.len() {
        internal_error("internal error: too many arguments passed for", template);
    }
    out
}

static STDOUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn write_out(buf: &mut Vec<u8>) {
    let _ = std::io::stdout().write_all(buf);
    let _ = std::io::stdout().flush();
    buf.clear();
}

pub fn out(s: &str) {
    let mut buf = STDOUT.lock().unwrap();
    buf.extend_from_slice(s.as_bytes());
    if buf.len() > 1 << 16 {
        write_out(&mut buf);
    }
}

pub fn out_bytes(s: &[u8]) {
    STDOUT.lock().unwrap().extend_from_slice(s);
}

pub fn flush() {
    write_out(&mut STDOUT.lock().unwrap());
}

pub fn err(s: &str) {
    if std::io::stdout().is_terminal() {
        // Complete lines must appear on the terminal before a later error.
        let mut buf = STDOUT.lock().unwrap();
        let end = buf.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
        let rest = buf.split_off(end);
        write_out(&mut buf);
        *buf = rest;
    }
    let _ = std::io::stderr().write_all(s.as_bytes());
}

/// Exit after flushing our buffered output.
pub fn exit(code: c_int) -> ! {
    if let Ok(mut buf) = STDOUT.lock() {
        write_out(&mut buf);
    }
    std::process::exit(code)
}

/// Format a runtime template with arguments.
#[macro_export]
macro_rules! f {
    ($t:expr $(, $a:expr)* $(,)?) => {
        $crate::tk::fmt::subst(($t).as_ref(), &[$(&$a as &dyn std::fmt::Display),*])
    };
}

/// Print a formatted line to stdout.
#[macro_export]
macro_rules! say {
    ($($a:tt)*) => {{
        let mut s = $crate::f!($($a)*);
        s.push('\n');
        $crate::tk::fmt::out(&s);
    }};
}

/// Print a formatted line to stderr.
#[macro_export]
macro_rules! say_error {
    ($($a:tt)*) => {{
        let mut s = $crate::f!($($a)*);
        s.push('\n');
        $crate::tk::fmt::err(&s);
    }};
}

/// Print a formatted line to stderr and exit with failure.
#[macro_export]
macro_rules! die {
    ($($a:tt)*) => {{
        $crate::say_error!($($a)*);
        $crate::tk::fmt::exit(1)
    }};
}

#[cfg(test)]
mod tests {
    #[test]
    fn positional() {
        assert_eq!(f!("%s, %3$s, %2$d -- %s 100%%", "a", 2, "c", "d"), "a, c, 2 -- d 100");
    }
}
