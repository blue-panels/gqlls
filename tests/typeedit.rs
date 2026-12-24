//! A type of the schema put into a file: its fields, a fragment of it, a query of it.

use gqlls::introspection;
use gqlls::typeedit::type_edit;

fn schema() -> apollo_compiler::validation::Valid<apollo_compiler::Schema> {
    let path = format!("{}/tests/fixtures/countries.json", env!("CARGO_MANIFEST_DIR"));
    introspection::read(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
}

/// The text after the edits of a type at the "|" of text
fn apply(text: &str, ty: &str, mode: &str) -> Result<String, String> {
    chosen(text, ty, mode, &[])
}

/// The same with fields of the type chosen
fn chosen(text: &str, ty: &str, mode: &str, fields: &[&str]) -> Result<String, String> {
    let fields: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
    let offset = text.find('|').unwrap();
    let mut out = text.replacen('|', "", 1);
    let edits = type_edit(&schema(), &out, offset, ty, mode, &fields, None)?;
    for e in edits.edits {
        out.replace_range(e.from..e.to, &e.text);
    }
    Ok(out)
}

#[test]
fn fields_into_the_selection() {
    let text = "query Q {\n  country(code: \"CZ\") {\n    name\n    |\n  }\n}\n";
    let out = apply(text, "Country", "fields").unwrap();
    // its fields of values, those there not again, at the indent of the line
    assert!(out.contains("    name\n    awsRegion\n    capital\n    code\n"), "{out}");
    assert!(!out.contains("    name\n    awsRegion\n    capital\n    code\n    currencies\n    currency\n    emoji\n    emojiU\n    name"), "{out}");
    // fields of objects and lists of objects not
    assert!(!out.contains("    continent\n") && !out.contains("    states\n"), "{out}");
    // another type there: no
    assert_eq!(apply(text, "Continent", "fields").err().unwrap(), "Continent is not selected there: the selection is of Country");
    // out of a selection
    assert!(apply("|query Q { x }", "Country", "fields").is_err());
    // too many for the line they are put into: each on its own
    let out = apply("query Q {\n  country(code: \"CZ\") { capital| }\n}\n", "Country", "fields").unwrap();
    assert!(out.contains("{\n    capital\n    awsRegion\n    code\n") && out.ends_with("    phones\n  }\n}\n"), "{out}");
}

#[test]
fn a_fragment() {
    let text = "query Q {\n  country(code: \"CZ\") {\n    |\n  }\n}\n";
    let out = apply(text, "Country", "fragment").unwrap();
    assert!(out.starts_with("query Q {\n  country(code: \"CZ\") {\n    ...CountryFields\n  }\n}\n\nfragment CountryFields on Country {\n  awsRegion\n"), "{out}");
    assert!(out.ends_with("}\n"), "{out}");
    // a name taken; a selection of another type: the fragment alone
    let out = apply("fragment CountryFields on Country { code }\nquery Q { continent(code: \"EU\") { | } }\n", "Country", "fragment").unwrap();
    assert!(out.contains("fragment CountryFields2 on Country {") && !out.contains("...CountryFields2"), "{out}");
}

#[test]
fn a_query() {
    let out = apply("# @endpoint x\n|", "Country", "query").unwrap();
    assert!(out.starts_with("# @endpoint x\n\nquery Country($code: ID!) {\n  country(code: $code) {\n    awsRegion\n"), "{out}");
    assert!(out.ends_with("  }\n}\n"), "{out}");
    // a type no query gives
    assert_eq!(apply("|", "State", "query").err().unwrap(), "No query gives State");
    // a name taken
    let out = apply("query Country { x }\n|", "Country", "query").unwrap();
    assert!(out.contains("query Country2($code: ID!)"), "{out}");
}

#[test]
fn fields_chosen() {
    let text = "query Q {\n  country(code: \"CZ\") {\n    name\n    |\n  }\n}\n";
    // those chosen alone, one there not again, an object with its fields of values
    let out = chosen(text, "Country", "fields", &["name", "capital", "continent"]).unwrap();
    assert!(out.contains("    name\n    capital\n    continent {\n      code\n      name\n    }\n  }\n}\n"), "{out}");
    let out = chosen("|", "Country", "fragment", &["capital"]).unwrap();
    assert_eq!(out, "fragment CountryFields on Country {\n  capital\n}\n");
    let out = chosen("|", "Country", "query", &["capital", "continent"]).unwrap();
    assert!(out.contains("{\n    capital\n    continent {\n      code\n      name\n    }\n  }\n}"), "{out}");
    // a field of the root with a required argument
    let out = chosen("{\n  |\n}\n", "Query", "fields", &["continent"]).unwrap();
    assert!(out.starts_with("{\n  continent(code: ) {\n    code\n    name\n  }\n}"), "{out}");
    assert!(chosen(text, "Country", "fields", &["nothing"]).is_err());
}

#[test]
fn the_type_of_the_selection() {
    let at = |t: &str| gqlls::typeedit::type_at(&schema(), &t.replacen('|', "", 1), t.find('|').unwrap());
    assert_eq!(at("query Q($c: ID!) {\n  country(code: $c) {\n|  }\n}").as_deref(), Some("Country"));
    assert_eq!(at("{ country(code: 1) { continent { | } } }").as_deref(), Some("Continent"));
    assert_eq!(at("query Q {\n| x }").as_deref(), Some("Query"));
    assert_eq!(at("fragment F on Language {\n  |\n}").as_deref(), Some("Language"));
    assert_eq!(at("|{ x }"), None);
    assert_eq!(at("# a\n|\n"), None);
}

/// The operation of a root field, put into an empty file
fn of_field(schema: &apollo_compiler::Schema, root: &str, field: &str, ty: &str, fields: &[&str]) -> Result<String, String> {
    let fields: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
    let edits = type_edit(schema, "", 0, ty, "query", &fields, Some((root, field)))?;
    Ok(edits.edits.into_iter().next().unwrap().text)
}

#[test]
fn a_query_of_a_field() {
    let s = schema();
    // the field itself, not the first that gives its type; an argument that may be left out too
    assert_eq!(
        of_field(&s, "Query", "continents", "Continent", &[]).unwrap(),
        "query Continents($filter: ContinentFilterInput) {\n  continents(filter: $filter) {\n    code\n    name\n  }\n}\n"
    );
    let out = of_field(&s, "Query", "countries", "Country", &["capital", "continent"]).unwrap();
    assert!(out.contains("  countries(filter: $filter) {\n    capital\n    continent {\n      code\n      name\n    }\n  }\n"), "{out}");
    let out = of_field(&s, "Query", "country", "Country", &["capital"]).unwrap();
    assert!(out.starts_with("query Country($code: ID!) {\n  country(code: $code) {\n    capital\n  }\n}\n"), "{out}");
    // fields chosen of another type are not its own
    let out = of_field(&s, "Query", "continents", "Country", &["capital"]).unwrap();
    assert!(out.contains("    code\n    name\n"), "{out}");
    assert!(of_field(&s, "Country", "continent", "Continent", &[]).is_err());
    assert!(of_field(&s, "Query", "nothing", "Country", &[]).is_err());

    let sdl = "type Query { count(all: Boolean! = true): Int! } type Mutation { add(name: String!, note: String): Int }";
    let s = apollo_compiler::Schema::parse_and_validate(sdl, "s.graphql").unwrap();
    // a plain value has no braces; a default may be left out
    assert_eq!(
        of_field(&s, "Query", "count", "Int", &[]).unwrap(),
        "query Count($all: Boolean) {\n  count(all: $all)\n}\n"
    );
    let out = of_field(&s, "Mutation", "add", "Int", &[]).unwrap();
    assert!(out.starts_with("mutation Add($name: String!, $note: String) {\n  add(name: $name, note: $note)\n}\n"), "{out}");
}

/// What is put into a selection is laid out as the selection is
#[test]
fn as_the_selection_is_written() {
    let fields = |text: &str, names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let offset = text.find('|').unwrap();
        let mut out = text.replacen('|', "", 1);
        for e in type_edit(&schema(), &out.clone(), offset, "Country", "fields", &names, None).unwrap().edits {
            out.replace_range(e.from..e.to, &e.text);
        }
        out
    };
    let q = |set: &str| format!("query Q {{\n  country(code: 1) {set}\n}}\n");
    // one line, wherever the cursor is in it
    for set in ["{|}", "{ | }", "{|  }", "{  |}"] {
        assert_eq!(fields(&q(set), &["code", "name"]), q("{ code name }"), "{set}");
    }
    assert_eq!(fields(&q("{ code | }"), &["name", "capital"]), q("{ code name capital }"));
    assert_eq!(fields(&q("{ |code }"), &["name"]), q("{ name code }"));
    assert_eq!(fields(&q("{ code }").replace("{ code }", "{ co|de, phone }"), &["continent"]), q("{ code continent { code name } phone }"));
    // too long for it: a line for each
    let long = "{ a: code b: code c: code d: code e: code f: code g: code | h: code }";
    assert_eq!(
        fields(&q(long), &["name", "continent"]),
        q("{\n    a: code\n    b: code\n    c: code\n    d: code\n    e: code\n    f: code\n    g: code\n    name\n    continent {\n      code\n      name\n    }\n    h: code\n  }")
    );
    // lines: the brace on its own
    for set in ["{\n|\n  }", "{\n    |\n  }", "{\n    | }", "{|\n  }"] {
        assert_eq!(fields(&q(set), &["code", "name"]), q("{\n    code\n    name\n  }"), "{set}");
    }
    assert_eq!(fields(&q("{\n    code|\n    phone\n  }"), &["name"]), q("{\n    code\n    name\n    phone\n  }"));
    assert_eq!(fields(&q("{ | code\n  }"), &["name"]), q("{\n    name\n    code\n  }"));

    // the spread of a fragment
    let out = apply(&q("{ | }"), "Country", "fragment").unwrap();
    assert!(out.starts_with(&q("{ ...CountryFields }")), "{out}");
}
