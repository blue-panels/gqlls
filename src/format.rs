//! textDocument/formatting, textDocument/rangeFormatting and gqlls/format: the operations and the
//! fragments of a file laid out.
//!
//!   - a selection written on one line stays on it while it fits, else a field is on a line;
//!   - the arguments, the variables and the values are on one line when they fit, else each on its
//!     own, with no commas;
//!   - one empty line between fields stays, comments stay where they are.
//!
//! Each definition is laid out by itself, and what is between them, as the lines "# @endpoint" and
//! the blocks of variables of bluerig, is not touched; nor is a definition that does not read, or
//! the types of a schema.  What comes out has the words and the comments of what went in, or it is
//! left as it was.
//!
//! gqlls/format { text }: { "edits": [ { "from", "to", "text" } ] }, byte offsets of the text, the
//! last first.

use crate::typeedit::Edit;
use apollo_parser::{Lexer, TokenKind as T};
use std::ops::Range;

pub const FORMAT: &str = "gqlls/format";
/// The columns of a line
const WIDTH: usize = 80;

// ------------------------------------------------------------------------------------------------
// The layout: a text with the places its lines may be broken at

#[derive(Clone, Debug)]
enum Doc {
    Text(String),
    /// A line, or this text when the group it is in is on one
    Line(&'static str),
    /// A line whatever else
    Hard,
    /// An empty line, then a line
    Blank,
    Indent(Vec<Doc>),
    /// One after the other
    Many(Vec<Doc>),
    /// On one line when it fits
    Group(Vec<Doc>),
}

use Doc::{Blank, Group, Hard, Indent, Line, Many, Text};

fn text(s: &str) -> Doc {
    Text(s.to_string())
}

/// Whether a group fits on one line in the columns left, with what follows it up to the place the
/// line may be broken at next
fn fits(group: &Doc, rest: &[(usize, bool, &Doc)], mut left: isize) -> bool {
    // of the group itself, all on the line; of the rest, as it is
    let mut stack: Vec<(bool, bool, &Doc)> = rest.iter().map(|(_, flat, d)| (false, *flat, *d)).collect();
    stack.push((true, true, group));
    while let Some((own, flat, doc)) = stack.pop() {
        match doc {
            Text(s) => {
                if let Some(first) = s.split('\n').next().filter(|f| f.len() < s.len()) {
                    return !own && left >= first.chars().count() as isize;
                }
                left -= s.chars().count() as isize;
            }
            Line(s) if flat => left -= s.chars().count() as isize,
            Line(_) | Hard | Blank => return !own,
            Indent(d) | Many(d) | Group(d) => stack.extend(d.iter().rev().map(|d| (own, flat, d))),
        }
        if left < 0 {
            return false;
        }
    }
    true
}

fn print(doc: &Doc, unit: &str) -> String {
    let mut out = String::new();
    let mut column = 0usize;
    let mut stack: Vec<(usize, bool, &Doc)> = vec![(0, false, doc)];
    let break_line = |out: &mut String, n: usize, blank: bool| {
        out.truncate(out.trim_end_matches([' ', '\t']).len());
        out.push_str(if blank { "\n\n" } else { "\n" });
        out.push_str(&unit.repeat(n));
        n * unit.chars().count()
    };
    while let Some((indent, flat, doc)) = stack.pop() {
        match doc {
            Text(s) => {
                out.push_str(s);
                column = match s.rfind('\n') {
                    Some(i) => s[i + 1..].chars().count(),
                    None => column + s.chars().count(),
                };
            }
            Line(s) if flat => {
                out.push_str(s);
                column += s.chars().count();
            }
            Line(_) | Hard => column = break_line(&mut out, indent, false),
            Blank => column = break_line(&mut out, indent, true),
            Indent(d) => stack.extend(d.iter().rev().map(|d| (indent + 1, flat, d))),
            Many(d) => stack.extend(d.iter().rev().map(|d| (indent, flat, d))),
            Group(d) => {
                let flat = flat || fits(doc, &stack, WIDTH as isize - column as isize);
                stack.extend(d.iter().rev().map(|d| (indent, flat, d)));
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// The definition, read by its tokens

struct Token<'a> {
    kind: T,
    text: &'a str,
    /// The ends of lines before it
    lines: usize,
}

fn tokens(source: &str) -> Option<Vec<Token<'_>>> {
    let (all, errors) = Lexer::new(source).lex();
    if errors.len() != 0 {
        return None;
    }
    let mut lines = 0;
    let mut out = vec![];
    for t in all {
        match t.kind() {
            T::Whitespace => lines += t.data().matches('\n').count(),
            T::Comma | T::Eof => {}
            kind => {
                out.push(Token { kind, text: t.data().trim_end_matches(['\r', '\n']), lines });
                lines = 0;
            }
        }
    }
    Some(out)
}

/// The reader gives None at what it has no layout for: a comment in the middle of a field
struct Reader<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
}

type Docs = Option<Vec<Doc>>;

impl<'a> Reader<'a> {
    fn is(&self, kind: T) -> bool {
        self.tokens.get(self.at).is_some_and(|t| t.kind == kind)
    }

    fn take(&mut self, kind: T) -> Option<&'a str> {
        let t = self.tokens.get(self.at).filter(|t| t.kind == kind)?;
        self.at += 1;
        Some(t.text)
    }

    fn definition(&mut self) -> Docs {
        let mut out = vec![];
        if self.is(T::Name) {
            let word = self.take(T::Name)?;
            out.push(text(word));
            if self.is(T::Name) {
                out.push(text(&format!(" {}", self.take(T::Name)?)));
            } else if self.is(T::LParen) {
                out.push(text(" "));
            }
            if word == "fragment" {
                out.push(text(&format!(" {}", self.take(T::Name).filter(|w| *w == "on")?)));
                out.push(text(&format!(" {}", self.take(T::Name)?)));
            }
            if self.is(T::LParen) {
                out.push(self.list(T::LParen, T::RParen, Self::variable)?);
            }
            out.extend(self.directives()?);
            out.push(text(" "));
        }
        out.push(self.selections()?);
        (self.at == self.tokens.len()).then_some(out)
    }

    fn directives(&mut self) -> Docs {
        let mut out = vec![];
        while self.is(T::At) {
            self.at += 1;
            out.push(text(&format!(" @{}", self.take(T::Name)?)));
            if self.is(T::LParen) {
                out.push(self.list(T::LParen, T::RParen, Self::field_of_values)?);
            }
        }
        Some(out)
    }

    /// The comments that stand on lines of their own before the next word, each ended by its line;
    /// whether an empty line is before all of it
    fn comments(&mut self, out: &mut Vec<Doc>) {
        while self.is(T::Comment) {
            out.push(text(self.tokens[self.at].text.trim_end()));
            self.at += 1;
            let blank = self.tokens.get(self.at).is_some_and(|t| t.lines > 1 && !matches!(t.kind, T::RCurly));
            out.push(if blank { Blank } else { Hard });
        }
    }

    /// The comment at the end of the line of what was read, if one is there
    fn remark(&mut self, out: &mut Vec<Doc>) -> bool {
        let there = self.is(T::Comment) && self.tokens[self.at].lines == 0;
        if there {
            out.push(text(&format!(" {}", self.tokens[self.at].text.trim_end())));
            self.at += 1;
        }
        there
    }

    fn selections(&mut self) -> Option<Doc> {
        self.take(T::LCurly)?;
        // on one line as it is written
        let mut depth = 1;
        let mut one = true;
        for t in &self.tokens[self.at..] {
            one &= t.lines == 0 && t.kind != T::Comment;
            match t.kind {
                T::LCurly => depth += 1,
                T::RCurly => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        let line = || if one { Line(" ") } else { Hard };
        let mut out = vec![text("{")];
        let mut body = vec![];
        self.remark(&mut body);
        let mut first = true;
        while !self.is(T::RCurly) {
            let blank = !first && self.tokens.get(self.at)?.lines > 1;
            body.push(if blank { Blank } else { line() });
            first = false;
            self.comments(&mut body);
            if self.is(T::RCurly) {
                // the last was a comment: the line after it is that of the brace
                body.pop();
                break;
            }
            body.extend(self.selection()?);
            self.remark(&mut body);
        }
        self.at += 1;
        out.push(Indent(body));
        out.push(line());
        out.push(text("}"));
        Some(if one { Group(out) } else { Many(out) })
    }

    fn selection(&mut self) -> Docs {
        let mut out = vec![];
        if self.is(T::Spread) {
            self.at += 1;
            out.push(text("..."));
            if self.is(T::Name) {
                let word = self.take(T::Name)?;
                if word == "on" {
                    out.push(text(&format!(" on {}", self.take(T::Name)?)));
                } else {
                    out.push(text(word));
                }
            }
        } else {
            out.push(text(self.take(T::Name)?));
            if self.is(T::Colon) {
                self.at += 1;
                out.push(text(&format!(": {}", self.take(T::Name)?)));
            }
            if self.is(T::LParen) {
                out.push(self.list(T::LParen, T::RParen, Self::field_of_values)?);
            }
        }
        out.extend(self.directives()?);
        if self.is(T::LCurly) {
            out.push(text(" "));
            out.push(self.selections()?);
        }
        Some(out)
    }

    /// What is between two brackets, each read by `item`
    fn list(&mut self, open: T, close: T, item: fn(&mut Self) -> Docs) -> Option<Doc> {
        let (open, pad) = (self.take(open)?, if open == T::LCurly { " " } else { "" });
        let mut body = vec![];
        let mut remarked = self.remark(&mut body);
        let mut first = true;
        while !self.is(close) {
            let own = self.is(T::Comment);
            body.push(match (first, remarked || own) {
                (_, true) => Hard,
                (true, _) => Line(pad),
                _ => Line(", "),
            });
            first = false;
            self.comments(&mut body);
            if self.is(close) {
                body.pop();
                remarked = true;
                break;
            }
            body.extend(item(self)?);
            remarked = self.remark(&mut body);
        }
        let close = self.take(close)?;
        if body.is_empty() {
            return Some(text(&format!("{open}{close}")));
        }
        let end = if remarked { Hard } else { Line(pad) };
        Some(Group(vec![text(open), Indent(body), end, text(close)]))
    }

    /// `name: value`, of an argument or an object
    fn field_of_values(&mut self) -> Docs {
        let name = self.take(T::Name)?;
        self.take(T::Colon)?;
        let mut out = vec![text(&format!("{name}: "))];
        out.push(self.value()?);
        Some(out)
    }

    fn an_item(&mut self) -> Docs {
        Some(vec![self.value()?])
    }

    fn value(&mut self) -> Option<Doc> {
        let t = self.tokens.get(self.at)?;
        match t.kind {
            T::LCurly => self.list(T::LCurly, T::RCurly, Self::field_of_values),
            T::LBracket => self.list(T::LBracket, T::RBracket, Self::an_item),
            T::Dollar => {
                self.at += 1;
                Some(text(&format!("${}", self.take(T::Name)?)))
            }
            T::Name | T::Int | T::Float | T::StringValue => {
                self.at += 1;
                Some(text(t.text))
            }
            _ => None,
        }
    }

    /// `$name: Type = value @directives`
    fn variable(&mut self) -> Docs {
        self.take(T::Dollar)?;
        let mut out = vec![text(&format!("${}", self.take(T::Name)?))];
        self.take(T::Colon)?;
        out.push(text(&format!(": {}", self.ty()?)));
        if self.is(T::Eq) {
            self.at += 1;
            out.push(text(" = "));
            out.push(self.value()?);
        }
        out.extend(self.directives()?);
        Some(out)
    }

    fn ty(&mut self) -> Option<String> {
        let mut out = if self.is(T::LBracket) {
            self.at += 1;
            let inner = self.ty()?;
            self.take(T::RBracket)?;
            format!("[{inner}]")
        } else {
            self.take(T::Name)?.to_string()
        };
        if self.is(T::Bang) {
            self.at += 1;
            out.push('!');
        }
        Some(out)
    }
}

/// A definition laid out; None when it has no layout, or would not have its words and comments
fn definition(source: &str, unit: &str) -> Option<String> {
    let mut reader = Reader { tokens: tokens(source)?, at: 0 };
    let out = print(&Many(reader.definition()?), unit);
    let words = |s: &str| -> Option<Vec<(T, String)>> {
        Some(tokens(s)?.iter().map(|t| (t.kind, t.text.trim_end().to_string())).collect())
    };
    (words(source)? == words(&out)?).then_some(out)
}

/// The places of the operations and the fragments of a text that read
fn definitions(text: &str) -> Vec<Range<usize>> {
    use crate::cst::K;
    let mut out = vec![];
    for (base, tree) in crate::cst::trees(text) {
        if !crate::cst::complete(&tree) {
            continue;
        }
        for n in tree.children().filter(|n| matches!(n.kind(), K::OPERATION_DEFINITION | K::FRAGMENT_DEFINITION)) {
            let start = base + usize::from(n.text_range().start());
            // to its last brace: the comments after it are not of it
            let last = n.descendants_with_tokens().filter_map(|t| t.into_token()).filter(|t| t.kind() == K::R_CURLY).last();
            let Some(last) = last else { continue };
            out.push(start..base + usize::from(last.text_range().end()));
        }
    }
    out
}

/// The edits that lay out the definitions of a text that touch a range, the last first
pub fn edits(text: &str, range: Range<usize>, unit: &str) -> Vec<Edit> {
    let crlf = text.contains("\r\n");
    let mut out = vec![];
    for r in definitions(text).into_iter().rev() {
        if r.end < range.start || range.end < r.start {
            continue;
        }
        let source = &text[r.clone()];
        let Some(mut new) = definition(&source.replace("\r\n", "\n"), unit) else { continue };
        if crlf {
            new = new.replace('\n', "\r\n");
        }
        // from the start of its line, when nothing else is there
        let bol = text[..r.start].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let from = if text[bol..r.start].trim().is_empty() { bol } else { r.start };
        if text[from..r.end] != new {
            out.push(Edit { from, to: r.end, text: new });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn formatted(text: &str) -> String {
        let mut out = text.to_string();
        for e in edits(text, 0..text.len(), "  ") {
            out.replace_range(e.from..e.to, &e.text);
        }
        // once more changes nothing
        assert!(edits(&out, 0..out.len(), "  ").is_empty(), "not the same again:\n{out}");
        out
    }

    #[test]
    fn as_it_is_written() {
        for text in [
            "# @endpoint http://h/\n\nsubscription New {\n  orderCreated { id customer total }\n}\n",
            "{ a }",
            "query Q($a: Int = 1, $b: [ID!]! = [\"x\"] @d) @live(if: true) {\n  a: b(c: $a) @skip(if: $b)\n}",
            "fragment F on T {\n  a\n\n  # of b\n  b # the b\n  # last\n}",
            "query ($a: Int) {\n  a(b: { c: [1, -2.5e3], d: ENUM, e: null }) { ... on T { x } ...F }\n}",
        ] {
            assert_eq!(formatted(text), text);
        }
    }

    #[test]
    fn laid_out() {
        for (text, want) in [
            ("query   Q ( $a:Int ,$b : ID! ){a(b:$a,c:{d:1}) {id,name}}", "query Q($a: Int, $b: ID!) { a(b: $a, c: { d: 1 }) { id name } }"),
            ("query Q{\na\n\n\n\n  b{c\nd}\n}", "query Q {\n  a\n\n  b {\n    c\n    d\n  }\n}"),
            ("  { a\n}", "{\n  a\n}"),
            ("{ # why\na }", "{ # why\n  a\n}"),
            ("mutation M {\n a(x: [ ], y: {}) }", "mutation M {\n  a(x: [], y: {})\n}"),
            ("query A{a}   query B{\r\nb}\r\n", "query A { a }   query B {\r\n  b\r\n}\r\n"),
        ] {
            assert_eq!(formatted(text), want);
        }
    }

    #[test]
    fn too_long_for_a_line() {
        let long = "query Q($first: Int, $filter: OrdersFilterInput, $after: String) { orders(first: $first, filter: { status: { in: [NEW, PAID] }, customer: { eq: \"a long name of one\" } }, after: $after) { id } }";
        assert_eq!(
            formatted(long),
            "query Q($first: Int, $filter: OrdersFilterInput, $after: String) {\n  orders(\n    first: $first\n    \
             filter: {\n      status: { in: [NEW, PAID] }\n      customer: { eq: \"a long name of one\" }\n    }\n    \
             after: $after\n  ) { id }\n}"
        );
        let fields = format!("{{ {} }}", ["a_field_of_some_length"; 5].join(" "));
        assert_eq!(formatted(&fields), format!("{{\n{}}}", "  a_field_of_some_length\n".repeat(5)));
    }

    #[test]
    fn left_as_it_is() {
        for text in [
            // a comment in the middle of a field, one that does not read, a schema
            "{ a # c\n (x:1) }",
            "query A {\n a(",
            "type  A{a:Int}",
            "",
        ] {
            assert_eq!(formatted(text), text);
        }
        // the others are laid out all the same, and the block of variables is not touched
        assert_eq!(
            formatted("query A {\n a(\n\nquery B {\nb}\n# @variables {%\n#   { \"x\":1 }\n# %}\n"),
            "query A {\n a(\n\nquery B {\n  b\n}\n# @variables {%\n#   { \"x\":1 }\n# %}\n"
        );
    }

    #[test]
    fn whatever_is_between_the_words() {
        let sources = [
            "query Q($a: Int = 1, $b: [ID!]! = [\"x\", \"y\"] @d) @live(if: true) { a: b(c: $a, d: { e: 1, f: [] }) @skip(if: $b) { ...F } c }",
            "fragment F on T { a ... on U { b(x: \"\"\"t\"\"\") } ... { c } }",
            "{\n  a {\n    b\n  }\n  c\n}",
        ];
        let mut laid = 0;
        for source in sources {
            let words = tokens(source).unwrap();
            let words: Vec<&str> = words.iter().map(|t| t.text).collect();
            for i in 0..words.len() {
                for gap in [" ", "\n", "\n\n\n", " # c\n", "\n# c\n", "\n\n# c\n\n# d\n", " # c\n\n  # \u{451}\n", ","] {
                    for around in [" ", "\n"] {
                        let text = format!("{}{gap}{}", words[..i].join(around), words[i..].join(around));
                        // a comment before the first word is not of the definition
                        let out = formatted(&text);
                        let list = |s: &str| -> Vec<String> { tokens(s).unwrap().iter().map(|t| t.text.trim_end().to_string()).collect() };
                        assert_eq!(list(&text), list(&out), "{text}\n->\n{out}");
                        assert!(!out.contains(" \n") || text.contains("\"\"\""), "{out:?}");
                        laid += usize::from(out != text);
                    }
                }
            }
        }
        assert!(laid > 500, "{laid}");
    }

    #[test]
    fn comments_in_arguments_and_texts_of_lines() {
        assert_eq!(
            formatted("{\na(x: 1 # one\n# of y\ny: 2) {b}\n}"),
            "{\n  a(\n    x: 1 # one\n    # of y\n    y: 2\n  ) { b }\n}"
        );
        let text = "{\n  a(x: \"\"\"\n  one\n    two\n  \"\"\")\n}";
        let out = formatted(text);
        assert!(out.contains("\"\"\"\n  one\n    two\n  \"\"\""), "{out}");
    }
}
