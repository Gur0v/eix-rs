//! The logical combination of tests

use crate::db::PackageReader;
use crate::say_error;
use crate::search::packagetest::{PackageTest, SearchContext};
use crate::tk::fmt::tr;

struct Atom<T> {
    negate: bool,
    kind: AtomKind<T>,
}

enum AtomKind<T> {
    True,
    Operator { and: bool, left: Tree<T>, right: Tree<T> },
    /// The test and whether also the test for the pipe must succeed
    Test(Option<T>, bool),
}

/// An empty tree matches
type Tree<T> = Option<Box<Atom<T>>>;

struct ParseData<T> {
    root: Tree<T>,
    /// The root is an operator, and we grow its right leaf
    use_right: bool,
    /// Must the whole result be negated at the end?
    negate: bool,
}

impl<T> ParseData<T> {
    fn new(negate: bool) -> Self {
        ParseData { root: None, use_right: false, negate }
    }

    /// The place where the next atom must be inserted
    fn slot(&mut self) -> &mut Tree<T> {
        if !self.use_right {
            return &mut self.root;
        }
        match self.root.as_deref_mut() {
            Some(Atom { kind: AtomKind::Operator { right, .. }, .. }) => right,
            _ => unreachable!(),
        }
    }

    fn new_operator(&mut self, and: bool) {
        let kind = AtomKind::Operator { and, left: self.root.take(), right: None };
        self.root = Some(Box::new(Atom { negate: false, kind }));
        self.use_right = true;
    }
}

fn negate<T>(tree: &mut Tree<T>) {
    match tree {
        Some(a) => a.negate = !a.negate,
        None => *tree = Some(Box::new(Atom { negate: true, kind: AtomKind::True })),
    }
}

/// T is only generic for testing
pub struct MatchTree<T = PackageTest> {
    default_and: bool,
    /// Is currently some -! active?
    local_negate: bool,
    /// Will -( -! or a test cast a binary operator?
    local_finished: bool,
    /// The current tree
    top: ParseData<T>,
    /// The trees outside of the current braces
    outer: Vec<ParseData<T>>,
}

impl<T> MatchTree<T> {
    pub fn new(default_is_or: bool) -> Self {
        MatchTree {
            default_and: !default_is_or,
            local_negate: false,
            local_finished: false,
            top: ParseData::new(false),
            outer: Vec::new(),
        }
    }

    fn parse_local_negate(&mut self) {
        if std::mem::take(&mut self.local_negate) {
            negate(self.top.slot());
        }
    }

    pub fn parse_operator(&mut self, and: bool) {
        self.parse_local_negate();
        self.top.new_operator(and);
        self.local_finished = false;
    }

    pub fn parse_test(&mut self, test: Option<T>, with_pipe: bool) {
        if self.local_finished {
            self.top.new_operator(self.default_and);
        }
        self.local_finished = true;
        let kind = AtomKind::Test(test, with_pipe);
        *self.top.slot() = Some(Box::new(Atom { negate: false, kind }));
        self.parse_local_negate();
    }

    pub fn parse_negate(&mut self) {
        if self.local_negate {
            self.top.new_operator(self.default_and);
            self.local_finished = false;
        } else {
            self.local_negate = true;
        }
    }

    pub fn parse_open(&mut self) {
        if self.local_finished {
            self.top.new_operator(self.default_and);
            self.local_finished = false;
        }
        let new = ParseData::new(std::mem::take(&mut self.local_negate));
        self.outer.push(std::mem::replace(&mut self.top, new));
    }

    fn close(&mut self) {
        if self.top.negate {
            negate(&mut self.top.root);
        }
        if let Some(outer) = self.outer.pop() {
            let inner = std::mem::replace(&mut self.top, outer);
            *self.top.slot() = inner.root;
        }
    }

    pub fn parse_close(&mut self) {
        if self.outer.is_empty() {
            say_error!(tr("warning: ignoring --close without --open"));
            return;
        }
        self.local_finished = true;
        if self.local_negate {
            self.top.new_operator(self.default_and);
            self.parse_local_negate();
        }
        self.close();
    }

    pub fn end_parse(&mut self) {
        self.parse_local_negate();
        while !self.outer.is_empty() {
            self.close();
        }
    }

    /// Evaluate the tree where test calculates the result for a test
    fn eval<E>(&self, test: &mut impl FnMut(&Option<T>, bool) -> Result<bool, E>) -> Result<bool, E> {
        eval(&self.top.root, test)
    }
}

fn eval<T, E>(
    tree: &Tree<T>,
    test: &mut impl FnMut(&Option<T>, bool) -> Result<bool, E>,
) -> Result<bool, E> {
    let Some(atom) = tree else {
        return Ok(true);
    };
    let result = match &atom.kind {
        AtomKind::True => true,
        AtomKind::Operator { and: true, left, right } => eval(left, test)? && eval(right, test)?,
        AtomKind::Operator { left, right, .. } => eval(left, test)? || eval(right, test)?,
        AtomKind::Test(t, with_pipe) => test(t, *with_pipe)?,
    };
    Ok(result != atom.negate)
}

impl MatchTree {
    pub fn is_match(&self, context: &SearchContext, reader: &mut PackageReader) -> Result<bool, String> {
        self.eval(&mut |test, with_pipe| {
            if with_pipe {
                match &context.pipe_test {
                    Some(t) if t.is_match(context, reader)? => {}
                    _ => return Ok(false),
                }
            }
            test.as_ref().map_or(Ok(true), |t| t.is_match(context, reader))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Evaluate an expression in which a digit is a test which is true for 1
    fn check(s: &str) -> bool {
        let mut tree = MatchTree::<bool>::new(false);
        for c in s.chars() {
            match c {
                '(' => tree.parse_open(),
                ')' => tree.parse_close(),
                '!' => tree.parse_negate(),
                '&' | '|' => tree.parse_operator(c == '&'),
                _ => tree.parse_test(Some(c == '1'), false),
            }
        }
        tree.end_parse();
        tree.eval(&mut |t, _| Ok::<_, ()>(t.unwrap())).unwrap()
    }

    #[test]
    fn expressions() {
        for s in ["", "1", "!0", "11", "0|1", "!(10)", "1|0", "(0|1", "!(0)1", "0&0|1", "()"] {
            assert!(check(s), "{s}");
        }
        for s in ["0", "!1", "10", "!", "1(0|0)", "!(1", "1|1&0", "!()"] {
            assert!(!check(s), "{s}");
        }
    }
}
