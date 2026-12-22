//! Variables made by completion: the text after the completion chosen, its additional edits
//! applied as a client applies them.

use gqlls::complete;
use gqlls::introspection;
use gqlls::text::LineIndex;
use gqlls::workspace::Workspace;
use lsp_types::CompletionItem;
use std::path::Path;

fn workspace() -> Workspace {
    let path = format!("{}/tests/fixtures/countries.json", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap();
    Workspace { schema: Some(introspection::read(&json, &path).unwrap()), ..Workspace::default() }
}

fn items(text: &str) -> (String, usize, Vec<CompletionItem>) {
    let offset = text.find('|').unwrap();
    let text = text.replacen('|', "", 1);
    let items = complete::at(&workspace(), Path::new("/nowhere/q.graphql"), &text, offset);
    (text, offset, items)
}

/// The text with the item of that label put at the cursor, the word before it replaced
fn chosen(text: &str, label: &str) -> String {
    let (text, offset, items) = items(text);
    let item = items.iter().find(|i| i.label == label).unwrap_or_else(|| panic!("no {label} in {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()));
    let index = LineIndex::new(&text);
    let mut start = offset;
    while start > 0 && (text.as_bytes()[start - 1].is_ascii_alphanumeric() || text.as_bytes()[start - 1] == b'_') {
        start -= 1;
    }
    // the edits from the end, the main one among them
    let mut edits: Vec<(usize, usize, String)> = vec![(start, offset, item.insert_text.clone().unwrap_or(item.label.clone()))];
    for e in item.additional_text_edits.clone().unwrap_or_default() {
        edits.push((index.offset(e.range.start), index.offset(e.range.end), e.new_text));
    }
    edits.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = text.clone();
    for (from, to, t) in edits {
        out.replace_range(from..to, &t);
    }
    out
}

#[test]
fn definitions_of_variables_used() {
    let text = "query Country($code: ID!, |) {\n  country(code: $code) { name }\n  continents(filter: {code: {eq: $cont}}) { name }\n  languages(filter: {code: {in: $langs}}) { name }\n}\n";
    let (_, _, items) = items(text);
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"$cont: String"), "{labels:?}");
    assert!(labels.contains(&"$langs: [String!]"), "{labels:?}");
    assert!(!labels.iter().any(|l| l.starts_with("$code")), "{labels:?}");
    // after $ typed: the name and the type alone
    let out = chosen(&text.replace("|", "$|"), "$cont: String");
    assert!(out.starts_with("query Country($code: ID!, $cont: String) {"), "{out}");
}

#[test]
fn a_new_variable_where_a_value_goes() {
    // its definition, the parentheses made; its key in the block there
    let out = chosen(
        "query Q {\n  country(code: |) { name }\n}\n# @variables {%\n# { \"x\": 1 }\n# %}\n",
        "$code",
    );
    assert_eq!(out, "query Q($code: ID!) {\n  country(code: $code) { name }\n}\n# @variables {%\n# { \"x\": 1, \"code\": \"\" }\n# %}\n");
    // no block: one made; the parentheses there: the definition added
    let out = chosen("query Q($a: Int) {\n  country(code: |) { name }\n}\n", "$code");
    assert_eq!(out, "query Q($a: Int, $code: ID!) {\n  country(code: $code) { name }\n}\n# @variables {%\n# { \"code\": \"\" }\n# %}\n");
    // a query without its keyword
    let out = chosen("{ country(code: |) { name } }", "$code");
    assert_eq!(out, "query($code: ID!) { country(code: $code) { name } }\n# @variables {%\n# { \"code\": \"\" }\n# %}");
    // a name taken: a number; the } of the block on its own line; the $ typed
    let out = chosen(
        "query Q($code: ID!) {\n  a: country(code: $code) { name }\n  b: country(code: $|) { name }\n}\n# @variables {%\n# {\n#   \"code\": \"CZ\"\n# }\n# %}\n",
        "$code2",
    );
    assert_eq!(out, "query Q($code: ID!, $code2: ID!) {\n  a: country(code: $code) { name }\n  b: country(code: $code2) { name }\n}\n# @variables {%\n# {\n#   \"code\": \"CZ\", \"code2\": \"\"\n# }\n# %}\n");
    // in a field of an input object, an empty object of its type
    let out = chosen("query Q {\n  countries(filter: {code: |}) { name }\n}\n", "$code");
    assert!(out.starts_with("query Q($code: StringQueryOperatorInput) {"), "{out}");
    assert!(out.contains("# { \"code\": {} }"), "{out}");
    // none in a fragment: it has no definitions of its own
    let (_, _, items) = items("fragment F on Query { country(code: |) { name } }");
    assert!(!items.iter().any(|i| i.label.starts_with('$')));
}

const FILE: &str = "# @endpoint https://countries.trevorblades.com/graphql\n\nquery Country($code: ID!, $cont|) {\n  country(code: $code) {\n    capital\n    continent {\n      code\n    }\n  }\n}\n\n# @variables {%\n# { \"code\": \"CZ\" }\n# %}\n";

/// The name typed in the definitions: the arguments of the operation, and of the root fields
#[test]
fn variables_for_arguments() {
    let (_, _, items) = items(FILE);
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    // root fields not selected: continent(code), continents(filter), ...; country is there with its code
    assert!(labels.contains(&"$continentCode: ID!"), "{labels:?}");
    assert!(labels.contains(&"$continentsFilter: ContinentFilterInput"), "{labels:?}");
    assert!(!labels.iter().any(|l| l.starts_with("$countryCode")), "{labels:?}");
    // a new root field with the argument, the variable defined, its key in the block
    let out = chosen(FILE, "$continentCode: ID!");
    assert_eq!(
        out,
        "# @endpoint https://countries.trevorblades.com/graphql\n\nquery Country($code: ID!, $continentCode: ID!) {\n  country(code: $code) {\n    capital\n    continent {\n      code\n    }\n  }\n  continent(code: $continentCode) {\n    \n  }\n}\n\n# @variables {%\n# { \"code\": \"CZ\", \"continentCode\": \"\" }\n# %}\n"
    );
    // a field of the operation with an argument not given: it gets it
    let text = "query Q($|) {\n  languages { name }\n}\n";
    let out = chosen(text, "$languagesFilter: LanguageFilterInput");
    assert_eq!(out, "query Q($languagesFilter: LanguageFilterInput) {\n  languages(filter: $languagesFilter) { name }\n}\n# @variables {%\n# { \"languagesFilter\": {} }\n# %}\n");
}

/// Conditions of filters ready, and the arguments with their colon and braces
#[test]
fn conditions_and_arguments() {
    let out = chosen("query Q {\n  countries(filter: { | }) { name }\n}\n", "continent: { eq }");
    assert_eq!(out, "query Q {\n  countries(filter: { continent: { eq: \"$0\" } }) { name }\n}\n");
    let out = chosen("query Q {\n  countries(filter: { | }) { name }\n}\n", "code: { in }");
    assert_eq!(out, "query Q {\n  countries(filter: { code: { in: [\"$0\"] } }) { name }\n}\n");
    // the field alone, its braces
    let out = chosen("query Q {\n  countries(filter: { | }) { name }\n}\n", "code");
    assert_eq!(out, "query Q {\n  countries(filter: { code: { $0 } }) { name }\n}\n");
    // an argument of an input object with braces, of a scalar with its colon
    let out = chosen("query Q {\n  countries(|) { name }\n}\n", "filter");
    assert_eq!(out, "query Q {\n  countries(filter: { $0 }) { name }\n}\n");
    let out = chosen("query Q {\n  country(|) { name }\n}\n", "code");
    assert_eq!(out, "query Q {\n  country(code: $0) { name }\n}\n");
}

/// @include and @skip with a variable of their own, defined and in the block
#[test]
fn include_and_skip() {
    let file = "query Q($code: ID!) {\n  country(code: $code) {\n    capital @|\n  }\n}\n# @variables {%\n# { \"code\": \"CZ\" }\n# %}\n";
    let out = chosen(file, "include");
    assert_eq!(out, "query Q($code: ID!, $withCapital: Boolean!) {\n  country(code: $code) {\n    capital @include(if: $withCapital)\n  }\n}\n# @variables {%\n# { \"code\": \"CZ\", \"withCapital\": true }\n# %}\n");
    let out = chosen(file, "skip");
    assert!(out.contains("capital @skip(if: $skipCapital)") && out.contains("\"skipCapital\": false"), "{out}");
    // an alias names it
    let out = chosen("query Q {\n  country(code: \"CZ\") {\n    c: capital @|\n  }\n}\n", "include");
    assert!(out.starts_with("query Q($withC: Boolean!) {"), "{out}");
}
