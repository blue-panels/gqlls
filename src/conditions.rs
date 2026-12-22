//! Conditions of filters, as the filter builder of the MongoDB panel of mcommander has them: the
//! operators named by what they do, a wildcard pattern turned into a regular expression, the
//! regular expressions most written, and a range between two values.

use crate::cst::{self, K};
use crate::text::LineIndex;
use apollo_parser::SyntaxToken;
use lsp_types::{CompletionItem, CompletionItemKind, CompletionTextEdit, Range, TextEdit};

/// What an operator of a filter does, by its usual name; None for another name
pub fn describe(op: &str) -> Option<&'static str> {
    Some(match op {
        "eq" => "== equals",
        "ne" | "neq" => "!= not equal",
        "gt" => "> greater",
        "gte" => ">= greater or equal",
        "lt" => "< less",
        "lte" => "<= less or equal",
        "in" => "IN one of a list",
        "nin" | "notIn" => "NOT IN none of a list",
        "regex" => "=~ regular expression",
        "glob" | "like" => "LIKE wildcard * ?",
        "exists" => "exists",
        "contains" => "contains",
        "startsWith" => "starts with",
        "endsWith" => "ends with",
        _ => return None,
    })
}

/// A shell-style wildcard pattern as a regular expression of the whole value: '*' any text, '?'
/// one character, every other metacharacter matched as it is (wiz_glob_to_regex of mcommander),
/// between ^ and $
pub fn glob_to_regex(glob: &str) -> String {
    let mut out = String::from("^");
    for c in glob.chars() {
        match c {
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            '.' | '^' | '$' | '+' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('$');
    out
}

/// A text as a string of GraphQL
fn graphql_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The value of a string token of GraphQL, its quotes and escapes taken off; None for a block
/// string or one not closed
fn string_value(token: &str) -> Option<String> {
    if token.starts_with("\"\"\"") || token.len() < 2 || !token.ends_with('"') {
        return None;
    }
    serde_json::from_str::<String>(token).ok()
}

/// The regular expressions most written, for an operator regex: `prefix` is put before regex,
/// "code: { " for a whole condition, nothing in its braces
pub fn regex_snippets(prefix: &str, suffix: &str, sort: &str) -> Vec<CompletionItem> {
    [("starts with", "^$0"), ("contains", "$0"), ("ends with", "$0\\$"), ("is", "^$0\\$")]
        .iter()
        .map(|(what, pattern)| CompletionItem {
            label: format!("{prefix}regex{suffix} {what}"),
            kind: Some(CompletionItemKind::SNIPPET),
            detail: Some(format!("=~ {}", pattern.replace("$0", "...").replace("\\$", "$"))),
            insert_text: Some(format!("{prefix}regex: \"{pattern}\"{suffix}")),
            insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
            filter_text: Some(if prefix.is_empty() { "regex".to_string() } else { prefix.split(':').next().unwrap_or("").to_string() }),
            sort_text: Some(format!("{sort}~regex~{what}")),
            ..CompletionItem::default()
        })
        .collect()
}

/// A wildcard pattern in the string of an argument or field regex at the cursor, as a regular
/// expression in its place
pub fn glob_at(text: &str, token: &SyntaxToken, offset: usize) -> Option<CompletionItem> {
    if token.kind() != K::STRING {
        return None;
    }
    let value = token.parent()?;
    let owner = value.parent()?;
    if !matches!(owner.kind(), K::ARGUMENT | K::OBJECT_FIELD) || cst::name_of(&owner)?.as_str() != "regex" {
        return None;
    }
    let glob = string_value(token.text())?;
    if !glob.contains(['*', '?']) {
        return None;
    }
    let regex = glob_to_regex(&glob);
    let index = LineIndex::new(text);
    let range = Range::new(
        index.position(token.text_range().start().into()),
        index.position(token.text_range().end().into()),
    );
    // the word before the cursor, as the client filters by it
    let start = usize::from(token.text_range().start());
    let word: String = text[start..offset.min(text.len())]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(CompletionItem {
        label: format!("as regex: {regex}"),
        kind: Some(CompletionItemKind::VALUE),
        detail: Some(format!("LIKE {glob}")),
        filter_text: Some(word),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text: graphql_string(&regex) })),
        ..CompletionItem::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert_eq!(glob_to_regex("CZ*"), "^CZ.*$");
        assert_eq!(glob_to_regex("a?b.c(d)"), "^a.b\\.c\\(d\\)$");
        assert_eq!(graphql_string("^a\\.b$"), "\"^a\\\\.b$\"");
        assert_eq!(string_value("\"C\\\\Z*\"").as_deref(), Some("C\\Z*"));
    }
}
