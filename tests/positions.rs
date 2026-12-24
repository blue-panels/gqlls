//! Every place of the cursor in texts right and wrong: nothing panics, and what is put into a text
//! leaves it as right as it was.

use apollo_compiler::ExecutableDocument;
use gqlls::newvar::Keep;
use gqlls::text::LineIndex;
use gqlls::typeedit::{Edits, type_edit};
use gqlls::workspace::Workspace;
use gqlls::{complete, navigate, operation, schema, symbols, values};
use std::path::Path;

const SDL: &str = "type Query { obj(id: ID): Obj alpha: Int beta: Int f(x: Int): Int items(code: String): [Item] }\n\
                   type Obj { alpha: Int obj: Obj } type Item { code: String } type Mutation { delete: Int }";

fn ws() -> Workspace {
    Workspace::new(Some(schema::read(SDL, "s").unwrap().0), None)
}

fn path() -> &'static Path {
    Path::new("/nowhere/q.graphql")
}

const TEXTS: &[&str] = &[
    "",
    "\r\n",
    "{alpha}",
    "{ # \u{1F600}\r\n alpha }",
    "query Q($x: Int) { f(x: $x) }",
    "{\n  a: alpha\n  obj(id: \"\u{e9}, #\") { alpha } # end\n  alpha @skip(if: true)\n}\n",
    "{ alpha,obj{alpha,obj{alpha}} }",
    "query A {\nquery B { ...F }\nfragment F on Query { beta }",
    "{ f(x: ) }\n# @variables {%\n# }{\n# %}",
    "{ f(x: ) }\n# @variables {%\n# { \"y\": \"\u{e9}\" }\n# %}\n",
    "query A { f(x: ) } query B { beta }\n# @variables {%\n# {}\n# %}",
    "{\u{e9}}",
    "{alpha\n",
    "{ f(x: \"\u{1F600}",
    "\"\"\"\u{e9}",
];

fn applied(text: &str, edits: Edits) -> String {
    let mut out = text.to_string();
    for e in edits.edits {
        out.replace_range(e.from..e.to, &e.text);
    }
    out
}

#[test]
fn nothing_panics() {
    let ws = ws();
    let schema = ws.schema.as_ref().unwrap();
    for text in TEXTS {
        symbols::of(text);
        gqlls::format::edits(text, 0..text.len(), "  ");
        for i in 0..=text.len() + 1 {
            // any byte for the requests that give one, the start of a character for the others
            let _ = gqlls::typeedit::type_at(schema, text, i);
            for mode in ["fields", "fragment", "query"] {
                let _ = type_edit(schema, text, i, "Query", mode, &[], None, Keep::InFile);
            }
            for end in [i, text.len()] {
                let _ = operation::operation(&ws, path(), text, 0, Some((i, end)));
            }
            operation::variables(&ws, "query Q($code: String) { items(code: $code) { code } }", 0, text, i, true);
            let index = LineIndex::new(text);
            let at = index.offset(index.position(i));
            complete::at(&ws, path(), text, at);
            navigate::hover(&ws, path(), text, at);
            navigate::definition(&ws, path(), text, at);
            navigate::references(&ws, path(), text, at, true);
            operation::variables_block(text, at);
            operation::fill(schema, text, at, "");
            let _ = operation::operation(&ws, path(), text, at, None);
        }
    }
}

#[test]
fn a_type_put_anywhere_leaves_the_text_right() {
    let ws = ws();
    let schema = ws.schema.as_ref().unwrap();
    let mut tried = 0;
    for text in TEXTS.iter().filter(|t| ExecutableDocument::parse_and_validate(schema, **t, "q").is_ok()) {
        for i in 0..=text.len() {
            for ty in ["Query", "Obj"] {
                for (mode, chosen) in [("fields", vec!["alpha".to_string()]), ("fields", vec![]), ("fragment", vec![])] {
                    let Ok(edits) = type_edit(schema, text, i, ty, mode, &chosen, None, Keep::InFile) else { continue };
                    let spread = edits.edits.len();
                    let out = applied(text, edits);
                    // a fragment with no place for its spread is right but not used
                    let ok = match ExecutableDocument::parse_and_validate(schema, &out, "q") {
                        Ok(_) => true,
                        // one field with two arguments is the user's to settle, the text is right
                        Err(e) if e.errors.iter().all(|d| d.error.to_string().contains("conflicting")) => true,
                        Err(e) => {
                            let errors: Vec<String> = e.errors.iter().map(|d| d.error.to_string()).collect();
                            println!("{errors:?}");
                            mode == "fragment" && spread == 1 && errors.len() == 1
                        }
                    };
                    assert!(ok, "{mode} of {ty} at {i} of {text:?}: {out:?}");
                    // and what was there is there
                    let plain = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
                    let (mut rest, all) = (plain(text).chars().collect::<Vec<_>>().into_iter().peekable(), plain(&out));
                    all.chars().for_each(|c| {
                        rest.next_if_eq(&c);
                    });
                    assert!(rest.peek().is_none(), "{mode} at {i} of {text:?}: {out:?}");
                    tried += 1;
                }
            }
        }
    }
    assert!(tried > 200, "{tried}");
}

#[test]
fn values_made_variables_anywhere_leave_the_text_right() {
    let ws = ws();
    let schema = ws.schema.as_ref().unwrap();
    let mut tried = 0;
    for text in TEXTS {
        let right = ExecutableDocument::parse_and_validate(schema, *text, "q").is_ok();
        for from in 0..=text.len() {
            for to in [from, from + 1, from + 7, text.len()] {
                for keep in [Keep::InFile, Keep::ByClient] {
                    let range = (from != to).then_some(from..to);
                    let Ok(edits) = gqlls::extract::extract(schema, text, from, range, "", keep) else { continue };
                    let out = applied(text, edits);
                    if right {
                        ExecutableDocument::parse_and_validate(schema, &out, "q")
                            .unwrap_or_else(|e| panic!("{from}..{to} of {text:?}: {out:?}\n{e}"));
                        tried += 1;
                    }
                }
            }
        }
    }
    assert!(tried > 20, "{tried}");
}

#[test]
fn a_new_variable_has_its_value_in_the_block_of_its_operation() {
    let ws = ws();
    for (text, blocks) in [
        ("query A { f(x: ) } query B { beta }\n# @variables {%\n# {}\n# %}", 2),
        ("query A { f(x: ) } # c\n# @variables {%\n# {}\n# %}", 1),
        ("query A { f(x: ) }", 1),
    ] {
        let at = text.find(')').unwrap();
        let items = complete::at(&ws, path(), text, at);
        let item = items.iter().find(|i| i.label == "$x").expect("a new variable");
        let index = LineIndex::new(text);
        let mut edits: Vec<(usize, String)> = vec![(at, "$x".to_string())];
        for e in item.additional_text_edits.as_ref().unwrap() {
            edits.push((index.offset(e.range.start), e.new_text.clone()));
        }
        edits.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = text.to_string();
        for (i, t) in edits {
            out.insert_str(i, &t);
        }
        ExecutableDocument::parse_and_validate(ws.schema.as_ref().unwrap(), &out, "q").unwrap_or_else(|e| panic!("{out}\n{e}"));
        let block = operation::variables_block(&out, out.find("\"x\"").unwrap()).unwrap();
        assert_eq!(block.operation, 0, "{out}");
        serde_json::from_str::<serde_json::Value>(&block.json).unwrap();
        assert_eq!(out.matches("@variables").count(), blocks, "{out}");
    }
}

#[test]
fn a_value_with_quotes() {
    let mut ws = ws();
    let query = "query Q($code: String) { items(code: $code) { code } }";
    let body = r#"{"data":{"items":[{"code":"a\"b\\c"}]}}"#;
    assert_eq!(ws.values.take(ws.schema.as_ref().unwrap(), "{ items { code } }", body), 1);
    // inside the quotes, with a part typed, and without quotes
    for (json, at, typed) in [
        (r#"{"code":""}"#, 9, 0),
        (r#"{"code":"a\""}"#, 12, 3),
        (r#"{"code":}"#, 8, 0),
    ] {
        let items = operation::variables(&ws, query, 0, json, at, true);
        let item = items.iter().find(|i| i.label == "a\"b\\c").unwrap_or_else(|| panic!("{json}: {items:?}"));
        let mut out = json.to_string();
        out.replace_range(at - typed..at, item.insert_text.as_ref().unwrap());
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{out}: {e}"));
        assert_eq!(v["code"], "a\"b\\c");
    }
}

#[test]
fn a_fragment_spread_over_and_over() {
    let ws = ws();
    let mut query = String::from("{ ...F0 }\n");
    for i in 0..50 {
        query.push_str(&format!("fragment F{i} on Query {{ ...F{0} ...F{0} }}\n", i + 1));
    }
    query.push_str("fragment F50 on Query { alpha }");
    let started = std::time::Instant::now();
    let mut known = values::Values::default();
    assert_eq!(known.take(ws.schema.as_ref().unwrap(), &query, r#"{"data":{"alpha":1}}"#), 1);
    assert!(started.elapsed().as_secs() < 2);
}

#[test]
fn operations_that_touch() {
    let ws = ws();
    let ask = |text: &str, at: &str, all: bool| {
        let range = all.then_some((0, text.len()));
        operation::operation(&ws, path(), text, text.find(at).unwrap(), range).map(|o| o.query)
    };
    assert_eq!(ask("mutation M{delete}query Q{alpha}", "query", false).as_deref(), Ok("query Q{alpha}"));
    assert_eq!(ask("mutation M{delete}query Q{alpha}", "tation", false).as_deref(), Ok("mutation M{delete}"));
    assert_eq!(ask("mutation M{delete}query Q{", "delete", false).as_deref(), Ok("mutation M{delete}"));
    for text in ["mutation M{delete}query Q{", "mutation M{delete}{", "mutation M{delete} query Q{alpha}"] {
        assert_eq!(ask(text, "M", true).unwrap_err(), "Select one operation", "{text}");
    }
    // a selection at the start of a line is that of the field above, when all the braces close
    let text = "query Bad {\nquery Q{ obj\n{alpha} }";
    assert_eq!(ask(text, "query Q", false).as_deref(), Ok("query Q{ obj\n{alpha} }"));
}
