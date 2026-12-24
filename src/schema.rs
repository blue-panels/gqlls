//! The schema from a file: the JSON of an introspection, or SDL, told apart by the text.
//!
//! The SDL of a project may use what the tools around it define: directives, scalars.  A schema
//! that reads but breaks a rule is taken as it is, with a note of what is wrong in it: the
//! queries are still checked by the types it has.

use crate::introspection::{self, Error};
use apollo_compiler::validation::{DiagnosticList, Valid};
use apollo_compiler::{Schema, ast};

/// The names looked for in the root of the project when the client names no schema
pub const NAMES: &[&str] = &["schema.graphql", "schema.graphqls", "schema.gql", "schema.json"];

fn first(errors: &DiagnosticList) -> String {
    let mut message = errors.iter().next().map(|d| d.error.to_string()).unwrap_or_default();
    if errors.len() > 1 {
        message.push_str(&format!(" (and {} more)", errors.len() - 1));
    }
    message
}

/// The schema of the text of a file, and what is wrong in it; `path` names it in the messages
pub fn read(text: &str, path: &str) -> Result<(Valid<Schema>, Option<String>), Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim_start().starts_with('{') {
        return introspection::read(text, path).map(|s| (s, None));
    }
    // a text that does not read has only a part of the types: the schema before is better
    if let Err(with) = ast::Document::parse(text, path) {
        return Err(Error::Invalid(first(&with.errors)));
    }
    let built = Schema::builder()
        .adopt_orphan_extensions()
        .ignore_builtin_redefinitions()
        .parse(text, path)
        .build();
    let (schema, note) = match built {
        Ok(schema) => (schema, None),
        Err(with) => (with.partial, Some(first(&with.errors))),
    };
    if schema.schema_definition.query.is_none() {
        return Err(Error::Invalid("it has no type Query".to_string()));
    }
    match schema.validate() {
        Ok(schema) => Ok((schema, note)),
        Err(with) => {
            let note = note.unwrap_or_else(|| first(&with.errors));
            Ok((Valid::assume_valid(with.partial), Some(note)))
        }
    }
}
