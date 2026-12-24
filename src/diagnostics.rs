//! The problems of a file of queries: its syntax, and, with a schema, the rules of GraphQL by it.
//!
//! The file is checked together with the fragments of the other files of the project, as a
//! client sends an operation with the fragments it needs; only the problems in the file itself
//! are told, a fragment of another file not being used there being none.
//!
//! A definition that does not read has its syntax told and is left out; the others are checked all
//! the same (chunks.rs).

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
    base: usize,
    index: &LineIndex,
    by: Option<(&Schema, &ast::Document)>,
    out: &mut Vec<Diagnostic>,
) {
    for d in list.iter() {
        let Some(span) = d.error.location() else { continue };
        if span.file_id() != file {
            continue;
        }
        let range = Range::new(index.position(base + span.offset()), index.position(base + span.end_offset()));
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

/// A document, with the syntax errors told of the definitions left out of it
struct Read {
    doc: ast::Document,
    /// The text of those left out
    broken: Vec<String>,
}

/// The document of a text: all of it, or the definitions that read when some do not
fn read(path: &Path, text: &str, index: &LineIndex, out: &mut Vec<Diagnostic>) -> Read {
    let errors = match ast::Document::parse(text, path) {
        Ok(doc) => return Read { doc, broken: vec![] },
        Err(with) => with,
    };
    let mut broken = vec![];
    let mut parts = vec![];
    for r in crate::chunks::of(text) {
        if let Err(with) = ast::Document::parse(&text[r.clone()], path) {
            if let Some(file) = with.partial.sources.keys().next().copied() {
                to_lsp(&with.errors, file, r.start, index, None, out);
            }
            broken.push(r);
            parts.extend(with.partial.definitions.into_iter().filter(|d| d.is_executable_definition()));
        }
    }
    if !broken.is_empty() && !out.is_empty() {
        if let Ok(mut doc) = ast::Document::parse(crate::chunks::without(text, &broken), path) {
            // what did read of them: a fragment for those that use it, a use of one.  They are of
            // another file for the checks, so that nothing is told of them
            if !doc.definitions.is_empty() {
                doc.definitions.extend(parts);
            }
            return Read { doc, broken: broken.into_iter().map(|r| text[r].to_string()).collect() };
        }
    }
    // the errors are of none of them alone: as the whole has them, and nothing else is told
    out.clear();
    if let Some(file) = errors.partial.sources.keys().next().copied() {
        to_lsp(&errors.errors, file, 0, index, None, out);
    }
    Read { doc: ast::Document::new(), broken: vec![text.to_string()] }
}

/// Whether a problem may come of what was left out: a fragment that is there, one used there
fn of_the_broken(message: &str, broken: &[String]) -> bool {
    let name = message.split('`').nth(1).unwrap_or("");
    let has = |before: &str| {
        broken.iter().any(|t| {
            let words: Vec<&str> = t.split(|c: char| c.is_whitespace() || c == '{').collect();
            words.windows(2).any(|w| w[0] == before && w[1] == name)
        })
    };
    (message.starts_with("cannot find fragment `") && has("fragment"))
        || (message.starts_with("fragment `") && message.contains("must be used") && !broken.is_empty())
}

/// The problems of the file at `path` of text `text`
pub fn of_file(ws: &Workspace, path: &Path, text: &str) -> Vec<Diagnostic> {
    let index = LineIndex::new(text);
    let mut out = Vec::new();
    let Read { mut doc, broken } = read(path, text, &index, &mut out);
    if doc.definitions.is_empty() {
        return out;
    }
    let Some(file) = doc.sources.keys().next().copied() else { return out };
    // a file of a schema is no queries: only whether it reads
    if doc.definitions.iter().all(|d| !d.is_executable_definition()) {
        return out;
    }
    let mut found = Vec::new();
    let tell = |found: Vec<Diagnostic>, mut out: Vec<Diagnostic>| {
        // a selection of names that are none is empty for apollo-compiler, and told once more
        let unknown: Vec<Range> = found
            .iter()
            .filter(|d| d.message.contains(" does not have a field `") || d.message.starts_with("cannot find fragment `"))
            .map(|d| d.range)
            .collect();
        let again = |d: &Diagnostic| {
            d.message.ends_with("must have a subselection set")
                && unknown.iter().any(|r| d.range.start <= r.start && r.end <= d.range.end)
        };
        out.extend(found.into_iter().filter(|d| !again(d) && !of_the_broken(&d.message, &broken)));
        out
    };
    let Some(schema) = ws.schema.as_ref() else {
        if let Err(errors) = doc.validate_standalone_executable() {
            to_lsp(&errors, file, 0, &index, None, &mut found);
        }
        return tell(found, out);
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
        to_lsp(&with.errors, file, 0, &index, Some((schema, &doc)), &mut found);
    }
    tell(found, out)
}
