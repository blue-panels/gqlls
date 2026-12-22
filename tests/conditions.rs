//! Conditions of filters, as the filter builder of the MongoDB panel of mcommander has them.

use apollo_compiler::Schema;
use gqlls::complete;
use gqlls::introspection;
use gqlls::workspace::Workspace;
use lsp_types::{CompletionItem, CompletionTextEdit};
use std::path::Path;

fn countries() -> Workspace {
    let path = format!("{}/tests/fixtures/countries.json", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap();
    Workspace { schema: Some(introspection::read(&json, &path).unwrap()), ..Workspace::default() }
}

fn at(ws: &Workspace, text: &str) -> Vec<CompletionItem> {
    let offset = text.find('|').unwrap();
    complete::at(ws, Path::new("/nowhere/q.graphql"), &text.replacen('|', "", 1), offset)
}

fn find<'a>(items: &'a [CompletionItem], label: &str) -> &'a CompletionItem {
    items.iter().find(|i| i.label == label).unwrap_or_else(|| {
        panic!("no {label} in {:?}", items.iter().map(|i| &i.label).collect::<Vec<_>>())
    })
}

#[test]
fn operators_named() {
    let ws = countries();
    let items = at(&ws, "{ countries(filter: { code: { | } }) { name } }");
    assert!(find(&items, "eq").detail.as_deref().unwrap().starts_with("== equals"));
    assert!(find(&items, "nin").detail.as_deref().unwrap().starts_with("NOT IN"));
    assert!(find(&items, "regex").detail.as_deref().unwrap().starts_with("=~"));
    // the regular expressions most written, in the braces and as a whole condition
    assert_eq!(find(&items, "regex starts with").insert_text.as_deref(), Some("regex: \"^$0\""));
    assert_eq!(find(&items, "regex ends with").insert_text.as_deref(), Some("regex: \"$0\\$\""));
    let items = at(&ws, "{ countries(filter: { | }) { name } }");
    assert_eq!(find(&items, "code: { regex } contains").insert_text.as_deref(), Some("code: { regex: \"$0\" }"));
    assert!(find(&items, "code: { eq }").detail.as_deref().unwrap().starts_with("== equals"));
}

#[test]
fn a_wildcard_pattern_as_a_regular_expression() {
    let ws = countries();
    let text = "{ countries(filter: { code: { regex: \"C*Z?.|\" } }) { name } }";
    let items = at(&ws, text);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].label, "as regex: ^C.*Z.\\.$");
    let Some(CompletionTextEdit::Edit(e)) = &items[0].text_edit else { panic!() };
    assert_eq!(e.new_text, "\"^C.*Z.\\\\.$\"");
    let start = text.find("\"C*").unwrap() as u32;
    assert_eq!((e.range.start.character, e.range.end.character), (start, start + "\"C*Z?.\"".len() as u32));
    // no wildcard, or not a regex: nothing
    assert!(at(&ws, "{ countries(filter: { code: { regex: \"CZ|\" } }) { name } }").is_empty());
    assert!(at(&ws, "{ countries(filter: { code: { eq: \"C*|\" } }) { name } }").is_empty());
}

#[test]
fn a_range_between_two_bounds() {
    let sdl = "type Query { items(filter: ItemFilter): [Item] }\n\
               type Item { price: Int }\n\
               input ItemFilter { price: IntFilter }\n\
               input IntFilter { eq: Int gte: Int lt: Int }\n";
    let ws = Workspace { schema: Some(Schema::parse_and_validate(sdl, "s").unwrap()), ..Workspace::default() };
    let items = at(&ws, "{ items(filter: { | }) { price } }");
    let b = find(&items, "price: { between }");
    assert_eq!(b.insert_text.as_deref(), Some("price: { gte: $1, lt: $2 }"));
    let items = at(&ws, "{ items(filter: { price: { | } }) { price } }");
    assert_eq!(find(&items, "between").insert_text.as_deref(), Some("gte: $1, lt: $2"));
}
