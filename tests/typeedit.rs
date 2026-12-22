//! A type of the schema put into a file: its fields, a fragment of it, a query of it.

use gqlls::introspection;
use gqlls::typeedit::type_edit;

fn schema() -> apollo_compiler::validation::Valid<apollo_compiler::Schema> {
    let path = format!("{}/tests/fixtures/countries.json", env!("CARGO_MANIFEST_DIR"));
    introspection::read(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
}

/// The text after the edits of a type at the "|" of text
fn apply(text: &str, ty: &str, mode: &str) -> Result<String, String> {
    let offset = text.find('|').unwrap();
    let mut out = text.replacen('|', "", 1);
    let edits = type_edit(&schema(), &out, offset, ty, mode)?;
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
    // after a field on the line: on the next
    let out = apply("query Q {\n  country(code: \"CZ\") { capital| }\n}\n", "Country", "fields").unwrap();
    assert!(out.contains("{ capital\n  awsRegion\n  code"), "{out}");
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
    assert!(out.ends_with("  }\n}\n# @variables {%\n# { \"code\": \"\" }\n# %}\n"), "{out}");
    // a type no query gives
    assert_eq!(apply("|", "State", "query").err().unwrap(), "No query gives State");
    // a name taken
    let out = apply("query Country { x }\n|", "Country", "query").unwrap();
    assert!(out.contains("query Country2($code: ID!)"), "{out}");
}
