//! gqlls/operation and gqlls/variables, by their functions.

use gqlls::introspection;
use gqlls::operation::{self, json_place};
use gqlls::workspace::Workspace;
use std::path::PathBuf;

fn workspace(root: Option<PathBuf>) -> Workspace {
    let path = format!("{}/tests/fixtures/roots.json", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap();
    Workspace::new(Some(introspection::read(&json, &path).unwrap()), root)
}

fn dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gqlls-op-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (f, t) in files {
        std::fs::write(d.join(f), t).unwrap();
    }
    d
}

const FILE: &str = concat!(
    "# @endpoint http://h/graphql\n",
    "\n",
    "query Orders($first: Int = 10, $status: OrderStatus) {\n",
    "  orders(first: $first, status: $status) { ...A }\n",
    "}\n",
    "# @variables {%\n",
    "# { \"first\": 5 }\n",
    "# %}\n",
    "\n",
    "mutation Cancel($id: ID!) { cancel(id: $id) { id } }\n",
    "\n",
    "fragment A on Order { id ...B }\n",
);

#[test]
fn the_operation_with_its_fragments() {
    let d = dir("op", &[("b.gql", "\n\nfragment B on Order { status }\n")]);
    let ws = workspace(Some(d.clone()));
    let path = d.join("q.graphql");
    let at = FILE.find("orders(").unwrap();
    let op = operation::operation(&ws, &path, FILE, at, None).unwrap();
    assert_eq!(op.operation_name.as_deref(), Some("Orders"));
    assert_eq!(op.operation_type, "query");
    assert_eq!(
        op.query,
        concat!(
            "query Orders($first: Int = 10, $status: OrderStatus) {\n",
            "  orders(first: $first, status: $status) { ...A }\n",
            "}\n",
            "fragment B on Order { status }\n",
            "fragment A on Order { id ...B }",
        )
    );
    // the pieces: where each starts in its file, and its lines in the query
    assert_eq!(op.pieces.len(), 3);
    assert_eq!((op.pieces[0].line, op.pieces[0].character, op.pieces[0].query_line, op.pieces[0].lines), (2, 0, 0, 3));
    assert!(op.pieces[1].uri.ends_with("/b.gql"));
    assert_eq!((op.pieces[1].line, op.pieces[1].query_line, op.pieces[1].lines), (2, 3, 1));
    assert!(op.pieces[2].uri.ends_with("/q.graphql"));
    assert_eq!((op.pieces[2].line, op.pieces[2].query_line), (11, 4));
    // the skeleton of the variables, with their defaults
    assert_eq!(serde_json::to_string(&op.variables).unwrap(), r#"{"first":10,"status":null}"#);

    // the other operation; an anonymous one
    let op = operation::operation(&ws, &path, FILE, FILE.find("cancel(").unwrap(), None).unwrap();
    assert_eq!(op.operation_name.as_deref(), Some("Cancel"));
    assert_eq!(op.operation_type, "mutation");
    assert_eq!(op.pieces.len(), 1);
    let op = operation::operation(&ws, &path, "{ orders { id } }", 3, None).unwrap();
    assert_eq!(op.operation_name, None);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn where_the_cursor_is() {
    let ws = workspace(None);
    let path = PathBuf::from("/nowhere/q.graphql");
    let err = |offset: usize, range: Option<(usize, usize)>| {
        operation::operation(&ws, &path, FILE, offset, range).err().unwrap_or_default()
    };
    // on a fragment; between the definitions of a file of more than one
    assert!(err(FILE.find("id ...B").unwrap(), None).starts_with("Not an operation"));
    assert_eq!(err(FILE.find("\n\nmutation").unwrap() + 1, None), "No operation under the cursor");
    // the only operation of a file from anywhere
    let one = "# @endpoint x\n\nquery Q { orders { id } }\n";
    assert_eq!(operation::operation(&ws, &path, one, 2, None).unwrap().operation_name.as_deref(), Some("Q"));
    // a selection: of one operation, of two, of none
    let m = FILE.find("mutation").unwrap();
    let range = (m, m + "mutation Cancel($id: ID!) { cancel(id: $id) { id } }".len());
    assert_eq!(operation::operation(&ws, &path, FILE, 0, Some(range)).unwrap().operation_name.as_deref(), Some("Cancel"));
    assert_eq!(err(0, Some((0, FILE.len()))), "Select one operation");
    assert_eq!(err(0, Some((0, 5))), "No operation in the selection");
}

#[test]
fn fragments_missing_twice_round() {
    let ws = workspace(None);
    let path = PathBuf::from("/nowhere/q.graphql");
    let e = operation::operation(&ws, &path, "query Q { orders { ...Nope } }", 3, None).err().unwrap();
    assert_eq!(e, "No fragment Nope (of Q)");
    let round = "query Q { orders { ...A } }\nfragment A on Order { ...B }\nfragment B on Order { ...A }";
    let e = operation::operation(&ws, &path, round, 3, None).err().unwrap();
    assert_eq!(e, "The fragments go round: A -> B -> A");
    let d = dir("twice", &[("b.gql", "fragment A on Order { id }\n")]);
    let ws = workspace(Some(d.clone()));
    let e = operation::operation(&ws, &d.join("q.graphql"), "query Q { orders { ...A } }\nfragment A on Order { id }", 3, None)
        .err()
        .unwrap();
    assert!(e.starts_with("The fragment A is twice:"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn places_in_json() {
    let p = json_place("{ \"first\": 5, ", 14).unwrap();
    assert!(p.key && p.path.is_empty() && p.given == vec!["first".to_string()]);
    let p = json_place("{ \"status\": ", 12).unwrap();
    assert!(!p.key && p.path == vec![Some("status".to_string())]);
    let p = json_place("{ \"status\": \"PA", 15).unwrap();
    assert!(!p.key && p.in_string);
    let p = json_place("{ \"filter\": { \"li", 17).unwrap();
    assert!(p.key && p.in_string && p.path == vec![Some("filter".to_string())]);
    let p = json_place("{ \"ids\": [", 10).unwrap();
    assert!(!p.key && p.path == vec![Some("ids".to_string()), None]);
    assert!(json_place("", 0).is_none());
}

fn var_labels(op_text: &str, json: &str) -> Vec<(String, String)> {
    let ws = workspace(None);
    let at = json.find('|').unwrap();
    let json = json.replacen('|', "", 1);
    operation::variables(&ws, op_text, 3, &json, at, false)
        .into_iter()
        .map(|i| (i.label, i.insert_text.unwrap_or_default()))
        .collect()
}

#[test]
fn variables_completion() {
    let op = "query Q($first: Int, $status: OrderStatus, $f: OrderFilter!, $flag: Boolean) { orders { id } }";
    // the names, those given not again, with their quotes and colon
    let l = var_labels(op, "{ \"first\": 5, |");
    assert!(l.contains(&("status".to_string(), "\"status\": ".to_string())), "{l:?}");
    assert!(!l.iter().any(|(n, _)| n == "first"));
    // typed in quotes: the name alone
    let l = var_labels(op, "{ \"sta|");
    assert!(l.contains(&("status".to_string(), "status".to_string())), "{l:?}");
    // the values of an enum, quoted unless in quotes
    let l = var_labels(op, "{ \"status\": |");
    assert!(l.contains(&("PAID".to_string(), "\"PAID\"".to_string())) && l.iter().any(|(n, _)| n == "null"), "{l:?}");
    let l = var_labels(op, "{ \"status\": \"P|");
    assert!(l.contains(&("PAID".to_string(), "PAID".to_string())), "{l:?}");
    // the fields of an input object; a required one has no null
    let l = var_labels(op, "{ \"f\": { |");
    assert!(l.iter().any(|(n, _)| n == "limit") && l.iter().any(|(n, _)| n == "status"), "{l:?}");
    let l = var_labels(op, "{ \"f\": |");
    assert!(l.iter().any(|(n, _)| n == "{}") && !l.iter().any(|(n, _)| n == "null"), "{l:?}");
    // a value in an object in the object
    let l = var_labels(op, "{ \"f\": { \"status\": |");
    assert!(l.iter().any(|(n, _)| n == "NEW"), "{l:?}");
    let l = var_labels(op, "{ \"flag\": |");
    assert!(l.iter().any(|(n, _)| n == "true") && l.iter().any(|(n, _)| n == "false"), "{l:?}");
    // nothing yet: the object
    // nothing yet: the object of each variable, its value empty, then an empty one
    let l = var_labels(op, "|");
    assert_eq!(l[0], ("first".to_string(), "{\"first\": 0}".to_string()));
    assert_eq!(l.last().unwrap(), &("{}".to_string(), "{}".to_string()));
}

#[test]
fn the_variables_missing() {
    let path = format!("{}/tests/fixtures/countries.json", env!("CARGO_MANIFEST_DIR"));
    let schema = gqlls::introspection::read(&std::fs::read_to_string(&path).unwrap(), &path).unwrap();
    let fill = |text: &str, json: &str| {
        gqlls::operation::fill(&schema, &text.replacen('|', "", 1), text.find('|').unwrap(), json)
    };
    let q = "query A($code: ID!, $n: Int!, $o: Int, $d: Int! = 1) {\n  x|\n}";
    // the required alone: an optional one, or one with a default, may be left out
    assert_eq!(fill(q, "").as_deref(), Some("{ \"code\": \"\", \"n\": 0 }"));
    assert_eq!(fill(q, "{}").as_deref(), Some("{ \"code\": \"\", \"n\": 0 }"));
    // what is there stays as it is
    assert_eq!(fill(q, "{\"code\":\"JP\"}").as_deref(), Some("{\"code\":\"JP\", \"n\": 0}"));
    assert_eq!(fill(q, "{\n  \"n\": 3\n}").as_deref(), Some("{\n  \"n\": 3,\n  \"code\": \"\"\n}"));
    assert_eq!(fill(q, "{\"code\": \"\", \"n\": 1}"), None);
    // no JSON, or the definitions being written
    assert_eq!(fill(q, "{\"code\": "), None);
    assert_eq!(fill("query A($co|: ID!) { x }", ""), None);
    assert_eq!(fill("query A { x| }", ""), None);
}

#[test]
fn a_fragment_of_the_name_of_the_operation() {
    let d = dir("same-name", &[]);
    let ws = workspace(Some(d.clone()));
    let text = "query F { ...F }\nfragment F on Root { orders { id } }\n";
    let op = operation::operation(&ws, &d.join("q.graphql"), text, 3, None).unwrap();
    assert_eq!(op.query, "query F { ...F }\nfragment F on Root { orders { id } }");
    let _ = std::fs::remove_dir_all(d);
}

/// The text of an operation of q.graphql, or why not; the files beside it on the disk
fn sent(name: &str, text: &str, at: &str, beside: &[(&str, &str)]) -> Result<String, String> {
    let d = dir(name, beside);
    let ws = workspace(Some(d.clone()));
    let r = operation::operation(&ws, &d.join("q.graphql"), text, text.find(at).unwrap(), None);
    let _ = std::fs::remove_dir_all(&d);
    r.map(|o| o.query).map_err(|e| e.replace(&format!("{}/", d.display()), ""))
}

#[test]
fn after_a_broken_definition() {
    let text = "query Broken($x: ID!) {\n  node\n\nquery Good($id: ID!) {\n  order(id: $id) { ...F }\n}\nfragment F on Order { id }\n";
    let good = "query Good($id: ID!) {\n  order(id: $id) { ...F }\n}\nfragment F on Order { id }";
    assert_eq!(sent("broken-1", text, "order", &[]).unwrap(), good);
    assert!(sent("broken-2", text, "node", &[]).unwrap_err().starts_with("The operation does not read"));
    // the same by a selection, its place in the file and its variables
    let d = dir("broken-3", &[]);
    let ws = workspace(Some(d.clone()));
    let from = text.find("query Good").unwrap();
    let to = text.find("\nfragment").unwrap();
    let op = operation::operation(&ws, &d.join("q.graphql"), text, 0, Some((from, to))).unwrap();
    assert_eq!(op.query, good);
    assert_eq!((op.pieces[0].line, op.pieces[1].line), (3, 6));
    assert_eq!(serde_json::to_string(&op.variables).unwrap(), r#"{"id":null}"#);
    let schema = ws.schema.as_ref().unwrap();
    assert_eq!(operation::fill(schema, text, text.find("order").unwrap(), "").unwrap(), "{ \"id\": \"\" }");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_fragments_that_stop_an_operation() {
    let q = "query A { ...F }\n";
    for (n, text, want) in [
        ("x1", "fragment F on Root { order(", "The fragment F does not read: f.gql:1"),
        ("x2", "fragment F on Root { ...G }\nfragment G on Root { order(", "The fragment G does not read: f.gql:2"),
        ("x3", "fragment F on Root { ...Missing }", "No fragment Missing (of F)"),
        ("x4", "fragment F on Root { ...G }\nfragment G on Root { ...F }", "The fragments go round: F -> G -> F"),
        ("x5", "fragment F on Root { a }\nfragment F on Root { b }", "The fragment F is twice: f.gql:1 and f.gql:2"),
    ] {
        assert_eq!(sent(n, q, "A", &[("f.gql", text)]).unwrap_err(), want);
    }
    // what is not of the operation does not stop it
    let beside = [("f.gql", "fragment F on Root { orders { id } }\nfragment G on Root { order(\n")];
    assert_eq!(sent("x6", q, "A", &beside).unwrap(), "query A { ...F }\nfragment F on Root { orders { id } }");
}

#[test]
fn a_long_chain_of_fragments() {
    let n = 20_000;
    let mut text: String = (1..n).map(|i| format!("fragment F{i} on Root {{ ...F{} }}\n", i + 1)).collect();
    text.push_str(&format!("fragment F{n} on Root {{ orders {{ id }} }}\n"));
    let started = std::time::Instant::now();
    let query = sent("chain", "query A { ...F1 }\n", "A", &[("f.gql", &text)]).unwrap();
    assert_eq!(query.lines().count(), n + 1);
    assert!(query.lines().nth(1).unwrap().starts_with(&format!("fragment F{n} ")));
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn a_selection_is_read_by_itself() {
    let d = dir("selection", &[]);
    let ws = workspace(Some(d.clone()));
    let ask = |text: &str, from: &str| {
        let range = Some((text.find(from).unwrap(), text.len()));
        operation::operation(&ws, &d.join("q.graphql"), text, 0, range).map(|o| o.query)
    };
    // two, one of them not read: neither is taken for the other
    assert_eq!(ask("mutation Delete { remove }\nquery B { y", "mutation").unwrap_err(), "Select one operation");
    // from the blank line above, or the end of a broken one
    let text = "query Bad { x # \u{451}\u{1F600}\r\n\r\nquery Good { y }";
    for from in ["\r\n\r\n", "\r\nquery", "query Good", "x #"] {
        assert_eq!(ask(text, from).as_deref(), Ok("query Good { y }"), "{from:?}");
    }
    assert_eq!(ask("query A { a { b }\n}\n{ c }", "a {").as_deref(), Ok("{ c }"));
    assert!(ask("query A { a", "query").unwrap_err().starts_with("The operation does not read"));
    let _ = std::fs::remove_dir_all(d);
}

/// Each operation that reads, beside each definition that does not, above it and below
#[test]
fn every_operation_beside_every_broken_definition() {
    let good = [
        "query Good { y }",
        "query Good($a: ID!) {\n  y(a: $a) { query { z } }\n}",
        "{ y }",
        "{\n  y { z }\n}",
        "mutation Good\n{\n  y\n}",
        "  query Good { y }",
        "  subscription Good($a: ID) { y }",
        "query Good { y(a: \"} \u{451}\") } # {",
    ];
    let broken = [
        "query Bad { x",
        "query Bad {\n  x {\n    z\n  }",
        "query Bad {",
        "query Bad($a: ID {\n  x\n}",
        "{ x { z }",
        "query Bad { x(a: \"\u{1F600}",
        "query Bad { ..",
        "query Bad { x(a: { b: [1, }) }",
        "fragment Bad on T { x",
        "mutation Bad { x } }",
        "query Bad { x \u{451} }",
    ];
    let d = dir("beside", &[]);
    let ws = workspace(Some(d.clone()));
    let path = d.join("q.graphql");
    for g in good {
        for b in broken {
            for gap in ["\n", "\n\n", "\n# { \u{451}\n"] {
                for eol in ["\n", "\r\n"] {
                    let lines = |t: String| t.replace('\n', eol);
                    let above = lines(format!("{b}{gap}{g}{gap}{b}\n"));
                    let body = lines(g.trim_start().trim_end_matches(" # {").to_string());
                    let from = lines(format!("{b}{gap}{g}")).len() - lines(g.trim_start().to_string()).len();
                    let to = from + body.len();
                    for at in [from, from + 1, from + body.len() / 2, to] {
                        if !above.is_char_boundary(at) {
                            continue;
                        }
                        let op = operation::operation(&ws, &path, &above, at, None);
                        assert_eq!(op.map(|o| o.query).as_deref(), Ok(body.as_str()), "at {at} of {above:?}");
                    }
                    // selected, and with the blanks before it
                    for start in [from, from - 1] {
                        let op = operation::operation(&ws, &path, &above, 0, Some((start, to)));
                        assert_eq!(op.map(|o| o.query).as_deref(), Ok(body.as_str()), "from {start} of {above:?}");
                    }
                    // all of it is never one
                    let all = operation::operation(&ws, &path, &above, 0, Some((0, above.len())));
                    if !b.starts_with("fragment") {
                        assert!(all.is_err(), "{above:?}");
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
}
