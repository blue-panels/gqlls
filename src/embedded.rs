//! The queries in the code of JavaScript and TypeScript: what is in the templates gql`...` and
//! graphql`...`, graphql(`...`) of a function, those after the comment /* GraphQL */ and those that
//! start with #graphql.
//!
//! The code gives a text of GraphQL of the same lines and columns: all that is no query is blank,
//! as wide as it was, so a place in one is that place in the other.  A template is between two
//! marks, blanks for the parser, that chunks.rs parts the text at: one that does not read takes
//! nothing in of the next.
//!
//! What code puts into a template, `${...}`, is blank between the definitions, where the documents
//! of fragments are put in.  Inside a definition nobody knows what it will be: a name stands for
//! it, and nothing is told of the problems of that definition.

use std::ops::Range;
use std::path::Path;

/// At both ends of a template, in the place of its quotes: a blank of GraphQL, one unit of UTF-16
pub const MARK: char = '\u{feff}';

/// A larger file is no code somebody writes
const LARGEST: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub struct Template {
    /// In the text of GraphQL
    pub range: Range<usize>,
    /// What the code puts into its definitions
    pub holes: Vec<Range<usize>>,
}

pub fn is_code(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let ext = path.extension().and_then(|e| e.to_str());
    matches!(ext, Some("ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")) && !name.contains(".min.")
}

/// Whether a tool writes the file, by its name: what is in it is a copy
pub fn is_generated(path: &Path) -> bool {
    path.iter().rev().take(3).filter_map(|c| c.to_str()).any(|c| {
        c.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "generated" | "gen" | "codegen"))
    })
}

/// A template as the code has it, by bytes: what is between its quotes, and the `${...}` in it
struct Found {
    content: Range<usize>,
    /// Each with whether it is inside a definition
    holes: Vec<(Range<usize>, bool)>,
}

/// What the scan is in: code, in a `${...}` till the brace that closes it, or a template
enum In {
    Code { braces: usize },
    Template { start: usize, tagged: bool, holes: Vec<Range<usize>>, hole: usize },
}

fn is_word(b: u8) -> bool {
    b == b'_' || b == b'$' || b.is_ascii_alphanumeric() || b >= 0x80
}

/// Whether the template that starts after the quote at `at` is a query
fn tagged(text: &str, at: usize) -> bool {
    if text[at + 1..].starts_with("#graphql") {
        return true;
    }
    let mut before = text[..at].trim_end();
    if let Some(rest) = before.strip_suffix("*/") {
        let comment = rest.rfind("/*").map(|i| rest[i + 2..].trim());
        if comment.is_some_and(|c| c.eq_ignore_ascii_case("graphql")) {
            return true;
        }
    }
    if let Some(rest) = before.strip_suffix('(') {
        before = rest.trim_end();
    }
    // the types of it: gql<Query, Variables>`...`
    if before.ends_with('>') {
        let mut depth = 0;
        let open = before.bytes().enumerate().rev().take(400).find(|(_, b)| {
            match b {
                b'>' => depth += 1,
                b'<' => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let Some((open, _)) = open else { return false };
        before = before[..open].trim_end();
    }
    let word = before.bytes().rev().take_while(|&b| is_word(b)).count();
    matches!(&before[before.len() - word..], "gql" | "graphql")
}

/// The end of a string that starts at `at`; none when its line has none, as an apostrophe in a text
fn string_end(b: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'\n' => return None,
            c if c == b[at] => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// The end of a regular expression that starts at `at`
fn regex_end(b: &[u8], at: usize) -> Option<usize> {
    let mut class = false;
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'\n' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether a slash after this is of a regular expression, and no division
fn regex_after(before: &str) -> bool {
    let word = before.bytes().rev().take_while(|&b| is_word(b)).count();
    if word > 0 {
        return matches!(
            &before[before.len() - word..],
            "return" | "typeof" | "case" | "in" | "of" | "delete" | "void" | "throw" | "new" | "else" | "do" | "yield" | "await"
        );
    }
    // after < it closes a tag of JSX, after > it is a text of one
    before.bytes().next_back().is_none_or(|b| b"(,=:[!&|?{;+-*%~^".contains(&b))
}

/// Which of the holes of a template are inside a definition
fn inside(text: &str, content: &Range<usize>, holes: Vec<Range<usize>>) -> Vec<(Range<usize>, bool)> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut depth = 0usize;
    let mut i = content.start;
    let mut left = holes.into_iter().peekable();
    // a string or a comment begun: what ends it
    let mut until: Option<&[u8]> = None;
    while i < content.end {
        if let Some(hole) = left.next_if(|h| h.start == i) {
            i = hole.end;
            out.push((hole, depth > 0 || until.is_some_and(|u| u != b"\n")));
            continue;
        }
        let rest = &b[i..content.end];
        match until {
            Some(end) => {
                if rest.starts_with(end) {
                    i += end.len();
                    until = None;
                    continue;
                }
                // a string of one line with no end
                if end == b"\"" && b[i] == b'\n' {
                    until = None;
                }
                i += if b[i] == b'\\' { 2 } else { 1 };
                continue;
            }
            None if rest.starts_with(b"\"\"\"") => {
                until = Some(b"\"\"\"");
                i += 3;
                continue;
            }
            None => match b[i] {
                b'"' => until = Some(b"\""),
                b'#' => until = Some(b"\n"),
                b'{' | b'(' => depth += 1,
                b'}' | b')' => depth = depth.saturating_sub(1),
                _ => {}
            },
        }
        i += 1;
    }
    out
}

/// The templates of a text of code that are queries
fn find(text: &str) -> Vec<Found> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut stack = vec![In::Code { braces: 0 }];
    // the end of the last thing that is no blank and no comment
    let mut last = 0;
    let mut i = 0;
    let done = |start: usize, end: usize, holes: Vec<Range<usize>>, out: &mut Vec<Found>| {
        let content = start..end;
        let holes = inside(text, &content, holes);
        out.push(Found { content, holes });
    };
    while i < b.len() {
        let depth = stack.len();
        match stack.last_mut() {
            Some(In::Template { start, tagged, holes, hole }) => match b[i] {
                b'\\' => i += 2,
                b'`' => {
                    if *tagged {
                        done(*start, i, std::mem::take(holes), &mut out);
                    }
                    stack.pop();
                    i += 1;
                    last = i;
                }
                b'$' if b.get(i + 1) == Some(&b'{') => {
                    *hole = i;
                    stack.push(In::Code { braces: 0 });
                    i += 2;
                    last = i;
                }
                _ => i += 1,
            },
            Some(In::Code { braces }) => {
                let start = i;
                match b[i] {
                    b' ' | b'\t' | b'\r' | b'\n' => {
                        i += 1;
                        continue;
                    }
                    b'/' if b.get(i + 1) == Some(&b'/') => {
                        while i < b.len() && b[i] != b'\n' {
                            i += 1;
                        }
                        continue;
                    }
                    b'/' if b.get(i + 1) == Some(&b'*') => {
                        i = text[i + 2..].find("*/").map(|n| i + n + 4).unwrap_or(b.len());
                        continue;
                    }
                    b'/' if regex_after(&text[..last]) => i = regex_end(b, i).unwrap_or(i + 1),
                    b'"' | b'\'' => i = string_end(b, i).unwrap_or(i + 1),
                    b'`' => {
                        let tagged = tagged(text, i);
                        stack.push(In::Template { start: i + 1, tagged, holes: vec![], hole: 0 });
                        i += 1;
                    }
                    b'{' => {
                        *braces += 1;
                        i += 1;
                    }
                    b'}' if *braces == 0 && depth > 1 => {
                        stack.pop();
                        i += 1;
                        if let Some(In::Template { holes, hole, .. }) = stack.last_mut() {
                            holes.push(*hole..i);
                        }
                    }
                    b'}' => {
                        *braces = braces.saturating_sub(1);
                        i += 1;
                    }
                    c if is_word(c) => {
                        while i < b.len() && is_word(b[i]) {
                            i += 1;
                        }
                    }
                    _ => i += 1,
                }
                last = i.max(start);
            }
            None => break,
        }
    }
    // one being typed, with no end yet
    for t in stack {
        if let In::Template { start, tagged: true, holes, .. } = t {
            done(start, b.len(), holes, &mut out);
        }
    }
    out.sort_by_key(|f| f.content.start);
    out
}

/// The text of GraphQL of a text of code, and the templates in it
pub fn of(text: &str) -> (String, Vec<Template>) {
    if text.len() > LARGEST || !["gql", "graphql", "GraphQL"].iter().any(|w| text.contains(w)) {
        return (String::new(), vec![]);
    }
    let found = find(text);
    if found.is_empty() {
        return (String::new(), vec![]);
    }
    #[derive(Clone, Copy)]
    enum As {
        Blank,
        Itself,
        Mark,
        Name,
    }
    // a template in the code of another comes after it, and is seen
    let mut kinds = vec![As::Blank; text.len()];
    for f in &found {
        kinds[f.content.clone()].fill(As::Itself);
        for (hole, inside) in &f.holes {
            kinds[hole.clone()].fill(if *inside { As::Name } else { As::Blank });
        }
        kinds[f.content.start - 1] = As::Mark;
        if let Some(end) = kinds.get_mut(f.content.end) {
            *end = As::Mark;
        }
    }
    let mut out = String::with_capacity(text.len());
    // where a byte of the code is in the text
    let mut places = vec![0; text.len() + 1];
    for (i, c) in text.char_indices() {
        places[i] = out.len();
        match kinds[i] {
            As::Itself => out.push(c),
            As::Mark => out.push(MARK),
            _ if matches!(c, '\n' | '\r' | '\t') => out.push(c),
            As::Name => out.extend(std::iter::repeat_n('_', c.len_utf16())),
            As::Blank => out.extend(std::iter::repeat_n(' ', c.len_utf16())),
        }
    }
    places[text.len()] = out.len();
    let place = |r: &Range<usize>| places[r.start]..places[r.end];
    let templates = found
        .iter()
        .map(|f| Template {
            range: place(&f.content),
            holes: f.holes.iter().filter(|(_, inside)| *inside).map(|(h, _)| place(h)).collect(),
        })
        .collect();
    (out, templates)
}

/// Whether a name stands for what code puts there
pub fn stands_for_code(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::LineIndex;

    /// The queries of a code, each of the place it has there
    fn queries(code: &str) -> Vec<String> {
        let (text, templates) = of(code);
        let (a, b) = (LineIndex::new(code), LineIndex::new(&text));
        assert!(text.is_empty() || text.encode_utf16().count() == code.encode_utf16().count());
        templates
            .iter()
            .map(|t| {
                let there = a.offset(b.position(t.range.start))..a.offset(b.position(t.range.end));
                if t.holes.is_empty() && !code[there.clone()].contains("${") {
                    assert_eq!(&code[there], &text[t.range.clone()]);
                }
                text[t.range.clone()].to_string()
            })
            .collect()
    }

    #[test]
    fn the_templates_that_are_queries() {
        for code in [
            "const q = gql`{ a }`",
            "const q = Apollo.gql `{ a }`;",
            "const q = graphql(`{ a }`)",
            "const q = graphql(\n  `{ a }`,\n  [F],\n)",
            "gql<Q, Record<string, V>>`{ a }`",
            "f(/* GraphQL */ `{ a }`)",
            "const \u{e9}\u{1F600} = '\u{e9}`'; gql`{ a }`",
            "`${x} and ${gql`{ a }`}`",
        ] {
            assert_eq!(queries(code), ["{ a }"], "{code}");
        }
        assert_eq!(queries("const t = `#graphql\n  type Q { a: ID }\n`").len(), 1);
        assert!(queries("const gql = 1; f(`{ a }`); mygql`{ a }`; css`a { b }`; '/* GraphQL */ `{ a }`'").is_empty());
    }

    #[test]
    fn code_around_them() {
        for before in [
            "// gql`{ b }`\n",
            "/* gql`{ b }` */ ",
            "const s = \"gql`{ b }`\"; ",
            "const r = /`/; ",
            "x.split(/[/`]/); ",
            "const n = a / b; const m = c / d; ",
            "return /[`'\"]/.test(x); ",
            "const e = <p>don't</p>;\n",
            "const e = <br/>; const f = <b>a</b>; ",
            "const o = { a: `${ { b: '}' }.b }` }; ",
            "const w = 'a\\'`'; ",
        ] {
            assert_eq!(queries(&format!("{before}gql`{{ a }}`; gql`{{ c }}`")), ["{ a }", "{ c }"], "{before}");
        }
    }

    #[test]
    fn what_code_puts_in() {
        // the document of a fragment, after the query
        let code = "gql`\n  { a { ...F } }\n  ${F}\n`";
        assert_eq!(queries(code), ["\n  { a { ...F } }\n      \n"]);
        assert!(of(code).1[0].holes.is_empty());
        // in a definition
        let (text, templates) = of("gql`{ a(b: ${x}) { ${more} } } # ${no}`");
        assert_eq!(&text[templates[0].range.clone()], "{ a(b: ____) { _______ } } #      ");
        assert_eq!(templates[0].holes.len(), 2);
        assert!(stands_for_code("____") && !stands_for_code("_a"));
        // being typed
        assert_eq!(queries("gql`{ a \nconst x = 1"), ["{ a \nconst x = 1"]);
        assert_eq!(queries("gql`{ a ${"), ["{ a ${"]);
    }

    #[test]
    fn files() {
        for (path, code, generated) in [
            ("a/b.ts", true, false),
            ("a/b.tsx", true, false),
            ("a/b.min.js", false, false),
            ("a/b.graphql", false, false),
            ("src/__generated__/b.ts", true, true),
            ("src/graphql.generated.ts", true, true),
            ("src/gen/x/graphql.ts", true, true),
            ("src/generatedness.ts", true, false),
        ] {
            assert_eq!((is_code(Path::new(path)), is_generated(Path::new(path))), (code, generated), "{path}");
        }
    }
}
