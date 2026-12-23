//! The configuration of the eix programs

mod defaults;

use crate::config::{EIX_PREFIX_DEFAULT, SYSCONFDIR};
use crate::portage::settings::PortageSettings;
use crate::tk::files::get_geometry;
use crate::tk::fmt::{out, tr, trp};
use crate::tk::parseerror::ParseError;
use crate::tk::strutil::{DOUBLEQUOTES, SPACES, atou, escape_string, split, unescape_string};
use crate::tk::varsreader::{ALLOW_SOURCE_VARNAME, RECURSE, SUBST_VARS, Vars, VarsReader};
use crate::{die, f, say, say_error};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    String,
    PrefixString,
    Integer,
    Boolean,
    Local,
}

#[derive(Clone, Copy, PartialEq)]
pub enum LocalMode {
    Default,
    Local,
    NonLocal,
}

/// The tests for redundancy, each member being a combination of version::red::*
#[derive(Clone, Copy, Default)]
pub struct RedAtom {
    /// Do we search for the redundancy
    pub red: u32,
    /// Test for some or all occurrences
    pub all: u32,
    /// Test everywhere or only (un-)installed
    pub spc: u32,
    /// If spc: Only installed or un-installed
    pub ins: u32,
    /// Test only if there is none/some version installed
    pub only: u32,
    /// If only: Only installed or not installed
    pub oins: u32,
}

struct Entry {
    kind: Kind,
    key: String,
    value: String,
    local_value: String,
    description: &'static str,
}

const PREFIXES: [&str; 4] = ["EIX_", "DIFF_", "UPDATE_", "DROP_"];

pub struct EixRc {
    pub eprefixconf: String,
    /// The substitute for * in delayed references
    prefix: &'static str,
    main_map: RefCell<HashMap<String, String>>,
    file_vars: Vars,
    entries: RefCell<Vec<Entry>>,
    prefix_keys: HashSet<&'static str>,
}

#[derive(Clone, Copy, PartialEq)]
enum Type {
    Variable,
    IfTrue,
    IfFalse,
    IfNonempty,
    IfEmpty,
    Else,
    Fi,
    Quote,
}

/// A delayed reference in a string
struct Delayed {
    kind: Type,
    pos: usize,
    len: usize,
    name: String,
    star: bool,
    escape: bool,
    append: Option<String>,
}

type Error = (String, String);

pub fn getenv(key: &str) -> Option<String> {
    std::env::var_os(key).map(|s| s.to_string_lossy().into_owned())
}

pub fn istrue(s: &str) -> bool {
    !matches!(
        s.as_bytes(),
        [] | [b'N' | b'n' | b'f' | b'F', ..] | [b'o' | b'O', b'f' | b'F', ..] | [b'0' | b'-']
    )
}

/// Whether s contains the lowercase pattern, ignoring the case
fn casecontains(s: &str, pattern: &str) -> bool {
    s.to_ascii_lowercase().contains(pattern)
}

fn is_translated(key: &str) -> bool {
    key.starts_with("I18N_")
        || ["CHAR_UPGRADE", "CHAR_DOWNGRADE", "CHAR_INSTALLED", "DIFF_CHAR_NEW"].contains(&key)
}

fn translated_description(e: &Entry) -> String {
    let context = match e.key.as_str() {
        "FORMAT_VERSION_ETCAT" => "VERSION_ETCAT",
        "I18N_REQUIRED_USE" => "I18N_IUSE",
        key => key,
    };
    trp(context, e.description)
}

fn find_delayed(s: &str, mut pos: usize) -> Option<Delayed> {
    let b = s.as_bytes();
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    loop {
        pos += s.get(pos..)?.find("%{")?;
        let mut i = pos + 2;
        let simple = |kind| Delayed {
            kind,
            pos,
            len: 3,
            name: String::new(),
            star: false,
            escape: false,
            append: None,
        };
        let kind = match b.get(i)? {
            b'}' => return Some(simple(Type::Fi)),
            b'%' => return Some(simple(Type::Quote)),
            c @ (b'?' | b'!') => {
                i += 1;
                let double = *b.get(i)? == b'?';
                if double {
                    i += 1;
                    b.get(i)?;
                }
                match (c, double) {
                    (b'?', false) => Type::IfTrue,
                    (b'?', true) => Type::IfNonempty,
                    (_, false) => Type::IfFalse,
                    (_, true) => Type::IfEmpty,
                }
            }
            _ => Type::Variable,
        };
        let mut d = Delayed { kind, ..simple(kind) };
        loop {
            match at(i) {
                b'*' => d.star = true,
                b'\\' => d.escape = true,
                _ => break,
            }
            i += 1;
        }
        let start = i;
        while at(i).is_ascii_alphanumeric() || at(i) == b'_' {
            i += 1;
            b.get(i)?;
        }
        let mut end = i;
        match at(i) {
            b',' | b';' if kind == Type::Variable => match s[i..].find('}') {
                Some(j) => {
                    end += j;
                    d.append = Some(s[i..end].to_string());
                }
                None => {
                    pos += 2;
                    continue;
                }
            },
            b'}' => {}
            _ => {
                pos += 2;
                continue;
            }
        }
        d.len = end + 1 - pos;
        if s[pos + 2..end].eq_ignore_ascii_case("else") {
            d.kind = Type::Else;
        } else if i == start {
            pos += 2;
            continue;
        }
        d.name = s[start..i].to_string();
        return Some(d);
    }
}

fn override_by_env(m: &mut Vars) {
    for (key, value) in m {
        if let Some(v) = getenv(key) {
            *value = v;
        }
    }
}

/// Handle the condition d whose result is known: remove the inappropriate branch.
fn resolve_condition(value: &mut String, d: &Delayed, result: bool) -> Result<(), String> {
    let mut skip = d.pos;
    let mut delete_from = None;
    if result {
        value.replace_range(skip..skip + d.len, "");
    } else {
        delete_from = Some(skip);
        skip += d.len;
    }
    let mut got_else = false;
    let mut count = 0;
    loop {
        let Some(n) = find_delayed(value, skip) else {
            return Err(tr("IF without FI"));
        };
        skip = n.pos + n.len;
        match n.kind {
            Type::Fi if count != 0 => count -= 1,
            Type::Fi => {
                value.replace_range(delete_from.unwrap_or(n.pos)..skip, "");
                return Ok(());
            }
            Type::Else if count == 0 => {
                if got_else {
                    return Err(tr("double ELSE"));
                }
                got_else = true;
                let from = delete_from.unwrap_or(n.pos);
                value.replace_range(from..skip, "");
                skip = from;
                delete_from = if result { Some(from) } else { None };
            }
            // As in the original, tests for emptiness are not counted.
            Type::IfTrue | Type::IfFalse => count += 1,
            _ => {}
        }
    }
}

impl EixRc {
    /// Read the configuration
    pub fn new(prefix: &'static str) -> Self {
        let mut rc = EixRc {
            eprefixconf: String::new(),
            prefix,
            main_map: RefCell::default(),
            file_vars: Vars::new(),
            entries: RefCell::default(),
            prefix_keys: HashSet::new(),
        };
        let mut entries = Vec::new();
        for (kind, key, value, description) in defaults::DEFAULTS {
            if *kind == Kind::PrefixString {
                rc.prefix_keys.insert(key);
            }
            let mut value = value.concat();
            if is_translated(key) {
                value = trp(key, &value);
            }
            let value = rc.modify_value(value, key);
            let (kind, key, local_value) = (*kind, key.to_string(), String::new());
            entries.push(Entry { kind, key, value, local_value, description });
        }
        rc.entries = RefCell::new(entries);
        rc.read();
        rc
    }

    fn read(&mut self) {
        let from = |name| getenv(name).map(|v| (v, name));
        let (eprefixconf, name) = from("EIX_PREFIX")
            .or_else(|| from("PORTAGE_CONFIGROOT"))
            .unwrap_or((EIX_PREFIX_DEFAULT.to_string(), "EIX_PREFIX"));
        self.eprefixconf = self.modify_value(eprefixconf, name);
        let mut delayed = self.read_undelayed();
        let keys: Vec<_> = self.entries.borrow().iter().map(|e| e.key.clone()).collect();
        for key in keys {
            self.resolve_delayed(&key, &mut delayed);
        }
        self.eprefixconf = self.get("PORTAGE_CONFIGROOT");
    }

    pub fn get(&self, key: &str) -> String {
        if let Some(v) = self.get_known(key) {
            return v;
        }
        // The variable is only set in a config file or in the environment.
        let mut delayed = HashSet::new();
        self.join_key(key, &mut delayed, true, None);
        self.resolve_delayed(key, &mut delayed);
        self.get_known(key).unwrap_or_default()
    }

    fn get_known(&self, key: &str) -> Option<String> {
        self.main_map.borrow().get(key).cloned()
    }

    pub fn get_nonempty(&self, key: &str) -> Option<String> {
        self.get_known(key).filter(|v| !v.is_empty())
    }

    pub fn get_bool(&self, key: &str) -> bool {
        istrue(&self.get(key))
    }

    pub fn get_integer(&self, key: &str) -> u32 {
        atou(&self.get(key)) as u32
    }

    /// Return -1, -2, ... if the value contains the corresponding text; otherwise a boolean.
    pub fn get_bool_text(&self, key: &str, texts: &[&str]) -> i32 {
        let s = self.get(key);
        match texts.iter().position(|t| casecontains(&s, t)) {
            Some(i) => -1 - i as i32,
            None => istrue(&s) as i32,
        }
    }

    pub fn get_local_mode(&self, key: &str) -> LocalMode {
        let s = self.get(key);
        let nonlocal = ["non-local", "nonlocal", "global", "original"];
        if s.starts_with('-') || nonlocal.iter().any(|t| casecontains(&s, t)) {
            LocalMode::NonLocal
        } else if s.starts_with('+') || casecontains(&s, "local") {
            LocalMode::Local
        } else {
            LocalMode::Default
        }
    }

    pub fn get_redundant_flags(&self, key: &str, kind: u32, p: &mut (RedAtom, RedAtom)) {
        let value = self.get(key);
        let a = split(&value);
        let ok = (|| {
            red_atom(a.first()?, kind, &mut p.0)?;
            let Some(second) = a.get(1) else {
                p.1.only &= !kind;
                p.1.red &= !kind;
                return Some(());
            };
            let or = second.eq_ignore_ascii_case("or") || second == "||" || second == "|";
            // As in the original, the word "or" itself is (unsuccessfully) parsed.
            a.get(if or { 2 } else { 1 })?;
            red_atom(second, kind, &mut p.0)?;
            (a.len() == if or { 3 } else { 2 }).then_some(())
        })();
        if ok.is_none() {
            say_error!(
                tr("%s has unknown value \"%s\"\n\tassuming value \"all-installed\" instead."),
                key,
                value
            );
            red_atom("all-installed", kind, &mut p.0);
            p.1.only &= !kind;
            p.1.red &= !kind;
        }
    }

    fn modify_value(&self, value: String, key: &str) -> String {
        if value == "/" && self.prefix_keys.contains(key) { String::new() } else { value }
    }

    fn resolve_delayed(&self, key: &str, delayed: &mut HashSet<String>) {
        if let Err((text, var)) = self.resolve_recurse(key, &mut HashSet::new(), delayed) {
            die!(tr("fatal config error: %s in delayed substitution of %s"), text, var);
        }
    }

    fn resolve_recurse(
        &self,
        key: &str,
        visited: &mut HashSet<String>,
        delayed: &mut HashSet<String>,
    ) -> Result<String, Error> {
        let mut value = self.get_known(key).unwrap_or_default();
        let fail = |text: String| (text, key.to_string());
        if delayed.contains(key) {
            let mut pos = 0;
            while let Some(mut d) = find_delayed(&value, pos) {
                pos = d.pos;
                match d.kind {
                    Type::Fi => return Err(fail(tr("FI without IF"))),
                    Type::Else => return Err(fail(tr("ELSE without IF"))),
                    Type::Quote => {
                        // The original drops also everything which follows.
                        pos += d.len - 1;
                        value.truncate(pos);
                        continue;
                    }
                    _ => {}
                }
                if !visited.insert(key.to_string()) {
                    return Err(fail(tr("self-reference")));
                }
                if d.star {
                    d.name.insert_str(0, self.prefix);
                }
                let mut s = self.resolve_recurse(&d.name, visited, delayed)?;
                visited.remove(key);
                if d.escape {
                    s = escape_string(&s, SPACES);
                }
                if let Some(append) = &d.append {
                    s = s.replace('|', &format!("{append}|")) + append;
                }
                let result = match d.kind {
                    Type::IfTrue => istrue(&s),
                    Type::IfFalse => !istrue(&s),
                    Type::IfEmpty => s.is_empty(),
                    Type::IfNonempty => !s.is_empty(),
                    _ => {
                        value.replace_range(pos..pos + d.len, &s);
                        pos += s.len();
                        continue;
                    }
                };
                resolve_condition(&mut value, &d, result).map_err(fail)?;
            }
            delayed.remove(key);
        }
        let value = self.modify_value(value, key);
        self.main_map.borrow_mut().insert(key.to_string(), value.clone());
        Ok(value)
    }

    /// Create main_map with all variables (including all values required by delayed references).
    /// Return the keys which need a delayed substitution.
    fn read_undelayed(&mut self) -> HashSet<String> {
        let mut rc = VarsReader::new(SUBST_VARS | ALLOW_SOURCE_VARNAME | RECURSE);
        let entries = self.entries.get_mut();
        rc.vars = entries.iter().map(|e| (e.key.clone(), e.value.clone())).collect();
        override_by_env(&mut rc.vars);
        rc.source_prefix = "EIXRC_SOURCE".to_string();
        let files = match getenv("EIXRC") {
            Some(file) => vec![file],
            None => {
                let system = format!("{}{SYSCONFDIR}/eixrc", self.eprefixconf);
                let user = getenv("HOME").map(|home| home + "/.eixrc");
                [system].into_iter().chain(user).collect()
            }
        };
        for file in files {
            if let Err(e) = rc.read(&file, true) {
                die!("%s", e);
            }
        }
        self.file_vars = rc.vars;
        override_by_env(&mut self.file_vars);
        let auto = |s: &str| s.is_empty() || s == "auto";
        if auto(&self.file_vars["WIDETERM"]) {
            let columns = &self.file_vars["COLUMNS"];
            let columns = if auto(columns) {
                get_geometry().map(|g| u64::from(g.1))
            } else {
                Some(atou(columns))
            };
            let wide = columns.map_or(String::new(), |c| (c > 80).to_string());
            self.file_vars.insert("WIDETERM".to_string(), wide);
        }
        // Set new values as default and for printing with --dump.
        let mut original = HashSet::new();
        for e in self.entries.borrow_mut().iter_mut() {
            let value = self.modify_value(self.file_vars[&e.key].clone(), &e.key);
            self.file_vars.insert(e.key.clone(), value.clone());
            e.local_value = value;
            original.insert(e.key.clone());
        }
        let mut delayed = HashSet::new();
        for (_, key, ..) in defaults::DEFAULTS {
            self.join_key(key, &mut delayed, false, Some(&original));
        }
        delayed
    }

    /// Recursively join key and its delayed references to main_map and entries
    fn join_key(
        &self,
        key: &str,
        delayed: &mut HashSet<String>,
        add_entry: bool,
        exclude: Option<&HashSet<String>>,
    ) {
        let value = self.file_vars.get(key).cloned().or_else(|| getenv(key));
        let value = self.modify_value(value.unwrap_or_default(), key);
        self.main_map.borrow_mut().insert(key.to_string(), value.clone());
        if add_entry && exclude.is_none_or(|e| !e.contains(key)) {
            self.entries.borrow_mut().push(Entry {
                kind: Kind::Local,
                key: key.to_string(),
                value: String::new(),
                local_value: value.clone(),
                description: "",
            });
        }
        let mut pos = 0;
        while let Some(d) = find_delayed(&value, pos) {
            pos = d.pos + d.len;
            delayed.insert(key.to_string());
            if !matches!(d.kind, Type::Variable | Type::IfTrue | Type::IfFalse) {
                continue;
            }
            let prefixes = if d.star { &PREFIXES[..] } else { &[""] };
            for prefix in prefixes {
                let name = format!("{prefix}{}", d.name);
                if !self.main_map.borrow().contains_key(&name) {
                    self.join_key(&name, delayed, true, exclude);
                }
            }
        }
    }

    pub fn dump_defaults(&self, use_defaults: bool) {
        let message = if use_defaults {
            tr("was locally changed to:")
        } else {
            tr("changed locally, default was:")
        };
        let as_comment = |s: &str| s.replace('\n', "\n# ");
        for e in self.entries.borrow().iter() {
            let kind = match e.kind {
                Kind::Boolean => "BOOLEAN",
                Kind::String => "STRING",
                Kind::PrefixString => "PREFIXSTRING",
                Kind::Integer => "INTEGER",
                Kind::Local => "",
            };
            let value = escape_string(&e.local_value, DOUBLEQUOTES);
            let default = escape_string(&e.value, DOUBLEQUOTES);
            if e.kind == Kind::Local {
                say!("# %s\n%s=\"%s\"\n", tr("locally added:"), e.key, value);
                continue;
            }
            let (output, comment) =
                if use_defaults { (&default, &value) } else { (&value, &default) };
            let description = as_comment(&translated_description(e));
            say!("# %s\n# %s\n%s=\"%s\"", kind, description, e.key, output);
            if default == value {
                out("\n");
            } else {
                say!("# %s\n# %s=\"%s\"\n", message, e.key, as_comment(comment));
            }
        }
    }

    pub fn known_vars(&self) {
        let parse_error = ParseError { tacit: true };
        let ps = PortageSettings::new(self, parse_error, false, true, false);
        let main_map = self.main_map.borrow();
        for key in main_map.keys().chain(ps.vars.keys()).collect::<BTreeSet<_>>() {
            say!("%s", key);
        }
    }

    pub fn print_var(&self, key: &str) -> bool {
        let mut append = self.get("PRINT_APPEND");
        unescape_string(&mut append);
        let known = if key == "PORTDIR" { None } else { self.get_known(key) };
        let value = known.or_else(|| {
            let parse_error = ParseError { tacit: true };
            let ps = PortageSettings::new(self, parse_error, false, true, false);
            ps.vars.get(key).cloned()
        });
        if let Some(v) = &value {
            out(&f!("%s%s", v, append));
        }
        value.is_some()
    }
}

fn red_atom(s: &str, kind: u32, r: &mut RedAtom) -> Option<()> {
    fn set(m: &mut u32, kind: u32, on: bool) {
        *m = if on { *m | kind } else { *m & !kind };
    }
    r.only &= !kind;
    let mut s = s;
    if let Some(rest) = s.strip_prefix(['+', '-']) {
        r.only |= kind;
        set(&mut r.oins, kind, s.starts_with('+'));
        s = rest;
    }
    if casecontains(s, "no") || casecontains(s, "false") {
        r.red &= !kind;
        return Some(());
    }
    let all = casecontains(s, "all");
    // "installed" contains "all", so the original treats some-installed like all-installed.
    if !all && !casecontains(s, "some") {
        return None;
    }
    r.red |= kind;
    set(&mut r.all, kind, all);
    let installed = casecontains(s, "installed");
    set(&mut r.spc, kind, installed);
    if installed {
        set(&mut r.ins, kind, !casecontains(s, "un"));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed() {
        let d = find_delayed("%{ x%{?*A_1}", 0).unwrap();
        assert!(d.kind == Type::IfTrue && d.star && d.name == "A_1" && (d.pos, d.len) == (4, 8));
        let d = find_delayed("a%{\\B,;x}", 0).unwrap();
        assert!(d.escape && d.name == "B" && d.append.as_deref() == Some(",;x") && d.len == 8);
        assert!(find_delayed("%{Else}", 0).unwrap().kind == Type::Else);
        assert!(find_delayed("%{}", 0).unwrap().kind == Type::Fi);
        assert!(find_delayed("%{abc", 0).is_none());
    }

    #[test]
    fn condition() {
        for (result, expected) in [(true, "xaz"), (false, "xb%{?D}c%{}z")] {
            let mut s = "x%{?A}a%{else}b%{?D}c%{}%{}z".to_string();
            let d = find_delayed(&s, 0).unwrap();
            resolve_condition(&mut s, &d, result).unwrap();
            assert_eq!(s, expected);
        }
    }
}
