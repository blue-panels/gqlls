//! The schema of the JSON of an introspection against the SDL graphql-js, the reference
//! implementation, prints of the same JSON (tests/tool/fixtures.cjs makes the fixtures): both read
//! by apollo-compiler, the roots, the types and the directives printed by it the same.

use apollo_compiler::Schema;
use apollo_compiler::validation::Valid;
use gqlls::introspection;
use std::collections::BTreeSet;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn ours(name: &str) -> Valid<Schema> {
    introspection::read(&fixture(&format!("{name}.json")), name)
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn reference(name: &str) -> Valid<Schema> {
    let mut sdl = fixture(&format!("{name}.graphql"));
    // graphql-js 17 has @oneOf built in and does not print it; apollo-compiler 1.34 has it not
    if sdl.contains("@oneOf") && !sdl.contains("directive @oneOf") {
        sdl.push_str("\ndirective @oneOf on INPUT_OBJECT\n");
    }
    Schema::parse_and_validate(sdl, name).unwrap_or_else(|e| panic!("{name}.graphql: {}", e.errors))
}

/// The types of a schema that are not built in, by name
fn own_types(s: &Schema) -> BTreeSet<String> {
    s.types.iter().filter(|(_, t)| !t.is_built_in()).map(|(n, _)| n.to_string()).collect()
}

fn same(name: &str) {
    let (a, b) = (ours(name), reference(name));
    assert_eq!(
        a.schema_definition.query.as_ref().map(|n| n.to_string()),
        b.schema_definition.query.as_ref().map(|n| n.to_string()),
        "{name}: query"
    );
    assert_eq!(
        a.schema_definition.mutation.as_ref().map(|n| n.to_string()),
        b.schema_definition.mutation.as_ref().map(|n| n.to_string()),
        "{name}: mutation"
    );
    assert_eq!(
        a.schema_definition.subscription.as_ref().map(|n| n.to_string()),
        b.schema_definition.subscription.as_ref().map(|n| n.to_string()),
        "{name}: subscription"
    );
    assert_eq!(own_types(&a), own_types(&b), "{name}: the types");
    for t in own_types(&b) {
        assert_eq!(a.types[t.as_str()].to_string(), b.types[t.as_str()].to_string(), "{name}: {t}");
    }
    let directives = |s: &Schema| -> BTreeSet<String> {
        // @oneOf is built into graphql-js, which prints it not
        s.directive_definitions
            .values()
            .filter(|d| !d.is_built_in() && d.name != "oneOf")
            .map(|d| d.to_string())
            .collect()
    };
    assert_eq!(directives(&a), directives(&b), "{name}: the directives");
}

#[test]
fn countries() {
    same("countries");
    let s = ours("countries");
    assert!(s.types.contains_key("Country") && s.types.contains_key("Continent"));
}

/// Roots of other names, descriptions of arguments, a repeatable directive, @oneOf, @specifiedBy,
/// deprecated fields and values
#[test]
fn roots_and_the_rest() {
    same("roots");
    let s = ours("roots");
    assert_eq!(s.schema_definition.query.as_ref().unwrap().as_str(), "Root");
    assert_eq!(s.schema_definition.mutation.as_ref().unwrap().as_str(), "Change");
}

#[test]
fn the_json_may_be_the_data_or_the_schema() {
    let json: serde_json::Value = serde_json::from_str(&fixture("countries.json")).unwrap();
    let whole = introspection::to_sdl(&json).unwrap();
    assert_eq!(introspection::to_sdl(&json["data"]).unwrap(), whole);
    assert_eq!(introspection::to_sdl(&json["data"]["__schema"]).unwrap(), whole);
}

#[test]
fn what_is_no_schema() {
    let refused = r#"{"errors": [{"message": "introspection is off"}]}"#;
    match introspection::read(refused, "x") {
        Err(introspection::Error::NoSchema(m)) => assert_eq!(m, "introspection is off"),
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert!(matches!(introspection::read("{", "x"), Err(introspection::Error::Json(_))));
    assert!(matches!(introspection::read(r#"{"data": {}}"#, "x"), Err(introspection::Error::NoSchema(_))));
}
