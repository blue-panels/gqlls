//! gqlls/extract: the values of an operation made its variables.

use apollo_compiler::{ExecutableDocument, Schema, validation::Valid};
use gqlls::extract::{To, extract};
use std::ops::Range;

const SDL: &str = "type Query { orders(first: Int, filter: Filter, ids: [ID!]): [Order!]! order(id: ID!): Order }\n\
                   type Mutation { add(customer: String!, total: Float!, status: Status): Order }\n\
                   type Order { id: ID! notes(first: Int = 5, like: String): [String] orders(first: Int): [Order] }\n\
                   input Filter { status: Status total: Range name: String } input Range { min: Float max: Float }\n\
                   enum Status { NEW PAID }";

fn schema() -> Valid<Schema> {
    Schema::parse_and_validate(SDL, "s").unwrap()
}

/// The text with the edits, and the JSON
fn done(text: &str, at: &str, range: Option<Range<usize>>, to: To) -> Result<(String, String), String> {
    let e = extract(&schema(), text, text.find(at).unwrap(), range, to)?;
    let mut out = text.to_string();
    for e in &e.edits {
        out.replace_range(e.from..e.to, &e.text);
    }
    ExecutableDocument::parse_and_validate(&schema(), &out, "q").unwrap_or_else(|e| panic!("{out}\n{e}"));
    Ok((out, e.variables.map(|v| v.text).unwrap_or_default()))
}

fn all(text: &str) -> (String, String) {
    done(text, "{", None, To::Json("")).unwrap()
}

#[test]
fn the_values_of_an_operation() {
    assert_eq!(
        all("mutation Add {\n  add(customer: \"Il\\\"ia\", total: 1.50, status: PAID) { id }\n}"),
        (
            "mutation Add($customer: String!, $total: Float!, $status: Status) {\n  \
             add(customer: $customer, total: $total, status: $status) { id }\n}"
                .to_string(),
            r#"{ "customer": "Il\"ia", "total": 1.50, "status": "PAID" }"#.to_string()
        )
    );
    // an object whole, a list; no name; null and the directives stay
    assert_eq!(
        all("{ orders(filter: { total: { min: 1 }, name: \"\"\"a\n  b\"\"\" }, ids: [1, \"x\"], first: null) @include(if: true) { id } }"),
        (
            "query($filter: Filter, $ids: [ID!]) { orders(filter: $filter, ids: $ids, first: null) @include(if: true) { id } }"
                .to_string(),
            r#"{ "filter": { "total": { "min": 1 }, "name": "a\nb" }, "ids": [1, "x"] }"#.to_string()
        )
    );
}

#[test]
fn the_names_taken_and_what_is_there() {
    // of the operation, of the JSON; one argument with one value is one variable
    let text = "query Q($first: Int) {\n  orders(first: $first) {\n    notes(first: 1, like: \"a\")\n    orders(first: 2) { id }\n    \
                notes(first: 1, like: \"a\")\n  }\n}";
    let (out, json) = done(text, "orders", None, To::Json("{\n  \"first\": 7,\n  \"like\": 0\n}\n")).unwrap();
    assert_eq!(
        out,
        "query Q($first: Int, $first2: Int, $like2: String, $first3: Int) {\n  orders(first: $first) {\n    \
         notes(first: $first2, like: $like2)\n    orders(first: $first3) { id }\n    notes(first: $first2, like: $like2)\n  }\n}"
    );
    assert_eq!(json, "{\n  \"first\": 7,\n  \"like\": 0,\n  \"first2\": 1,\n  \"like2\": \"a\",\n  \"first3\": 2\n}");
    // an object that has a variable gives the rest of its fields
    let (out, json) =
        done("query Q($s: Status) { orders(filter: { status: $s, total: { max: 9 } }) { id } }", "orders", None, To::Json("")).unwrap();
    assert_eq!(out, "query Q($s: Status, $total: Range) { orders(filter: { status: $s, total: $total }) { id } }");
    assert_eq!(json, "{ \"total\": { \"max\": 9 } }");
}

#[test]
fn the_values_selected() {
    let text = "{ orders(first: 3, filter: { name: \"n\", total: { min: 1, max: 2 } }) { id } }";
    let of = |s: &str| {
        let i = text.find(s).unwrap();
        done(text, "{", Some(i..i + s.len()), To::Json("")).map(|r| r.1)
    };
    assert_eq!(of("3").unwrap(), "{ \"first\": 3 }");
    assert_eq!(of("first: 3").unwrap(), "{ \"first\": 3 }");
    assert_eq!(of("max: 2").unwrap(), "{ \"max\": 2 }");
    assert_eq!(of("{ min: 1, max: 2 }").unwrap(), "{ \"total\": { \"min\": 1, \"max\": 2 } }");
    assert_eq!(of("{ id }").unwrap_err(), "No values there to make variables of");
}

#[test]
fn the_values_as_defaults() {
    let text = "query Q {\n  orders(first: 2, filter: { status: NEW, name: \"a\" }) { id }\n}\n";
    let (out, json) = done(text, "orders", None, To::Defaults).unwrap();
    assert_eq!(json, "");
    assert_eq!(
        out,
        "query Q($first: Int = 2, $filter: Filter = { status: NEW, name: \"a\" }) {\n  orders(first: $first, filter: $filter) { id }\n}\n"
    );
    let (out, _) = done("{ order(id: \"1\") { id } }", "order", None, To::Defaults).unwrap();
    assert_eq!(out, "query($id: ID! = \"1\") { order(id: $id) { id } }");
}

#[test]
fn what_is_refused() {
    let err = |text: &str, at: &str, json: &str| done(text, at, None, To::Json(json)).unwrap_err();
    assert_eq!(err("{ orders { id } }", "id", ""), "No values there to make variables of");
    assert_eq!(err("{ order(id: 1) { id } }", "id", "{ \"a\": "), "The variables are no JSON object");
    assert!(err("fragment F on Order { notes(first: 1) }\n{ order(id: 1) { ...F } }", "notes", "").starts_with("Not an operation"));
}
