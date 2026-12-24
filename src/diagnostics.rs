//! The problems of a file of queries: its syntax, and, with a schema, the rules of GraphQL by it.
//!
//! The file is checked together with the fragments of the other files of the project, as a
//! client sends an operation with the fragments it needs; only the problems in the file itself
//! are told, a fragment of another file not being used there being none.

use crate::text::LineIndex;
use crate::workspace::Workspace;
use apollo_compiler::{Schema, ast};
use apollo_compiler::diagnostic::ToCliReport;
use apollo_compiler::parser::FileId;
use apollo_compiler::validation::DiagnosticList;
use lsp_types::{Diagnostic, DiagnosticSeverity, Range};
use std::collections::HashSet;
use std::path::Path;

const SOURCE: &str = "gqlls";

/// The problems of `list` in `file`; by the schema, the names that may have been meant with them
fn to_lsp(
    list: &DiagnosticList,
    file: FileId,
    index: &LineIndex,
    by: Option<(&Schema, &ast::Document)>,
    out: &mut Vec<Diagnostic>,
) {
    for d in list.iter() {
        let Some(span) = d.error.location() else { continue };
        if span.file_id() != file {
            continue;
        }
        let range = Range::new(index.position(span.offset()), index.position(span.end_offset()));
        let message = d.error.to_string();
        let message = match by {
            Some((schema, doc)) => crate::suggest::with_names(message, schema, doc),
            None => message,
        };
        out.push(Diagnostic {
            range,
            severity: Some(DiagnosticSeverity::ERROR),
            source: Some(SOURCE.to_string()),
            message,
            ..Diagnostic::default()
        });
    }
}

/// The problems of the file at `path` of text `text`
pub fn of_file(ws: &Workspace, path: &Path, text: &str) -> Vec<Diagnostic> {
    let index = LineIndex::new(text);
    let mut out = Vec::new();
    let (mut doc, syntax) = match ast::Document::parse(text, path) {
        Ok(doc) => (doc, None),
        Err(with) => (with.partial, Some(with.errors)),
    };
    let Some(file) = doc.sources.keys().next().copied() else { return out };
    // a text that does not read: its syntax alone, the rest would be what is missing
    if let Some(errors) = syntax {
        to_lsp(&errors, file, &index, None, &mut out);
        return out;
    }
    // a file of a schema is no queries: only whether it reads
    if !doc.definitions.is_empty() && doc.definitions.iter().all(|d| !d.is_executable_definition()) {
        return out;
    }
    let Some(schema) = ws.schema.as_ref() else {
        if let Err(errors) = doc.validate_standalone_executable() {
            to_lsp(&errors, file, &index, None, &mut out);
        }
        return out;
    };
    // the fragments of the other files that this one has not
    let own: HashSet<String> = doc
        .definitions
        .iter()
        .filter_map(|d| d.as_fragment_definition().map(|f| f.name.to_string()))
        .collect();
    let mut seen = HashSet::new();
    for (_, d) in ws.fragments_except(path) {
        if let Some(f) = d.as_fragment_definition() {
            if !own.contains(f.name.as_str()) && seen.insert(f.name.to_string()) {
                doc.definitions.push(d);
            }
        }
    }
    if let Err(with) = doc.to_executable_validate(schema) {
        to_lsp(&with.errors, file, &index, Some((schema, &doc)), &mut out);
    }
    out
}
