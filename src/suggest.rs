//! "Did you mean": the names near one that is not in the schema.
//!
//! apollo-compiler tells what is wrong as a text alone, the names in it in backquotes; the test of
//! this module has each of those texts, so that a new version that words them otherwise is seen.

use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;

/// The names told, at most
const MOST: usize = 3;

/// How many letters are to be put in, taken out, changed or swapped with the next to make `b` of
/// `a`; a letter of the other case is no change, only names that differ in nothing else are 1 apart
fn distance(a: &str, b: &str) -> usize {
    if a == b {
        return 0;
    }
    let (a, b) = (a.to_ascii_lowercase().into_bytes(), b.to_ascii_lowercase().into_bytes());
    if a == b {
        return 1;
    }
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        rows[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = d;
        }
    }
    rows[a.len()][b.len()]
}

/// The names near `wrong`, the nearest first: as graphql-js, two letters in five may differ
fn near(wrong: &str, names: impl IntoIterator<Item = String>) -> Vec<String> {
    let limit = wrong.len() * 2 / 5 + 1;
    let mut found: Vec<(usize, String)> = names
        .into_iter()
        .filter(|n| !n.starts_with("__"))
        .map(|n| (distance(wrong, &n), n))
        .filter(|(d, _)| *d <= limit)
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().take(MOST).map(|(_, n)| n).collect()
}

/// The fields of a type, or of an input type
fn fields(schema: &Schema, ty: &str) -> Vec<String> {
    match schema.types.get(ty) {
        Some(ExtendedType::Object(t)) => t.fields.keys().map(|n| n.to_string()).collect(),
        Some(ExtendedType::Interface(t)) => t.fields.keys().map(|n| n.to_string()).collect(),
        Some(ExtendedType::InputObject(t)) => t.fields.keys().map(|n| n.to_string()).collect(),
        _ => vec![],
    }
}

/// The arguments of `Type.field` or of `@directive`, with what may stand after the name
fn arguments(schema: &Schema, of: &str) -> Vec<String> {
    let of = of.split('(').next().unwrap_or(of);
    if let Some(d) = of.strip_prefix('@') {
        let found = schema.directive_definitions.get(d);
        return found.map(|d| d.arguments.iter().map(|a| a.name.to_string()).collect()).unwrap_or_default();
    }
    let Some((ty, field)) = of.split_once('.') else { return vec![] };
    let found = schema.type_field(ty, field);
    found.map(|f| f.arguments.iter().map(|a| a.name.to_string()).collect()).unwrap_or_default()
}

/// The message of a problem, with the names that may have been meant
pub fn with_names(message: String, schema: &Schema, doc: &ast::Document) -> String {
    let quoted: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
    let one = quoted.first().copied().unwrap_or("");
    let two = quoted.get(1).copied().unwrap_or("");
    let names = if message.contains(" does not have a field `") {
        near(two, fields(schema, one))
    } else if message.starts_with("the argument `") && message.contains("` is not supported by `") {
        near(one, arguments(schema, two))
    } else if message.starts_with("cannot find type `") {
        near(one, schema.types.keys().map(|n| n.to_string()))
    } else if message.starts_with("cannot find directive `") {
        near(one.trim_start_matches('@'), schema.directive_definitions.keys().map(|n| n.to_string()))
            .into_iter()
            .map(|n| format!("@{n}"))
            .collect()
    } else if message.starts_with("cannot find fragment `") {
        near(
            one,
            doc.definitions.iter().filter_map(|d| d.as_fragment_definition()).map(|f| f.name.to_string()),
        )
    } else if message.starts_with("value `") && message.contains("` does not exist on `") {
        match schema.types.get(two) {
            Some(ExtendedType::Enum(e)) => near(one, e.values.keys().map(|n| n.to_string())),
            _ => vec![],
        }
    } else if message.starts_with("field `") && message.contains("` does not exist on `") {
        near(one, fields(schema, two))
    } else {
        vec![]
    };
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.as_slice() {
        [] => message,
        [name] => format!("{message}. Did you mean {name}?"),
        [first @ .., last] => format!("{message}. Did you mean {} or {last}?", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        assert_eq!(distance("name", "name"), 0);
        assert_eq!(distance("Name", "name"), 1);
        assert_eq!(distance("nmae", "name"), 1);
        assert_eq!(distance("capitall", "capital"), 1);
        assert_eq!(distance("", "abc"), 3);
    }

    #[test]
    fn every_message() {
        let schema = Schema::parse_and_validate(
            "type Query { orders(first: Int, status: Status, filter: Filter): [Order!]! }\n\
             type Order { id: ID! customer: String total: Float }\n\
             enum Status { PAID SHIPPED }\n\
             input Filter { limit: Int status: Status }",
            "s",
        )
        .unwrap();
        for (query, want) in [
            ("{ orders { custmer } }", "Did you mean `customer`?"),
            ("{ order { id } }", "Did you mean `orders`?"),
            ("{ orders(frist: 1) { id } }", "Did you mean `first`?"),
            ("query($s: Statsu) { orders(status: $s) { id } }", "Did you mean `Status`?"),
            ("{ orders { id @skp(if: true) } }", "Did you mean `@skip`?"),
            ("{ orders { id @skip(iff: true, if: true) } }", "Did you mean `if`?"),
            ("{ orders { ...Feilds } } fragment Fields on Order { id }", "Did you mean `Fields`?"),
            ("{ orders(status: PAYD) { id } }", "Did you mean `PAID`?"),
            ("{ orders(filter: { limti: 1 }) { id } }", "Did you mean `limit`?"),
        ] {
            let doc = ast::Document::parse(query, "q").unwrap();
            let errors = doc.to_executable_validate(&schema).unwrap_err().errors;
            let told: Vec<String> =
                errors.iter().map(|d| with_names(d.error.to_string(), &schema, &doc)).collect();
            assert!(told.iter().any(|m| m.ends_with(want)), "{query}: {told:?}");
        }
        // nothing near: the message alone
        let doc = ast::Document::parse("{ orders { zzzzzzzz } }", "q").unwrap();
        let errors = doc.to_executable_validate(&schema).unwrap_err().errors;
        let m = with_names(errors.iter().next().unwrap().error.to_string(), &schema, &doc);
        assert!(!m.contains("Did you mean"), "{m}");
    }
}
