//! Terminal title.

use crate::tk::fmt::{flush, out, trp};

pub struct Statusline {
    pub active: bool,
    pub soft: bool,
    pub program: String,
    pub exit: String,
    pub header: String,
}

impl Statusline {
    fn print_force(&self, s: &str) {
        let header = &self.header;
        if self.soft {
            out(&format!("\x1bk{header}{s}\x1b\\"));
        }
        out(&format!("\x1b]0;{header}{s}\x07"));
        flush();
    }

    pub fn print(&mut self, s: &str) {
        if self.active {
            if self.header.is_empty() {
                self.header = format!("{}: ", self.program);
            }
            self.print_force(s);
        }
    }

    fn finish(&mut self, msg: &str) {
        if self.header.is_empty() {
        } else if self.exit.is_empty() {
            self.print_force(&trp("Statusline eix-update", msg));
        } else {
            self.header.clear();
            self.print_force(self.exit.strip_prefix(' ').unwrap_or(&self.exit));
        }
    }

    pub fn success(&mut self) {
        self.finish("Finished");
    }

    pub fn failure(&mut self) {
        self.finish("Failure");
    }
}
