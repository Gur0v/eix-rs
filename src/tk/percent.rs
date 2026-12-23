//! Progress output.

use crate::f;
use crate::tk::fmt::{flush, out};

#[derive(Default)]
pub struct PercentStatus {
    verbose: bool,
    finished: bool,
    size: usize,
    total: usize,
    current: usize,
    format: String,
    append: String,
}

impl PercentStatus {
    /// Without a total, the format is only a header.
    pub fn new(format: &str, total: Option<usize>) -> Self {
        let mut p = PercentStatus {
            verbose: total.is_some(),
            total: total.unwrap_or(0),
            format: format.to_string(),
            ..Default::default()
        };
        p.reprint();
        p
    }

    /// Count one step; this is not visible before the next output.
    pub fn next(&mut self) {
        if self.verbose && !self.finished && self.current != self.total {
            self.current += 1;
            self.finished = self.current == self.total;
        }
    }

    pub fn print(&mut self, append: &str) {
        self.append = append.to_string();
        self.reprint();
    }

    pub fn finish(&mut self, append: &str) {
        self.append.clear();
        self.finished = true;
        if self.verbose {
            self.reprint();
        }
        out(append);
        out("\n");
        flush();
    }

    fn reprint(&mut self) {
        let mut s = if self.verbose {
            let total = self.total.to_string();
            if self.finished {
                f!(self.format, total, total, "100")
            } else {
                let p = (self.current * 100).checked_div(self.total).unwrap_or(0);
                f!(self.format, format!("{:1$}", self.current, total.len()), total, format!("{p:3}"))
            }
        } else {
            self.format.clone()
        };
        s += &self.append;
        let len = s.len();
        if self.size == 0 {
            out(&s);
        } else {
            if len < self.size {
                s += &" ".repeat(self.size - len);
                s += &"\u{8}".repeat(self.size - len);
            }
            out("\r");
            out(&s);
        }
        self.size = len;
        flush();
    }

    pub fn interprint_start(&mut self) {
        out("\n");
        flush();
        self.size = 0;
    }

    pub fn interprint_end(&mut self) {
        self.reprint();
    }
}
