//! The definitions of a text that does not read, each by itself: one with a brace missing takes
//! in all that follows it for the parser, the others being right.
//!
//! A definition starts with its keyword, or the brace of a query of no name, at the start of a
//! line; its description before it is of it.  Further in, `query Name {` on a line is one too, and
//! not `query {`, which is a field of many servers.
//!
//! Between the marks of embedded.rs, those of a template of code, are definitions of their own.

use crate::embedded::MARK;
use std::ops::Range;

const NAMED: &[&str] = &[
    "query", "mutation", "subscription", "fragment", "type", "interface", "union", "enum", "input",
    "scalar", "extend",
];

#[derive(Clone, Copy, PartialEq)]
enum T {
    Name,
    String,
    Other(u8),
}

/// The tokens of a text with whatever is wrong in it: a string with no end ends with its line.
/// The lexer of apollo-parser takes in what follows such a one
fn scan(text: &str) -> Vec<(T, Range<usize>)> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' | b',' => {
                i += 1;
                continue;
            }
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'"' if text[i..].starts_with("\"\"\"") => {
                i += 3;
                while i < b.len() && !text.as_bytes()[i..].starts_with(b"\"\"\"") {
                    i += if b[i..].starts_with(b"\\\"\"\"") { 4 } else { 1 };
                }
                i = (i + 3).min(b.len());
                out.push((T::String, start..i));
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                    i += if b[i] == b'\\' && b.get(i + 1).is_some_and(|&c| c != b'\n') { 2 } else { 1 };
                }
                if b.get(i) == Some(&b'"') {
                    i += 1;
                }
                i = i.min(b.len());
                out.push((T::String, start..i));
            }
            c if c == b'_' || c.is_ascii_alphabetic() => {
                while i < b.len() && (b[i] == b'_' || b[i].is_ascii_alphanumeric()) {
                    i += 1;
                }
                out.push((T::Name, start..i));
            }
            c => {
                i += 1;
                // a character whole
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                out.push((T::Other(c), start..i));
            }
        }
    }
    out
}

/// The definitions of the text: from the first token of each to the end of its last
pub fn of(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut base = 0;
    for part in text.split(MARK) {
        out.extend(of_part(part).into_iter().map(|r| base + r.start..base + r.end));
        base += part.len() + MARK.len_utf8();
    }
    out
}

fn of_part(text: &str) -> Vec<Range<usize>> {
    let tokens = scan(text);
    let at_line = |i: usize| i == 0 || text.as_bytes()[i - 1] == b'\n';
    // the first of its line
    let leads = |i: usize| i == 0 || text[tokens[i - 1].1.end..tokens[i].1.start].contains('\n');
    let brace = |i: usize, c: u8| tokens[i].0 == T::Other(c);
    let mut starts: Vec<usize> = vec![];
    // the braces of the definition begun: how many are open, and whether one was
    let (mut depth, mut opened) = (0usize, false);
    // where a query of no name may start, or the selection of the field before: a definition that
    // closes all its braces has it, one that does not is cut there
    let mut perhaps: Vec<usize> = vec![];
    let mut last = 0;
    for (i, t) in tokens.iter().enumerate() {
        let next = tokens.get(i + 1).map(|n| n.0);
        let word = &text[t.1.clone()];
        let named = next == Some(T::Name);
        let starts_here = match t.0 {
            // after the last brace of the one before, wherever that is
            T::Name if opened && depth == 0 && NAMED.contains(&word) => {
                named || matches!(next, Some(T::Other(b'{' | b'(' | b'@')))
            }
            T::Other(b'{') if i == 0 || (opened && depth == 0) => true,
            _ if !at_line(t.1.start) => {
                // the name on its line, then what an operation or a fragment has after it
                let after = tokens.get(i + 2);
                leads(i)
                    && named
                    && !leads(i + 1)
                    && match word {
                        "query" | "mutation" | "subscription" => {
                            after.is_some_and(|a| matches!(a.0, T::Other(b'{' | b'(' | b'@')))
                        }
                        "fragment" => after.is_some_and(|a| &text[a.1.clone()] == "on"),
                        _ => false,
                    }
            }
            T::Name if NAMED.contains(&word) => {
                named
                    || (matches!(word, "query" | "mutation" | "subscription")
                        && matches!(next, Some(T::Other(b'{' | b'(' | b'@'))))
            }
            T::Name => match word {
                "schema" => matches!(next, Some(T::Other(b'{' | b'@'))),
                "directive" => next == Some(T::Other(b'@')),
                _ => false,
            },
            // the first one is that of the definition begun
            T::Other(b'{') => {
                if opened && !brace(i - 1, b'}') && !at_line(tokens[i - 1].1.start) {
                    perhaps.push(i);
                }
                brace(i - 1, b'}')
            }
            _ => false,
        };
        if starts_here {
            if depth != 0 {
                starts.extend(perhaps.iter().filter(|&&p| p > last));
            }
            perhaps.clear();
            // its description
            let described = i > 0 && tokens[i - 1].0 == T::String && at_line(tokens[i - 1].1.start);
            last = if described { i - 1 } else { i };
            starts.push(last);
            (depth, opened) = (0, false);
        }
        match t.0 {
            T::Other(b'{') => (depth, opened) = (depth + 1, true),
            T::Other(b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if depth != 0 {
        starts.extend(perhaps.iter().filter(|&&p| p > last));
    }
    // what is before the first of them is a piece too
    if !tokens.is_empty() && starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let last = starts.get(k + 1).copied().unwrap_or(tokens.len()) - 1;
            tokens[s].1.start..tokens[last].1.end
        })
        .collect()
}

/// The names after `...` in a text, in their order, but `on`
pub fn spreads(text: &str) -> Vec<String> {
    let tokens = scan(text);
    let dot = T::Other(b'.');
    tokens
        .windows(4)
        .filter(|w| w[0].0 == dot && w[1].0 == dot && w[2].0 == dot && w[3].0 == T::Name)
        .map(|w| text[w[3].1.clone()].to_string())
        .filter(|n| n != "on" && !crate::embedded::stands_for_code(n))
        .collect()
}

/// The text with these ranges blank, all else at its place
pub fn without(text: &str, ranges: &[Range<usize>]) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for r in ranges {
        for b in &mut bytes[r.clone()] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    // the ranges are of whole tokens: no character is cut
    String::from_utf8(bytes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(text: &str) -> Vec<&str> {
        of(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn definitions_by_their_first_lines() {
        assert_eq!(
            pieces("# @head\nquery A {\n  a {\n\nquery B\n{\n  b\n}\n{ c }\n# end\n"),
            ["query A {\n  a {", "query B\n{\n  b\n}", "{ c }"]
        );
        // fields by these names, one at the start of a line too
        assert_eq!(pieces("{\n  query\n  type { id }\nquery\n}\n").len(), 1);
        assert_eq!(pieces("\"An order\"\ntype O { id: ID }\n\"\"\"\nquery X\n\"\"\"\nenum E { A }").len(), 2);
        assert_eq!(pieces("} query A { a }\nmutation { b }"), ["} query A { a }", "mutation { b }"]);
        assert!(pieces(" # nothing\n").is_empty());
        // a string that is a value is no description
        assert_eq!(pieces("{ a(b: [1, \"x\"\nquery B { b }"), ["{ a(b: [1, \"x\"", "query B { b }"]);
        // a string with no end, half of a spread
        assert_eq!(pieces("{ a(b: \"x\\\n\nquery B { ..\nquery C { \u{e9}").len(), 3);
    }

    #[test]
    fn templates_of_code() {
        let text = format!("{MARK}query A {{ a {{{MARK}  {MARK}{{ b }}{MARK}");
        assert_eq!(pieces(&text), ["query A { a {", "{ b }"]);
    }

    #[test]
    fn blank() {
        assert_eq!(without("a \u{e9}\nb", &[2..4]), "a   \nb");
    }
}
