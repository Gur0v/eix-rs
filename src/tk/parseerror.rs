//! Common look for errors in portage's configuration files.

use crate::say_error;
use crate::tk::fmt::tr;
use std::cell::RefCell;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default)]
pub struct ParseError {
    pub tacit: bool,
}

thread_local! {
    static PRINTED: RefCell<HashSet<(String, usize, String)>> = RefCell::default();
}

impl ParseError {
    /// line_nr starts with 1. Repeated messages are output only once.
    pub fn output(&self, file: &str, line_nr: usize, line: &str, errtext: &str) {
        if self.tacit
            || !PRINTED.with_borrow_mut(|p| p.insert((file.into(), line_nr, errtext.into())))
        {
            return;
        }
        say_error!(tr("-- invalid line %s in %s: \"%s\""), line_nr, file, line);
        for l in errtext.split('\n') {
            say_error!("    %s", l);
        }
    }
}
