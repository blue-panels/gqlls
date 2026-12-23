//! Hover and definition at the "|" of a text.

use gqlls::introspection;
use gqlls::navigate;
use gqlls::workspace::Workspace;
use std::path::{Path, PathBuf};

fn workspace(schema: &str, root: Option<PathBuf>) -> Workspace {
    let path = format!("{}/tests/fixtures/{schema}.json", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap();
    Workspace { schema: Some(introspection::read(&json, &path).unwrap()), root, ..Workspace::default() }
}

fn split(text: &str) -> (String, usize) {
    let offset = text.find('|').expect("a cursor |");
    (text.replacen('|', "", 1), offset)
}

fn hover(ws: &Workspace, text: &str) -> Option<String> {
    let (text, offset) = split(text);
    navigate::hover(ws, Path::new("/nowhere/q.graphql"), &text, offset).map(|(m, _)| m)
}

#[test]
fn hovers() {
    let ws = workspace("roots", None);
    let h = hover(&ws, "{ ord|ers(first: 1) { id } }").unwrap();
    assert!(h.contains("Root.orders(first: Int, status: OrderStatus): [Order!]!"), "{h}");
    let h = hover(&ws, "{ order(id: 1) { cust|omer { id } } }").unwrap();
    assert!(h.contains("Order.customer: Customer!") && h.contains("The buyer of the order"), "{h}");
    let h = hover(&ws, "{ orders(sta|tus: PAID) { id } }").unwrap();
    assert!(h.contains("status: OrderStatus"), "{h}");
    let h = hover(&ws, "{ orders(status: PA|ID) { id } }").unwrap();
    assert!(h.contains("OrderStatus.PAID"), "{h}");
    let h = hover(&ws, "fragment F on Ord|er { id }").unwrap();
    assert!(h.contains("type Order") && h.contains("An order"), "{h}");
    let h = hover(&ws, "query Q($s: OrderStatus) { orders(status: $|s) { id } }").unwrap();
    assert!(h.contains("$s: OrderStatus"), "{h}");
    let h = hover(&ws, "{ orders @cach|ed { id } }").unwrap();
    assert!(h.contains("@cached") && h.contains("kept in a cache"), "{h}");
    // the first name of a field touched from its end
    let h = hover(&ws, "{ orders| { id } }").unwrap();
    assert!(h.contains("Root.orders"), "{h}");
    // nothing on punctuation or out of the schema
    assert!(hover(&ws, "{ orders {| id } }").is_none());
    assert!(hover(&ws, "{ nop|e }").is_none());
}

#[test]
fn definitions() {
    let dir = std::env::temp_dir().join(format!("gqlls-navigate-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/f.gql"), "\n\nfragment Beside on Order { id }\n").unwrap();
    let ws = workspace("roots", Some(dir.clone()));
    let path = dir.join("q.graphql");

    // a fragment of the file
    let (text, offset) = split("fragment Here on Order { id }\n{ order(id: 1) { ...He|re } }");
    let l = navigate::definition(&ws, &path, &text, offset).unwrap();
    assert!(l.uri.as_str().ends_with("/q.graphql"));
    assert_eq!((l.range.start.line, l.range.start.character), (0, 9));
    // of another file
    let (text, offset) = split("{ order(id: 1) { ...Besi|de } }");
    let l = navigate::definition(&ws, &path, &text, offset).unwrap();
    assert!(l.uri.as_str().ends_with("/sub/f.gql"), "{}", l.uri.as_str());
    assert_eq!((l.range.start.line, l.range.start.character), (2, 9));
    // a hover of a fragment tells its type
    let (text, offset) = split("{ order(id: 1) { ...Besi|de } }");
    let (h, _) = navigate::hover(&ws, &path, &text, offset).unwrap();
    assert!(h.contains("fragment Beside on Order"), "{h}");
    // a variable to its definition
    let (text, offset) = split("query Q(\n  $id: ID!) { order(id: $i|d) { id } }");
    let l = navigate::definition(&ws, &path, &text, offset).unwrap();
    assert_eq!((l.range.start.line, l.range.start.character), (1, 2));
    // none for a name that has none
    let (text, offset) = split("{ order(id: 1) { ...No|pe } }");
    assert!(navigate::definition(&ws, &path, &text, offset).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn references() {
    let dir = std::env::temp_dir().join(format!("gqlls-references-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.gql"), "query A { order(id: 1) { ...F } }\n{ x { ...Fields } }\n").unwrap();
    let ws = workspace("roots", Some(dir.clone()));
    let path = dir.join("q.graphql");
    let find = |text: &str, declaration: bool| -> Vec<(String, u32, u32)> {
        let (text, offset) = split(text);
        navigate::references(&ws, &path, &text, offset, declaration)
            .into_iter()
            .map(|l| (l.uri.as_str().rsplit('/').next().unwrap().to_string(), l.range.start.line, l.range.start.character))
            .collect()
    };
    let at = |f: &str, l: u32, c: u32| (f.to_string(), l, c);
    // a fragment: in the file, then in the others; from its definition or from a use of it
    let text = "fragment F| on Order { id }\n{ order(id: 1) { ...F } }";
    assert_eq!(find(text, true), vec![at("q.graphql", 0, 9), at("q.graphql", 1, 20), at("a.gql", 0, 28)]);
    let text = "fragment F on Order { id }\n{ order(id: 1) { ...F| } }";
    assert_eq!(find(text, false), vec![at("q.graphql", 1, 20), at("a.gql", 0, 28)]);
    // a variable: of its operation alone
    let text = "query Q($i|d: ID!) { order(id: $id) { id } }\nquery R($id: ID!) { order(id: $id) { id } }";
    assert_eq!(find(text, true), vec![at("q.graphql", 0, 8), at("q.graphql", 0, 30)]);
    // a field has none
    assert!(find("{ ord|ers { id } }", true).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
