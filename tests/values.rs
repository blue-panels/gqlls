//! The values of the responses, offered in the JSON of the variables.

use gqlls::introspection;
use gqlls::operation::variables;
use gqlls::values::{Source, question};
use gqlls::workspace::Workspace;

fn workspace() -> Workspace {
    let path = format!("{}/tests/fixtures/countries.json", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap();
    Workspace { schema: Some(introspection::read(&json, &path).unwrap()), ..Workspace::default() }
}

const CONTINENTS: &str = "query A($filter: ContinentFilterInput) { continents(filter: $filter) { code } }";

/// What is offered at the "|" of the variables: label, insert, detail, and the query to ask by
fn offered(ws: &Workspace, op: &str, json: &str, asked: bool) -> Vec<(String, String, String, Option<String>)> {
    let at = json.find('|').unwrap();
    variables(ws, op, op.len() / 2, &json.replacen('|', "", 1), at, asked)
        .into_iter()
        .map(|i| {
            let ask = i.data.as_ref().and_then(|d| d["ask"].as_str()).map(String::from);
            (i.label, i.insert_text.unwrap_or_default(), i.detail.unwrap_or_default(), ask)
        })
        .collect()
}

fn take(ws: &mut Workspace, query: &str, body: &str) -> usize {
    let schema = ws.schema.clone().unwrap();
    ws.values.take(&schema, query, body)
}

const BODY: &str = r#"{"data":{"continents":[{"code":"AF","name":"Africa"},{"code":"AS","name":"Asia"},{"code":"EU","name":"Europe"}]}}"#;

#[test]
fn asked_of_the_server_then_offered() {
    let mut ws = workspace();
    // none known: one item, the query of it; typed a quote alone, nothing in the way
    let l = offered(&ws, CONTINENTS, r#"{"filter": {"code": {"in": ["|"]}}}"#, true);
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!(l[0].0, "Ask the server: code, name of continents");
    let query = l[0].3.clone().unwrap();
    assert_eq!(query, "query Values { continents { code name } }");
    assert!(offered(&ws, CONTINENTS, r#"{"filter": {"code": {"in": ["|"]}}}"#, false).is_empty());

    assert_eq!(take(&mut ws, &query, BODY), 1);
    let l = offered(&ws, CONTINENTS, r#"{"filter": {"code": {"in": ["|"]}}}"#, true);
    let l: Vec<_> = l.iter().map(|(a, b, c, _)| (a.as_str(), b.as_str(), c.as_str())).collect();
    assert_eq!(l, [("AF", "AF", "Africa"), ("AS", "AS", "Asia"), ("EU", "EU", "Europe")]);
    // by what is typed, of the value or of its name
    assert_eq!(offered(&ws, CONTINENTS, r#"{"filter": {"code": {"eq": "e|"}}}"#, true).len(), 1);
    assert_eq!(offered(&ws, CONTINENTS, r#"{"filter": {"code": {"eq": "afr|"}}}"#, true)[0].0, "AF");
    // out of quotes, with them
    let l = offered(&ws, CONTINENTS, r#"{"filter": {"code": {"eq": |}}}"#, true);
    assert!(l.iter().any(|i| i.1 == "\"EU\""), "{l:?}");
    // a pattern takes no value
    assert!(offered(&ws, CONTINENTS, r#"{"filter": {"code": {"regex": "|"}}}"#, true).is_empty());
    ws.values.forget();
    assert!(offered(&ws, CONTINENTS, r#"{"filter": {"code": {"in": ["|"]}}}"#, true)[0].3.is_some());
}

#[test]
fn where_the_variable_stands() {
    let mut ws = workspace();
    take(&mut ws, "{ continents { code name } }", BODY);
    // a filter by an object: its code; the variable deep in the filter written in the query
    let op = "query C($f: CountryFilterInput) { countries(filter: $f) { name } }";
    assert_eq!(offered(&ws, op, r#"{"f": {"continent": {"eq": "|"}}}"#, true).len(), 3);
    let op = "query C($eq: String) { countries(filter: {continent: {eq: $eq}}) { name } }";
    assert_eq!(offered(&ws, op, r#"{"eq": "|"}"#, true)[2].0, "EU");
    // an argument that is a field of what comes
    let op = "query C($code: ID!) { country(code: $code) { name } }";
    let l = offered(&ws, op, r#"{"code": "|"}"#, true);
    assert_eq!(l[0].3.as_deref(), Some("query Values { countries { code name } }"));
    // the same with no quotes yet, among the empty value
    let op = "query C($code: ID!) { continent(code: $code) { name } }";
    assert!(offered(&ws, op, r#"{"code": |}"#, true).iter().any(|i| i.0 == "AS"));
}

#[test]
fn taken_of_every_response() {
    let mut ws = workspace();
    // an alias, a fragment, objects in objects; rows without a name get it later
    let query = "query Q { all: countries { ...F continent { c: code } } }\nfragment F on Country { code name }";
    let body = r#"{"data":{"all":[{"code":"CZ","name":"Czech Republic","continent":{"c":"EU"}},{"code":"JP","name":"Japan","continent":{"c":"AS"}}]}}"#;
    assert_eq!(take(&mut ws, query, body), 2);
    let of = |ws: &Workspace, ty: &str, field: &str| -> Vec<(String, String)> {
        ws.values
            .of(&Source { ty: ty.into(), field: field.into() })
            .iter()
            .map(|k| (k.value.as_str().unwrap().to_string(), k.label.clone()))
            .collect()
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(of(&ws, "Country", "code"), [pair("CZ", "Czech Republic"), pair("JP", "Japan")]);
    assert_eq!(of(&ws, "Country", "name"), [pair("Czech Republic", "CZ"), pair("Japan", "JP")]);
    assert_eq!(of(&ws, "Continent", "code"), [pair("EU", ""), pair("AS", "")]);
    take(&mut ws, "{ continents { code name } }", BODY);
    assert_eq!(of(&ws, "Continent", "code"), [pair("EU", "Europe"), pair("AS", "Asia"), pair("AF", "Africa")]);
    // no data, no JSON, another shape than asked: nothing
    assert_eq!(take(&mut ws, "{ continents { code } }", r#"{"errors":[]}"#), 0);
    assert_eq!(take(&mut ws, "{ continents { code } }", "<html>"), 0);
    assert_eq!(take(&mut ws, "{ continents { code } }", r#"{"data":{"continents":7}}"#), 0);
}

#[test]
fn the_question() {
    let sdl = "type Query { users(first: Int, by: String): [User!]! posts(of: ID!): [Post] } \
               type User { id: ID! title: String } type Post { id: ID! }";
    let schema = apollo_compiler::Schema::parse_and_validate(sdl, "s.graphql").unwrap();
    let ask = |ty: &str| question(&schema, &Source { ty: ty.into(), field: "id".into() });
    // cut where it may be
    assert_eq!(ask("User").unwrap().0, "query Values { users(first: 200) { id title } }");
    // a list that wants an argument cannot be asked for
    assert!(ask("Post").is_none());
}
