//! What the compiler says, taken apart.
//!
//! apollo-compiler keeps the kinds of its errors to itself and gives a text, the names in it in
//! backquotes.  All that is known of those texts is here; the test has a query for each, so that a
//! version that words one otherwise is seen.

#[derive(Debug, PartialEq)]
pub enum Problem<'a> {
    UnknownField { ty: &'a str, name: &'a str },
    /// of: `Type.field(name:)` or `@directive(name:)`
    UnknownArgument { of: &'a str, name: &'a str },
    UnknownType(&'a str),
    /// With its @
    UnknownDirective(&'a str),
    UnknownFragment(&'a str),
    UnknownValue { ty: &'a str, name: &'a str },
    UnknownInputField { ty: &'a str, name: &'a str },
    UnusedFragment(&'a str),
    /// A field of an object with no selection, or with none that is right
    NoSelection,
    Other,
}

pub fn read(message: &str) -> Problem<'_> {
    let mut names = message.split('`').skip(1).step_by(2);
    let one = names.next().unwrap_or("");
    let two = names.next().unwrap_or("");
    let has = |start: &str, then: &str| message.starts_with(start) && message.contains(then);
    if has("type `", "` does not have a field `") {
        Problem::UnknownField { ty: one, name: two }
    } else if has("the argument `", "` is not supported by `") {
        Problem::UnknownArgument { of: two, name: one }
    } else if has("cannot find type `", "") {
        Problem::UnknownType(one)
    } else if has("cannot find directive `", "") {
        Problem::UnknownDirective(one)
    } else if has("cannot find fragment `", "") {
        Problem::UnknownFragment(one)
    } else if has("value `", "` does not exist on `") {
        Problem::UnknownValue { ty: two, name: one }
    } else if has("field `", "` does not exist on `") {
        Problem::UnknownInputField { ty: two, name: one }
    } else if has("fragment `", "` must be used in an operation") {
        Problem::UnusedFragment(one)
    } else if message.ends_with("must have a subselection set") {
        Problem::NoSelection
    } else {
        Problem::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_compiler::{Schema, ast};

    #[test]
    fn as_the_compiler_says_them() {
        let schema = Schema::parse_and_validate(
            "type Query { orders(status: Status, filter: Filter): [Order!]! } type Order { id: ID! }\n\
             enum Status { PAID } input Filter { limit: Int }",
            "s",
        )
        .unwrap();
        for (query, want) in [
            ("{ orders { a } }", Problem::UnknownField { ty: "Order", name: "a" }),
            ("{ orders(a: 1) { id } }", Problem::UnknownArgument { of: "Query.orders", name: "a" }),
            ("query($s: A) { orders(status: $s) { id } }", Problem::UnknownType("A")),
            ("{ orders { id @a } }", Problem::UnknownDirective("@a")),
            ("{ orders { ...A } }", Problem::UnknownFragment("A")),
            ("{ orders(status: A) { id } }", Problem::UnknownValue { ty: "Status", name: "A" }),
            ("{ orders(filter: { a: 1 }) { id } }", Problem::UnknownInputField { ty: "Filter", name: "a" }),
            ("{ orders { id } } fragment A on Order { id }", Problem::UnusedFragment("A")),
            ("{ orders }", Problem::NoSelection),
        ] {
            let doc = ast::Document::parse(query, "q").unwrap();
            let errors = doc.to_executable_validate(&schema).unwrap_err().errors;
            let told: Vec<String> = errors.iter().map(|d| d.error.to_string()).collect();
            let read: Vec<Problem> = told.iter().map(|m| read(m)).collect();
            assert!(read.contains(&want), "{query}: {told:?}");
        }
    }
}
