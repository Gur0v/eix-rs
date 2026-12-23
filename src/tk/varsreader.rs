//! Reader for shell-style key=value declarations as a finite state machine.

use crate::f;
use crate::tk::files::{RECURSE_EXCLUDE, normalize_path, pushback_files};
use crate::tk::fmt::tr;
use crate::tk::strutil::fnmatch;
use std::collections::{BTreeMap, HashSet};
use std::io::Read;

pub type Vars = BTreeMap<String, String>;

/// Only read KEYWORDS and SLOT once, then stop.
pub const ONLY_KEYWORDS_SLOT: u16 = 0x1;
const KEYWORDS_READ: u16 = 0x2;
const SLOT_READ: u16 = 0x4;
/// Allow references to variables
pub const SUBST_VARS: u16 = 0x8;
/// Respect the incremental keys
pub const APPEND_VALUES: u16 = 0x20;
/// Allow the "source" command
pub const ALLOW_SOURCE: u16 = 0x40;
/// Like ALLOW_SOURCE, but the prefix is only a variable name
pub const ALLOW_SOURCE_VARNAME: u16 = 0x80 | ALLOW_SOURCE;
/// Treat escapes like portage does
pub const PORTAGE_ESCAPES: u16 = 0x100;
/// Section format of e.g. repos.conf; the section is appended as :section to the key
pub const PORTAGE_SECTIONS: u16 = 0x200 | PORTAGE_ESCAPES;
/// Allow recursive reading of directories
pub const RECURSE: u16 = 0x400;

const HAVE_READ: u16 = KEYWORDS_READ | SLOT_READ;
const ONLY_HAVE_READ: u16 = ONLY_KEYWORDS_SLOT | HAVE_READ;
const SECTIONS: u16 = 0x200;

#[derive(Clone, Copy, PartialEq)]
enum St {
    JumpNoise,
    AssignKeyValue,
    JumpComment,
    JumpWhitespace,
    FindAssignment,
    EvalValue,
    EvalRead,
    ValueSingleQuote,
    ValueDoubleQuote,
    ValueQuotePortage(u8),
    ValueWhitespace,
    ValueWhitespacePortage,
    EvalSection,
    /// Escape in a value for which the state is given
    Escape(Plain),
    SingleQuoteEscapePortage,
    DoubleQuoteEscapePortage,
    WhitespaceEscapePortage,
    NoiseEscape,
    NoiseQuote(u8),
    Stop,
}

#[derive(Clone, Copy, PartialEq)]
enum Plain {
    Single,
    Double,
    White,
}

#[derive(Default)]
pub struct VarsReader {
    pub vars: Vars,
    /// Patterns for keys whose previous values are prepended to new values.
    pub incremental_keys: &'static [&'static str],
    /// Prefix or variable name used for sourcing
    pub source_prefix: String,
    flags: u16,
    buf: Vec<u8>,
    x: usize,
    key: String,
    sourcecmd: bool,
    value: Vec<u8>,
    section: String,
    sourced: HashSet<String>,
    file_name: String,
    error: Option<String>,
}

fn key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

fn blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

fn section_ref_char(c: u8) -> bool {
    key_char(c) || blank(c) || c == b':'
}

/// Backslash escapes supported by portage
fn portage_escape(c: u8) -> u8 {
    match c {
        b'a' => 7,
        b'b' => 8,
        b'e' => 0x1b,
        b'f' | b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'v' => 0xb,
        c => c,
    }
}

/// Move to the next input, changing to the given state at the end of the buffer.
macro_rules! next {
    ($s:expr) => {
        next!($s, St::Stop)
    };
    ($s:expr, $st:expr) => {
        $s.x += 1;
        if $s.eof() {
            return $st;
        }
    };
}

macro_rules! skip_space {
    ($s:expr) => {
        while blank($s.input()) {
            next!($s);
        }
    };
}

impl VarsReader {
    pub fn new(flags: u16) -> Self {
        VarsReader { flags, ..Default::default() }
    }

    pub fn get(&self, key: &str) -> Option<&String> {
        self.vars.get(key)
    }

    fn eof(&self) -> bool {
        self.x >= self.buf.len()
    }

    fn input(&self) -> u8 {
        self.buf.get(self.x).copied().unwrap_or(0)
    }

    fn has(&self, flags: u16) -> bool {
        self.flags & flags == flags
    }

    fn push_input(&mut self) {
        self.value.push(self.input());
    }

    fn step(&mut self, st: St) -> St {
        match st {
            St::Stop => St::Stop,
            St::JumpNoise => self.jump_noise(),
            St::AssignKeyValue => self.assign_key_value(),
            St::JumpComment => {
                while self.input() != b'\n' {
                    next!(self);
                }
                St::JumpNoise
            }
            St::JumpWhitespace => self.jump_whitespace(),
            St::FindAssignment => self.find_assignment(),
            St::EvalValue => self.eval_value(),
            St::EvalRead => self.eval_read(),
            St::ValueSingleQuote => {
                while !matches!(self.input(), b'\'' | b'\\') {
                    self.push_input();
                    next!(self, St::EvalRead);
                }
                let quote = self.input() == b'\'';
                next!(self, St::EvalRead);
                if quote { St::EvalRead } else { St::Escape(Plain::Single) }
            }
            St::ValueDoubleQuote => {
                while !matches!(self.input(), b'"' | b'\\') {
                    if self.input() == b'$' && self.has(SUBST_VARS) {
                        self.resolve_reference();
                        if self.eof() {
                            return St::EvalRead;
                        }
                        continue;
                    }
                    self.push_input();
                    next!(self, St::EvalRead);
                }
                let quote = self.input() == b'"';
                next!(self, St::EvalRead);
                if quote { St::EvalRead } else { St::Escape(Plain::Double) }
            }
            St::ValueQuotePortage(q) => {
                while self.input() != q && self.input() != b'\\' {
                    if self.resolve_portage() {
                        if self.eof() {
                            return St::EvalRead;
                        }
                        continue;
                    }
                    let c = self.input();
                    self.value.push(if c == b'\n' { b' ' } else { c });
                    next!(self, St::EvalRead);
                }
                let quote = self.input() == q;
                next!(self, St::EvalRead);
                match q {
                    _ if quote => St::EvalRead,
                    b'"' => St::DoubleQuoteEscapePortage,
                    _ => St::SingleQuoteEscapePortage,
                }
            }
            St::ValueWhitespace => self.value_whitespace(),
            St::ValueWhitespacePortage => self.value_whitespace_portage(),
            St::EvalSection => self.eval_section(),
            St::Escape(p) => {
                if self.input() != b'\n' {
                    self.push_input();
                }
                next!(self, St::EvalRead);
                match p {
                    Plain::Single => St::ValueSingleQuote,
                    Plain::Double => St::ValueDoubleQuote,
                    Plain::White => St::ValueWhitespace,
                }
            }
            St::SingleQuoteEscapePortage => {
                let wasnl = self.input() == b'\n';
                if !wasnl {
                    self.value.push(portage_escape(self.input()));
                }
                self.after_escape(wasnl, St::ValueQuotePortage(b'\''))
            }
            St::DoubleQuoteEscapePortage => self.double_quote_escape_portage(),
            St::WhitespaceEscapePortage => self.whitespace_escape_portage(),
            St::NoiseEscape => {
                next!(self);
                St::JumpNoise
            }
            St::NoiseQuote(q) => {
                while self.input() != q && self.input() != b'\\' {
                    next!(self);
                }
                if self.input() == q {
                    next!(self);
                    return St::JumpNoise;
                }
                next!(self);
                next!(self);
                st
            }
        }
    }

    fn jump_noise(&mut self) -> St {
        while !matches!(self.input(), b'#' | b'\n' | b'\'' | b'"' | b'\\') {
            next!(self);
        }
        let c = self.input();
        next!(self);
        match c {
            b'#' => St::JumpComment,
            b'\\' => St::NoiseEscape,
            b'"' | b'\'' => St::NoiseQuote(c),
            _ => St::JumpWhitespace,
        }
    }

    fn assign_key_value(&mut self) -> St {
        let value = String::from_utf8_lossy(&self.value).into_owned();
        if self.sourcecmd {
            self.sourcecmd = false;
            if let Err(e) = self.source(&value) {
                self.error =
                    Some(f!(tr("%s: failed to source %s (%s)"), self.file_name, value, e));
                return St::Stop;
            }
            if self.has(ONLY_HAVE_READ) {
                return St::Stop;
            }
        } else if self.has(ONLY_KEYWORDS_SLOT) {
            match self.key.as_str() {
                "KEYWORDS" => self.flags |= KEYWORDS_READ,
                "SLOT" => self.flags |= SLOT_READ,
                _ => {}
            }
            self.vars.insert(self.key.clone(), value);
            if self.has(HAVE_READ) {
                return St::Stop;
            }
        } else {
            self.vars.insert(format!("{}{}", self.key, self.section), value);
        }
        if self.eof() { St::Stop } else { St::JumpNoise }
    }

    fn jump_whitespace(&mut self) -> St {
        self.sourcecmd = false;
        skip_space!(self);
        let c = self.input();
        if c == b'#' || (c == b';' && self.has(SECTIONS)) {
            next!(self);
            while self.input() != b'\n' {
                next!(self);
            }
            return St::JumpWhitespace;
        }
        if c == b's' || c == b'.' {
            let begin = self.x;
            if c == b's' {
                while self.input().is_ascii_alphabetic() {
                    next!(self);
                }
                if &self.buf[begin..self.x] != b"source" {
                    // A key starting with s is ignored.
                    return St::JumpNoise;
                }
            } else {
                next!(self);
            }
            if self.has(ALLOW_SOURCE) && blank(self.input()) {
                self.sourcecmd = true;
                return St::EvalValue;
            }
            return St::JumpNoise;
        }
        if c == b'[' && self.has(SECTIONS) {
            next!(self);
            return St::EvalSection;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            return St::FindAssignment;
        }
        St::JumpNoise
    }

    fn find_assignment(&mut self) -> St {
        let begin = self.x;
        let mut end = self.x;
        let sections = self.has(SECTIONS);
        loop {
            if key_char(self.input()) {
                next!(self);
                end = self.x;
            } else if sections && blank(self.input()) {
                skip_space!(self);
            } else {
                break;
            }
        }
        if !sections {
            skip_space!(self);
        }
        self.key = String::from_utf8_lossy(&self.buf[begin..end]).into_owned();
        match self.input() {
            b'=' => St::EvalValue,
            b':' if sections => St::EvalValue,
            c if c == b'#' || (c == b';' && sections) => {
                next!(self);
                St::JumpComment
            }
            _ => St::JumpNoise,
        }
    }

    fn eval_value(&mut self) -> St {
        next!(self);
        self.value.clear();
        let portage = self.has(PORTAGE_ESCAPES);
        if portage {
            skip_space!(self);
        }
        let c = self.input();
        match c {
            b'"' | b'\'' | b'#' | b'\\' => {
                next!(self);
            }
            _ => {}
        }
        match c {
            b'"' | b'\'' if portage => St::ValueQuotePortage(c),
            b'"' => St::ValueDoubleQuote,
            b'\'' => St::ValueSingleQuote,
            b'\r' | b'\n' => St::AssignKeyValue,
            b'#' => St::JumpComment,
            b'\\' if portage => St::WhitespaceEscapePortage,
            b'\\' => St::Escape(Plain::White),
            _ if portage => St::ValueWhitespacePortage,
            b'\t' | b' ' => St::JumpNoise,
            _ => St::ValueWhitespace,
        }
    }

    fn eval_read(&mut self) -> St {
        if self.eof() {
            return St::AssignKeyValue;
        }
        let portage = self.has(PORTAGE_ESCAPES);
        let c = self.input();
        match c {
            b'"' | b'\'' | b'\\' => {
                next!(self, St::EvalRead);
            }
            _ => {}
        }
        match c {
            b'"' | b'\'' if portage => St::ValueQuotePortage(c),
            b'"' => St::ValueDoubleQuote,
            b'\'' => St::ValueSingleQuote,
            b'\t' | b'\r' | b'\n' | b' ' | b'#' => St::AssignKeyValue,
            b'\\' if portage => St::WhitespaceEscapePortage,
            b'\\' => St::Escape(Plain::White),
            _ if portage => St::ValueWhitespacePortage,
            b';' | b'|' | b'&' | b')' => St::AssignKeyValue,
            _ => St::ValueWhitespace,
        }
    }

    fn value_whitespace(&mut self) -> St {
        loop {
            match self.input() {
                b' ' | b'\t' | b'\r' | b'\n' | b'#' | b';' | b'|' | b'&' | b')' | b'\\' | b'\''
                | b'"' => return St::EvalRead,
                b'$' if self.has(SUBST_VARS) => {
                    self.resolve_reference();
                    if self.eof() {
                        return St::EvalRead;
                    }
                }
                _ => {
                    self.push_input();
                    next!(self, St::EvalRead);
                }
            }
        }
    }

    fn value_whitespace_portage(&mut self) -> St {
        loop {
            match self.input() {
                b'#' | b' ' | b'\t' | b'\r' | b'\n' | b'\\' | b'\'' | b'"' => return St::EvalRead,
                _ => {}
            }
            if self.resolve_portage() {
                if self.eof() {
                    return St::EvalRead;
                }
                continue;
            }
            self.push_input();
            next!(self, St::EvalRead);
        }
    }

    fn eval_section(&mut self) -> St {
        self.value.clear();
        skip_space!(self);
        loop {
            match self.input() {
                b']' => {
                    if self.value != b"DEFAULT" {
                        self.section = format!(":{}", String::from_utf8_lossy(&self.value));
                    }
                    return St::JumpNoise;
                }
                b'\r' | b'\n' => return St::JumpNoise,
                b'\\' => {
                    next!(self);
                    if self.input() == b'\\' {
                        next!(self);
                        if self.input() == b'\\' {
                            next!(self);
                        }
                        match self.input() {
                            b'\r' | b'\n' => return St::JumpNoise,
                            c => self.value.push(portage_escape(c)),
                        }
                    } else {
                        self.push_input();
                    }
                }
                _ => self.push_input(),
            }
            next!(self);
        }
    }

    /// Any amount of backslashes forbids portage to expand a variable.
    fn after_escape(&mut self, wasnl: bool, st: St) -> St {
        next!(self, St::EvalRead);
        if self.input() == b'$' && !wasnl {
            self.push_input();
            next!(self, St::EvalRead);
        }
        st
    }

    fn double_quote_escape_portage(&mut self) -> St {
        let mut wasnl = false;
        match self.input() {
            b'\n' => wasnl = true,
            b'\\' => {
                next!(self, St::EvalRead);
                match self.input() {
                    b'\n' => wasnl = true,
                    b'\\' => {
                        self.push_input();
                        next!(self, St::EvalRead);
                        match self.input() {
                            b'\\' => {}
                            b'\n' => {
                                self.value.push(b' ');
                                wasnl = true;
                            }
                            c => self.value.push(c),
                        }
                    }
                    c => self.value.push(portage_escape(c)),
                }
            }
            c => self.value.push(portage_escape(c)),
        }
        self.after_escape(wasnl, St::ValueQuotePortage(b'"'))
    }

    fn whitespace_escape_portage(&mut self) -> St {
        match self.input() {
            b'\n' => {}
            b'\\' => {
                next!(self, St::EvalRead);
                match self.input() {
                    b'\\' => {
                        next!(self, St::EvalRead);
                    }
                    b'\r' | b'\n' => self.value.push(b'\\'),
                    _ => {}
                }
                match self.input() {
                    b'\r' | b'\n' => {}
                    c => self.value.push(portage_escape(c)),
                }
            }
            c => self.value.push(c),
        }
        self.after_escape(false, St::ValueWhitespacePortage)
    }

    fn var_append(&mut self, begin: usize, end: usize) {
        if begin == end {
            return;
        }
        let name = String::from_utf8_lossy(&self.buf[begin..end]).into_owned();
        let in_section = (!self.section.is_empty())
            .then(|| self.vars.get(&format!("{name}{}", self.section)))
            .flatten();
        if let Some(v) = in_section.or_else(|| self.vars.get(&name)) {
            self.value.extend_from_slice(v.as_bytes());
        }
    }

    /// Resolve a reference at the current position if portage would do this.
    fn resolve_portage(&mut self) -> bool {
        match self.input() {
            b'$' if self.has(SUBST_VARS) => self.resolve_reference(),
            b'%' if self.has(SUBST_VARS | SECTIONS) => self.resolve_section_reference(),
            _ => return false,
        }
        true
    }

    /// Resolve $var or ${var}; a broken reference is treated as a literal $.
    fn resolve_reference(&mut self) {
        let backup = self.x;
        if self.try_reference().is_none() {
            self.x = backup;
            self.push_input();
            self.x += 1;
        }
    }

    fn advance(&mut self) -> Option<()> {
        self.x += 1;
        (!self.eof()).then_some(())
    }

    fn try_reference(&mut self) -> Option<()> {
        self.advance()?;
        let brace = self.input() == b'{';
        if brace {
            self.advance()?;
        }
        let begin = self.x;
        if self.has(SECTIONS) {
            if !brace {
                return None;
            }
            while section_ref_char(self.input()) {
                self.advance()?;
            }
        } else {
            while !self.eof() && key_char(self.input()) {
                self.x += 1;
            }
        }
        if brace && self.input() != b'}' {
            return None;
        }
        self.var_append(begin, self.x);
        self.x += brace as usize;
        Some(())
    }

    /// Resolve %(var)s
    fn resolve_section_reference(&mut self) {
        let backup = self.x;
        if self.try_section_reference().is_none() {
            self.x = backup;
            self.push_input();
            self.x += 1;
        }
    }

    fn try_section_reference(&mut self) -> Option<()> {
        self.advance()?;
        if self.input() != b'(' {
            return None;
        }
        self.advance()?;
        let begin = self.x;
        while section_ref_char(self.input()) {
            self.advance()?;
        }
        let end = self.x;
        if self.input() != b')' {
            self.advance()?;
        }
        self.advance()?;
        if self.input() != b's' {
            return None;
        }
        self.var_append(begin, end);
        self.x += 1;
        Some(())
    }

    fn run(&mut self) -> Result<(), String> {
        self.sourcecmd = false;
        self.x = 0;
        self.section.clear();
        self.error = None;
        let mut st = St::JumpWhitespace;
        while st != St::Stop {
            st = self.step(st);
        }
        self.error.take().map_or(Ok(()), Err)
    }

    fn parse(&mut self) -> Result<(), String> {
        if !self.has(APPEND_VALUES) {
            return self.run();
        }
        let keys = self.incremental_keys;
        let mut incremental = Vec::new();
        for (k, v) in &mut self.vars {
            if !v.is_empty() && keys.iter().any(|p| fnmatch(p, k)) {
                incremental.push((k.clone(), std::mem::take(v)));
            }
        }
        let ret = self.run();
        for (k, mut old) in incremental {
            let v = self.vars.entry(k).or_default();
            if !v.is_empty() {
                old.push('\n');
                old.push_str(v);
            }
            *v = old;
        }
        ret
    }

    /// Read from memory instead of a file.
    pub fn readmem(&mut self, buffer: &[u8]) -> Result<(), String> {
        self.buf = buffer.to_vec();
        if self.buf.is_empty() { Ok(()) } else { self.parse() }
    }

    pub fn read(&mut self, filename: &str, noexist_ok: bool) -> Result<(), String> {
        if self.has(RECURSE)
            && let Some(files) =
                pushback_files(&format!("{filename}/"), RECURSE_EXCLUDE, 3, true, true)
        {
            return files.iter().try_for_each(|f| self.read(f, false));
        }
        let mut file = match std::fs::File::open(filename) {
            Ok(f) => f,
            Err(_) if noexist_ok => return Ok(()),
            Err(_) => return Err(f!(tr("cannot read file %s"), filename)),
        };
        self.buf.clear();
        file.read_to_end(&mut self.buf).map_err(|_| f!(tr("cannot map file %s"), filename))?;
        if self.buf.is_empty() {
            return Ok(());
        }
        self.file_name = filename.to_string();
        let truename = normalize_path(filename, false, false);
        if !self.sourced.insert(truename.clone()) {
            return Err(f!(tr("recursively sourced file %s"), truename));
        }
        let r = self.parse();
        self.sourced.remove(&truename);
        r
    }

    /// Read a file using a new instance with the same settings (except for APPEND_VALUES).
    fn source(&mut self, filename: &str) -> Result<(), String> {
        if filename.is_empty() {
            return Err(String::new());
        }
        let mut prefix = String::new();
        if !filename.starts_with('/') {
            if let Some(i) = self.file_name.rfind('/') {
                prefix = self.file_name[..=i].to_string();
            } else {
                prefix.clone_from(&self.source_prefix);
                if self.has(ALLOW_SOURCE_VARNAME)
                    && let Some(v) = self.vars.get(&self.source_prefix)
                {
                    prefix.clone_from(v);
                }
                if !prefix.ends_with('/') {
                    prefix.push('/');
                }
            }
        } else if self.has(ALLOW_SOURCE_VARNAME) {
            prefix = self.vars.get(&self.source_prefix).unwrap_or(&self.source_prefix).clone();
        } else {
            prefix.clone_from(&self.source_prefix);
        }
        let mut child = VarsReader {
            flags: self.flags & !APPEND_VALUES,
            incremental_keys: self.incremental_keys,
            source_prefix: self.source_prefix.clone(),
            vars: std::mem::take(&mut self.vars),
            sourced: std::mem::take(&mut self.sourced),
            ..Default::default()
        };
        let r = child.read(&(prefix + filename), false);
        self.vars = child.vars;
        self.sourced = child.sourced;
        self.flags |= child.flags & HAVE_READ;
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(flags: u16, text: &str) -> Vars {
        let mut r = VarsReader::new(flags);
        r.readmem(text.as_bytes()).unwrap();
        r.vars
    }

    #[test]
    fn shell() {
        let v = read(SUBST_VARS, "A=1 # x\nB=\"${A}2 $A\"'3'\nexport\n  C=a\\ b;\nD=\"${A\"\nE='$A'");
        let get = |k: &str| v[k].as_str();
        assert_eq!((get("A"), get("B"), get("C")), ("1", "12 13", "a b"));
        assert_eq!((get("D"), get("E")), ("${A", "$A"));
    }

    #[test]
    fn sections() {
        let v = read(
            PORTAGE_SECTIONS | SUBST_VARS,
            "[DEFAULT]\nmain-repo = gentoo\n[x]\nlocation = /a\n; c\nother = %(location)s/b\n",
        );
        assert_eq!(v["main-repo"], "gentoo");
        assert_eq!(v["other:x"], "/a/b");
    }

    #[test]
    fn stops_early() {
        let v = read(ONLY_KEYWORDS_SLOT, "SLOT=\"0\"\nKEYWORDS=\"~amd64\"\nX=1\n");
        assert_eq!(v.len(), 2);
    }
}
