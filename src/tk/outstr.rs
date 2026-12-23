//! Strings which know their width on the terminal.

use crate::tk::fmt::out;
use crate::tk::strutil::{atou, get_escape, is_numeric, utf8size};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputString {
    string: String,
    /// apparent size (within the line in absolute mode)
    size: usize,
    /// (position, preceding size, column); column 0 means a tab
    insert: Vec<(usize, usize, usize)>,
    /// whether the string is known to start from the beginning of a line
    absolute: bool,
}

impl From<&str> for OutputString {
    fn from(s: &str) -> Self {
        let mut r = OutputString::default();
        r.append_smart(s);
        r
    }
}

impl OutputString {
    /// size: the number of visible characters
    pub fn with_size(s: &str, size: usize) -> Self {
        OutputString { string: s.to_string(), size, ..Default::default() }
    }

    pub fn one() -> Self {
        OutputString::with_size("1", 1)
    }

    pub fn is_empty(&self) -> bool {
        self.string.is_empty() && self.insert.is_empty()
    }

    pub fn as_str(&self) -> &str {
        &self.string
    }

    pub fn is_equal(&self, t: &OutputString) -> bool {
        self.string == t.string && self.insert == t.insert
    }

    pub fn append_column(&mut self, s: usize) {
        if !self.absolute {
            self.insert.push((self.string.len(), self.size, s));
        } else if self.size < s {
            self.string.extend(std::iter::repeat_n(' ', s - self.size));
            self.size = s;
        }
    }

    /// Handle the escape after the backslash at the beginning of s; returns its length.
    pub fn append_escape(&mut self, s: &str) -> usize {
        if let Some(r) = s.strip_prefix("C<")
            && let Some((num, _)) = r.split_once('>')
            && is_numeric(num)
        {
            let column = atou(num) as usize;
            if column > 0 {
                self.append_column(column);
            }
            return num.len() + 3;
        }
        let c = s.chars().next().unwrap_or('\0');
        self.append_char(get_escape(c));
        if s.is_empty() { 0 } else { c.len_utf8() }
    }

    pub fn append_char(&mut self, c: char) {
        match c {
            '\u{7}' | '\u{8}' => {}
            '\n' | '\r' => {
                self.size = 0;
                self.absolute = true;
            }
            '\t' if self.absolute => self.size += 8 - self.size % 8,
            '\t' => self.insert.push((self.string.len(), self.size, 0)),
            _ => self.size += 1,
        }
        self.string.push(c);
    }

    /// Append a string of s visible characters without tabs or newlines.
    pub fn append_sized(&mut self, t: &str, s: usize) {
        self.string.push_str(t);
        self.size += s;
    }

    pub fn append_smart(&mut self, t: &str) {
        if t.contains(['\u{7}', '\u{8}', '\n', '\r', '\t']) {
            t.chars().for_each(|c| self.append_char(c));
        } else {
            self.append_sized(t, utf8size(t));
        }
    }

    pub fn append(&mut self, a: &OutputString) {
        if a.is_empty() {
            return;
        }
        if a.absolute {
            self.absolute = true;
            self.size = a.size;
        } else if self.absolute {
            a.print_to(&mut self.string, &mut self.size);
            return;
        } else {
            let (len, size) = (self.string.len(), self.size);
            self.insert.extend(a.insert.iter().map(|&(p, s, c)| (p + len, s + size, c)));
            self.size += a.size;
        }
        self.string.push_str(&a.string);
    }

    /// Append to dest, where s is the current column.
    pub fn print_to(&self, dest: &mut String, s: &mut usize) {
        let mut inserted = 0;
        let mut r = 0;
        let mut curr = *s;
        for &(pos, size, aim) in &self.insert {
            if pos > r {
                dest.push_str(&self.string[r..pos]);
                r = pos;
            }
            curr += size;
            if aim == 0 {
                let d = 8 - curr % 8;
                curr += d;
                inserted += d;
            } else if curr < aim {
                let d = aim - curr;
                curr = aim;
                inserted += d;
                dest.extend(std::iter::repeat_n(' ', d));
            }
        }
        dest.push_str(&self.string[r..]);
        if self.absolute {
            *s = self.size;
        } else {
            *s += inserted + self.size;
        }
    }

    pub fn print(&self, s: &mut usize) {
        let mut d = String::new();
        self.print_to(&mut d, s);
        out(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns() {
        let mut s = OutputString::from("ab");
        s.append_column(5);
        s.append_smart("ü");
        let (mut d, mut col) = (String::new(), 1);
        s.print_to(&mut d, &mut col);
        assert_eq!((d.as_str(), col), ("ab  ü", 6));
    }
}
