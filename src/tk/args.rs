//! Command line argument parsing.

use crate::die;
use crate::tk::fmt::tr;
use std::cell::{Cell, RefCell};

type Str = RefCell<Option<String>>;

/// What to do with an option. Everything except the Keep* variants is removed
/// from the argument list and stored in the referenced variable.
#[derive(Clone, Copy)]
pub enum Kind<'a> {
    True(&'a Cell<bool>),
    False(&'a Cell<bool>),
    Flip(&'a Cell<bool>),
    Str(&'a Str),
    StrList(&'a RefCell<Vec<String>>),
    PairList(&'a RefCell<Vec<(String, String)>>),
    Keep,
    KeepStr,
    KeepStrOpt,
}

impl Kind<'_> {
    fn numargs(&self) -> u32 {
        match self {
            Kind::Str(_) | Kind::StrList(_) | Kind::KeepStr | Kind::KeepStrOpt => 1,
            Kind::PairList(_) => 2,
            _ => 0,
        }
    }
}

/// Options without a long name have an empty one; long-only options use numbers above 255.
#[derive(Clone, Copy)]
pub struct Opt<'a> {
    pub long: &'static str,
    pub short: i32,
    pub kind: Kind<'a>,
}

pub const fn opt<'a>(long: &'static str, short: i32, kind: Kind<'a>) -> Opt<'a> {
    Opt { long, short, kind }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Param {
    Arg(String),
    Opt(i32),
}

fn lookup_longopt<'t>(long: &'t str, table: &[Opt]) -> (i32, Option<&'t str>, u32) {
    for o in table.iter().filter(|o| !o.long.is_empty()) {
        let Some(next) = long.strip_prefix(o.long) else { continue };
        let num = o.kind.numargs();
        if next.is_empty() {
            return (o.short, None, num);
        }
        if let Some(arg) = next.strip_prefix('=') {
            if num == 0 {
                die!(tr("Option --%s must not have argument but has %s"), o.long, arg);
            }
            return (o.short, Some(arg), num - 1);
        }
    }
    die!(tr("unknown option --%s"), long)
}

/// Parse the arguments (without the program name).
pub fn read_args(argv: &[String], table: &[Opt]) -> Vec<Param> {
    let mut params = Vec::with_capacity(argv.len());
    let mut seen_escape = false;
    let mut remain = 0;
    for a in argv {
        if seen_escape || remain != 0 {
            params.push(Param::Arg(a.clone()));
            remain = u32::saturating_sub(remain, 1);
        } else if a == "--" {
            seen_escape = true;
        } else if a == "-" || !a.starts_with('-') {
            params.push(Param::Arg(a.clone()));
        } else if a.starts_with("---") {
            params.push(Param::Arg(a[2..].to_string()));
        } else if let Some(long) = a.strip_prefix("--") {
            let (short, arg, r) = lookup_longopt(long, table);
            remain = r;
            params.push(Param::Opt(short));
            if let Some(arg) = arg {
                params.push(Param::Arg(arg.to_string()));
            }
        } else {
            for (i, c) in a.char_indices().skip(1) {
                if remain != 0 {
                    params.push(Param::Arg(a[i..].to_string()));
                    remain -= 1;
                    break;
                }
                let Some(o) = table.iter().find(|o| c.is_ascii() && o.short == c as i32) else {
                    die!(tr("unknown option -%s"), c);
                };
                params.push(Param::Opt(o.short));
                remain = o.kind.numargs();
            }
        }
    }
    fold(params, table)
}

fn fold(params: Vec<Param>, table: &[Opt]) -> Vec<Param> {
    let mut out = Vec::with_capacity(params.len());
    let mut it = params.into_iter();
    while let Some(p) = it.next() {
        let Param::Opt(n) = p else {
            out.push(p);
            continue;
        };
        let Some(o) = table.iter().find(|o| o.short == n) else {
            out.push(p);
            continue;
        };
        let mut arg = |optional: bool, msg: &str| match it.next() {
            Some(Param::Arg(a)) => a,
            _ if optional => String::new(),
            _ => die!(tr(msg), o.long),
        };
        const FIRST: &str = "missing parameter to --%s";
        const SECOND: &str = "missing second parameter to --%s";
        match o.kind {
            Kind::True(b) => b.set(true),
            Kind::False(b) => b.set(false),
            Kind::Flip(b) => b.set(!b.get()),
            Kind::Str(s) => *s.borrow_mut() = Some(arg(false, FIRST)),
            Kind::StrList(v) => v.borrow_mut().push(arg(false, FIRST)),
            Kind::PairList(v) => {
                let first = arg(false, FIRST);
                v.borrow_mut().push((first, arg(false, SECOND)));
            }
            Kind::Keep => out.push(p),
            Kind::KeepStr => {
                out.push(p);
                out.push(Param::Arg(arg(false, FIRST)));
            }
            Kind::KeepStrOpt => {
                out.push(p);
                if let Some(a) = it.next() {
                    out.push(a);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed() {
        let v = Cell::new(false);
        let s = RefCell::new(None);
        let table =
            [opt("verbose", 'v' as i32, Kind::Flip(&v)), opt("file", 'f' as i32, Kind::Str(&s)), opt("and", 'a' as i32, Kind::Keep)];
        let args: Vec<String> =
            ["-vfx", "a", "--and", "---b", "--", "-v"].iter().map(|s| s.to_string()).collect();
        let p = read_args(&args, &table);
        assert!(v.get());
        assert_eq!(s.borrow().as_deref(), Some("x"));
        let arg = |s: &str| Param::Arg(s.to_string());
        assert_eq!(p, [arg("a"), Param::Opt('a' as i32), arg("-b"), arg("-v")]);
    }
}
