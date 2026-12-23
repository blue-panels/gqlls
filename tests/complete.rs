//! What completion offers at each kind of place, on the schemas of countries.trevorblades.com and
//! of roots.sdl.  The cursor of a text is "|".

use gqlls::complete;
use gqlls::introspection;
use gqlls::workspace::Workspace;
use std::path::{Path, PathBuf};

fn workspace(schema: &str, root: Option<PathBuf>) -> Workspace {
    let path = format!("{}/tests/fixtures/{schema}.json", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap();
    Workspace { schema: Some(introspection::read(&json, &path).unwrap()), root, ..Workspace::default() }
}

/// The labels offered at the "|" of text
fn labels(ws: &Workspace, text: &str) -> Vec<String> {
    let offset = text.find('|').expect("a cursor |");
    let text = text.replacen('|', "", 1);
    complete::at(ws, Path::new("/nowhere/q.graphql"), &text, offset).into_iter().map(|i| i.label).collect()
}

fn has(labels: &[String], want: &[&str]) {
    for w in want {
        assert!(labels.iter().any(|l| l == w), "no {w} in {labels:?}");
    }
}

fn has_not(labels: &[String], not: &[&str]) {
    for w in not {
        assert!(!labels.iter().any(|l| l == w), "{w} in {labels:?}");
    }
}

#[test]
fn fields_of_the_type_of_the_selection() {
    let ws = workspace("countries", None);
    // a name being typed, and the space after a field
    let l = labels(&ws, "query { country(code: \"CZ\") { cu| }");
    has(&l, &["capital", "currency", "continent", "__typename"]);
    has_not(&l, &["countries", "Country"]);
    let l = labels(&ws, "query { country(code: \"CZ\") { name | }");
    has(&l, &["capital"]);
    // the root of queries, and back in it after a closed selection
    has(&labels(&ws, "{ | }"), &["country", "countries", "continents"]);
    let l = labels(&ws, "{ country(code: \"CZ\") { name } | }");
    has(&l, &["countries"]);
    has_not(&l, &["capital"]);
    // through a field of a field
    has(&labels(&ws, "{ country(code: \"CZ\") { continent { | } } }"), &["countries", "code", "name"]);
    // an alias names the field it is of
    has(&labels(&ws, "{ c: country(code: \"CZ\") { cap| } }"), &["capital"]);
}

#[test]
fn arguments_and_their_values() {
    let ws = workspace("countries", None);
    has(&labels(&ws, "{ country(co| }"), &["code"]);
    has(&labels(&ws, "{ countries(| }"), &["filter"]);
    // one given: not again
    has_not(&labels(&ws, "{ country(code: \"CZ\", | }"), &["code"]);
    // after ":" the variables of the operation
    has(&labels(&ws, "query Q($c: ID!) { country(code: | }"), &["$c"]);
    // the fields of an input object, those given not again
    let l = labels(&ws, "{ countries(filter: {| }");
    has(&l, &["code", "continent", "currency", "name"]);
    let l = labels(&ws, "{ countries(filter: {code: {eq: \"CZ\"}, | }");
    has(&l, &["continent"]);
    has_not(&l, &["code"]);
    // in an object in the object
    has(&labels(&ws, "{ countries(filter: {code: {| }"), &["eq", "in", "ne", "regex"]);
}

#[test]
fn enums_booleans_null_and_lists() {
    let ws = workspace("roots", None);
    let l = labels(&ws, "{ orders(status: | }");
    has(&l, &["PAID", "NEW", "null"]);
    let l = labels(&ws, "{ orders(status: P| }");
    has(&l, &["PAID"]);
    // a required one: no null
    has_not(&labels(&ws, "{ order(id: | }"), &["null"]);
}

#[test]
fn spreads_types_and_fragments() {
    let dir = std::env::temp_dir().join(format!("gqlls-complete-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f.gql"), "fragment Beside on Country { name }\nfragment Other on Continent { name }\n")
        .unwrap();
    let ws = workspace("countries", Some(dir.clone()));
    let l = labels(&ws, "fragment Here on Country { code }\n{ country(code: \"CZ\") { ...| } }");
    has(&l, &["Here", "Beside", "on"]);
    // a fragment on another type cannot be spread there
    has_not(&l, &["Other"]);
    // the types a fragment may be on
    let l = labels(&ws, "fragment F on |");
    has(&l, &["Country", "Continent", "Query"]);
    has_not(&l, &["String", "CountryFilterInput"]);
    let _ = std::fs::remove_dir_all(dir);

    // in a union, the types that may be in it
    let ws = workspace("roots", None);
    let l = labels(&ws, "fragment X on Thing { ... on | }");
    has(&l, &["Order", "Customer", "Node"]);
    has_not(&l, &["Change"]);
    // a union has no fields but __typename
    let l = labels(&ws, "fragment X on Thing { | }");
    assert_eq!(l, vec!["__typename"]);
}

#[test]
fn variables_directives_keywords() {
    let ws = workspace("countries", None);
    // the type of a variable: input types alone
    let l = labels(&ws, "query Q($c: | ) { x }");
    has(&l, &["ID", "String", "StringQueryOperatorInput"]);
    has_not(&l, &["Country"]);
    // after $ the names, no $ again
    has(&labels(&ws, "query Q($code: ID!) { country(code: $| }"), &["code"]);
    // the name of a new variable: those for the arguments of the root fields, no other
    let l = labels(&ws, "query Q($| ) { x }");
    assert!(!l.is_empty() && l.iter().all(|n| n.starts_with('$') && n.contains(": ")), "{l:?}");
    has(&labels(&ws, "{ country(code: \"CZ\") @| }"), &["include", "skip"]);
    // out of any definition
    has(&labels(&ws, "|"), &["query", "mutation", "subscription", "fragment"]);
    has(&labels(&ws, "query A { country(code: \"CZ\") { name } }\n|"), &["query", "fragment"]);
    // in a string or a comment: nothing
    assert!(labels(&ws, "{ country(code: \"C|Z\") { name } }").is_empty());
    assert!(labels(&ws, "# a com|ment\n{ x }").is_empty());
}

/// In the block of variables of bluerig after an operation, every line a comment: its JSON
#[test]
fn the_block_of_variables() {
    let ws = workspace("roots", None);
    let file = |block: &str| {
        format!("# @endpoint x\n\nquery Q($status: OrderStatus, $first: Int) {{ orders(status: $status) {{ id }} }}\n# @variables {{%\n{block}\n# %}}\n")
    };
    // a key: the variables not given
    let l = labels(&ws, &file("# { \"first\": 1, |"));
    has(&l, &["status"]);
    has_not(&l, &["first", "query"]);
    // a value: those of the enum
    has(&labels(&ws, &file("# { \"status\": | }")), &["PAID", "NEW", "null"]);
    // over lines, the cursor on the second
    has(&labels(&ws, &file("# {\n#   \"status\": \"P|\"\n# }")), &["PAID"]);
    // on the line that starts the block, and in a comment that is no block: nothing
    let l = labels(&ws, "query Q($s: OrderStatus) { orders { id } }\n# @variab|les {%\n# {}\n# %}\n");
    assert!(l.is_empty(), "{l:?}");
    assert!(labels(&ws, "query Q($s: OrderStatus) { orders { id } }\n# { \"s\": |\n").is_empty());
    // a scalar of any text: the empty string to be filled; on the countries, a key
    let ws = workspace("countries", None);
    let f = "query Country($code: ID!) { country(code: $code) { name } }\n# @variables {%\n";
    assert_eq!(labels(&ws, &format!("{f}# {{ \"code\": | }}\n# %}}\n")), vec!["\"\""]);
    assert_eq!(labels(&ws, &format!("{f}# {{ |\n# %}}\n")), vec!["code"]);
}

/// A field of fields comes with its braces, the cursor in them; a required argument first
#[test]
fn snippets_of_fields() {
    let ws = workspace("countries", None);
    let insert = |text: &str, label: &str| -> Option<String> {
        let offset = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        complete::at(&ws, Path::new("/nowhere/q.graphql"), &text, offset)
            .into_iter()
            .find(|i| i.label == label)
            .and_then(|i| i.insert_text)
    };
    let q = "query {\n  country(code: \"CZ\") {\n    cont|\n  }\n}";
    assert_eq!(insert(q, "continent").as_deref(), Some("continent {\n      $0\n    }"));
    // a scalar: the name alone
    assert_eq!(insert(q, "capital"), None);
    // a required argument, then the braces
    assert_eq!(insert("{ coun| }", "country").as_deref(), Some("country(code: $1) {\n  $0\n}"));
    // an optional argument only: the braces alone
    assert_eq!(insert("{ coun| }", "countries").as_deref(), Some("countries {\n  $0\n}"));
    // a line indented by a tab: a tab deeper
    assert_eq!(insert("{\n\tcountry(code: \"CZ\") {\n\t\tcont|\n\t}\n}", "continent").as_deref(),
               Some("continent {\n\t\t\t$0\n\t\t}"));
    // a bracket there already: the name alone
    assert_eq!(insert("query { country(code: \"CZ\") { cont| { name } } }", "continent"), None);
    assert_eq!(insert("{ coun|(code: \"CZ\") { name } }", "country"), None);
}

#[test]
fn all_the_fields_at_once() {
    let ws = workspace("countries", None);
    let all = |text: &str| {
        let offset = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let items = complete::at(&ws, Path::new("/nowhere/q.graphql"), &text, offset);
        items.into_iter().next().filter(|i| i.label.starts_with("all fields")).map(|i| (i.label, i.insert_text.unwrap()))
    };
    // the first of the list, a field a line, those there not again
    let (label, text) = all("{\n  country(code: \"CZ\") {\n    name\n    |\n  }\n}").unwrap();
    assert_eq!(label, "all fields of Country");
    assert!(text.starts_with("awsRegion\n    capital\n    code\n"), "{text}");
    assert!(!text.split_whitespace().any(|w| w == "name" || w == "continent"), "{text}");
    // on the line of the brace: on one line; a name typed is no field yet
    assert_eq!(all("{ continent(code: \"EU\") { | } }").unwrap().1, "code name");
    assert_eq!(all("{ continent(code: \"EU\") { name| } }").unwrap().1, "code name");
    // one left, or no field of values: none
    assert!(all("{ continent(code: \"EU\") { name | } }").is_none());
    assert!(all("{ | }").is_none());
}
