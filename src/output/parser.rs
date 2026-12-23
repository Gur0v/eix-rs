//! The parser for the FORMAT strings

use crate::f;
use crate::tk::color::parse_color;
use crate::tk::fmt::tr;
use crate::tk::outstr::OutputString;

#[derive(Debug, PartialEq)]
pub enum Rhs {
    Text(OutputString),
    Property(String),
    Variable(String),
}

#[derive(Debug, PartialEq)]
pub enum Node {
    Text(OutputString),
    Property(String),
    Variable(String),
    Set { name: String, negation: bool, rhs: Rhs },
    If(Condition),
}

#[derive(Debug, PartialEq)]
pub struct Condition {
    pub name: String,
    pub user_variable: bool,
    pub negation: bool,
    pub rhs: Rhs,
    pub if_true: Option<Vec<Node>>,
    pub if_false: Vec<Node>,
    /// Whether the closing {} was found
    closed: bool,
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    stack: Vec<Node>,
    colors: bool,
}

/// Parse the format; the result contains only texts if only_colors is set.
pub fn parse_format(text: &str, colors: bool, only_colors: bool) -> Result<Vec<Node>, String> {
    let mut p = Parser { text, pos: 0, stack: Vec::new(), colors };
    match p.run(only_colors) {
        Ok(()) => Ok(p.stack),
        Err(e) => {
            let (line, column) = p.position();
            Err(f!(tr("line %s, column %s: %s"), line, column, e))
        }
    }
}

/// Parse a string in which only colors are special.
pub fn parse_colors(text: &str, colors: bool) -> Result<OutputString, String> {
    let mut ret = OutputString::default();
    for node in parse_format(text, colors, true)? {
        if let Node::Text(t) = node {
            ret.append(&t);
        }
    }
    Ok(ret)
}

impl Parser<'_> {
    fn position(&self) -> (usize, usize) {
        let (mut line, mut column) = (0, 0);
        let mut next = Some(0);
        while let Some(start) = next.filter(|n| *n <= self.pos) {
            next = self.text[start..].find('\n').map(|i| start + i + 1);
            if next.is_some() {
                line += 1;
                column = self.pos - start;
            }
        }
        (line, column)
    }

    /// The current character, 0 at the end
    fn curr(&self) -> u8 {
        self.text.as_bytes().get(self.pos).copied().unwrap_or(0)
    }

    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn eat(&mut self, s: &str) -> bool {
        let found = self.rest().starts_with(s);
        if found {
            self.pos += s.len();
        }
        found
    }

    fn skip_space(&mut self) {
        while matches!(self.curr(), b' ' | b'\t'..=b'\r') {
            self.pos += 1;
        }
    }

    fn run(&mut self, only_colors: bool) -> Result<(), String> {
        while self.curr() != 0 {
            if self.eat("(") {
                self.color()?;
            } else if !only_colors && self.eat("{") {
                if self.eat("else}") {
                    self.close(false)?;
                } else if self.eat("}") {
                    self.close(true)?;
                } else {
                    self.condition()?;
                }
            } else if !only_colors && self.eat("<") {
                self.property()?;
            } else {
                let end: &[char] = if only_colors { &['('] } else { &['<', '{', '('] };
                self.text(end);
            }
        }
        Ok(())
    }

    fn text(&mut self, end: &[char]) {
        let mut buffer = OutputString::default();
        while let Some(c) = self.rest().chars().next().filter(|c| !end.contains(c)) {
            self.append(&mut buffer, c);
        }
        self.stack.push(Node::Text(buffer));
    }

    /// Append the current character c or the escape which it introduces.
    fn append(&mut self, buffer: &mut OutputString, c: char) {
        self.pos += c.len_utf8();
        if c == '\\' {
            self.pos += buffer.append_escape(self.rest());
        } else {
            buffer.append_char(c);
        }
    }

    fn color(&mut self) -> Result<(), String> {
        let Some(i) = self.rest().find(')') else {
            return Err(tr("'(' without closing ')'"));
        };
        if self.colors {
            let color = parse_color(&self.rest()[..i])
                .map_err(|e| f!(tr("error while parsing color: %s"), e))?;
            self.stack.push(Node::Text(OutputString::with_size(&color, 0)));
        }
        self.pos += i + 1;
        Ok(())
    }

    fn property(&mut self) -> Result<(), String> {
        if !self.rest().contains('>') {
            return Err(tr("'<' without closing '>'"));
        }
        let variable = self.eat("$");
        if variable {
            self.skip_space();
        }
        let name = self.rest().split('>').next().unwrap_or_default().to_string();
        self.pos += name.len() + 1;
        self.stack.push(if variable { Node::Variable(name) } else { Node::Property(name) });
        Ok(())
    }

    fn condition(&mut self) -> Result<(), String> {
        let unclosed = || Err(tr("'{' without closing '}'"));
        self.skip_space();
        let mut negation = self.eat("!");
        if negation {
            self.skip_space();
        }
        let set = self.eat("*");
        let user_variable = set || self.eat("$");
        if user_variable {
            self.skip_space();
        }
        let end = |c: char| c == '}' || c == '=' || matches!(c, ' ' | '\t'..='\r');
        let name = self.rest().split(end).next().unwrap_or_default().to_string();
        if name.is_empty() {
            return Err(tr("no name of property/variable after '{'"));
        }
        self.pos += name.len();
        if self.curr() == 0 {
            return unclosed();
        }
        self.skip_space();
        let rhs = if self.eat("}") {
            negation = !negation;
            Rhs::Text(OutputString::default())
        } else {
            if !self.eat("=") {
                let c = self.rest().chars().next().map_or(String::new(), String::from);
                return Err(f!(tr("unexpected symbol '%s' after '{'"), c));
            }
            self.skip_space();
            if self.curr() == 0 {
                return unclosed();
            }
            let rhs = self.rhs();
            if self.curr() != b'}' {
                if let Some(c) = self.rest().chars().next() {
                    self.pos += c.len_utf8();
                    self.skip_space();
                }
                if self.curr() != b'}' {
                    return unclosed();
                }
            }
            self.pos += 1;
            rhs
        };
        self.stack.push(if set {
            Node::Set { name, negation, rhs }
        } else {
            Node::If(Condition {
                name,
                user_variable,
                negation,
                rhs,
                if_true: None,
                if_false: Vec::new(),
                closed: false,
            })
        });
        Ok(())
    }

    fn rhs(&mut self) -> Rhs {
        let kind = self.curr();
        if matches!(kind, b'<' | b'$' | b'\'' | b'"') {
            self.pos += 1;
        }
        let end = match kind {
            b'<' => '>',
            b'\'' | b'"' => kind as char,
            _ => ' ',
        };
        if matches!(kind, b'<' | b'$') {
            self.skip_space();
        }
        let mut buffer = OutputString::default();
        while let Some(c) = self.rest().chars().next() {
            let at_end = if end == ' ' {
                c == '}' || matches!(c, ' ' | '\t'..='\r')
            } else {
                c == end
            };
            if at_end {
                break;
            }
            if c == '\\' && end == '\'' {
                buffer.append_char(c);
                self.pos += 1;
            } else if c == '(' && (end == ' ' || end == '>') {
                self.pos += 1;
                let color = |c: char| c.is_ascii_alphanumeric() || "|,;:".contains(c);
                let rest = self.rest();
                let len = rest.find(|c| !color(c)).unwrap_or(rest.len());
                match parse_color(&rest[..len]) {
                    Ok(s) if rest[len..].starts_with(')') => {
                        if self.colors {
                            buffer.append_sized(&s, 0);
                        }
                        self.pos += len + 1;
                    }
                    _ => buffer.append_char('('),
                }
            } else {
                self.append(&mut buffer, c);
            }
        }
        match kind {
            b'<' => Rhs::Property(buffer.as_str().to_string()),
            b'$' => Rhs::Variable(buffer.as_str().to_string()),
            _ => Rhs::Text(buffer),
        }
    }

    /// Handle {else} or {}, respectively
    fn close(&mut self, fi: bool) -> Result<(), String> {
        if self.stack.is_empty() {
            return Ok(());
        }
        let open = |n: &Node| matches!(n, Node::If(c) if !c.closed);
        let Some(i) = self.stack.iter().rposition(open) else {
            return Err(tr(if fi { "FI without IF" } else { "ELSE without IF" }));
        };
        let nodes = self.stack.split_off(i + 1);
        if let Some(Node::If(c)) = self.stack.last_mut() {
            if fi && c.if_true.is_some() {
                c.if_false = nodes;
            } else {
                c.if_true = Some(nodes);
            }
            c.closed = fi;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions() {
        let nodes = parse_format("a{!x='\\}'}<b>{else}{*c=(red)d}{}<$ e>", false, false).unwrap();
        let [Node::Text(_), Node::If(c), Node::Variable(e)] = &nodes[..] else {
            panic!("{nodes:?}");
        };
        assert!(c.negation && !c.user_variable && c.rhs == Rhs::Text("\\}".into()) && e == "e");
        assert_eq!(c.if_true, Some(vec![Node::Property("b".to_string())]));
        let rhs = Rhs::Text("d".into());
        assert_eq!(c.if_false, [Node::Set { name: "c".to_string(), negation: false, rhs }]);
    }

    #[test]
    fn errors() {
        for (format, error) in [
            ("a\nb<c", "line 1, column 4: '<' without closing '>'"),
            ("a{}", "line 0, column 0: FI without IF"),
            ("{a", "line 0, column 0: '{' without closing '}'"),
        ] {
            assert_eq!(parse_format(format, true, false).unwrap_err(), error);
        }
    }
}
