//! The problems of a file of queries: its syntax, and, with a schema, the rules of GraphQL by it.
//!
//! The file is checked together with the fragments it needs of the other files of the project, as
//! a client sends an operation; only the problems in the file itself are told.  A fragment that an
//! operation of another file uses is a used one, and one that is in two files is told where it is
//! spread, as gqlls/operation would refuse it.
//!
//! A definition that does not read has its syntax told and is left out; the others are checked all
//! the same (chunks.rs).

use crate::cst::{self, K};
use crate::messages::{self, Problem};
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

fn problem(range: Range, message: String) -> Diagnostic {
    Diagnostic {
        range,
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some(SOURCE.to_string()),
        message,
        ..Diagnostic::default()
    }
}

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
        out.push(problem(range, message));
    }
}

/// The document of a text: all of it, or the definitions that read when some do not, the syntax
/// errors of those told
fn read(path: &Path, text: &str, index: &LineIndex, out: &mut Vec<Diagnostic>) -> ast::Document {
    let errors = match ast::Document::parse(text, path) {
        Ok(doc) => return doc,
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
            return doc;
        }
    }
    // the errors are of none of them alone: as the whole has them, and nothing else is told
    out.clear();
    if let Some(file) = errors.partial.sources.keys().next().copied() {
        to_lsp(&errors.errors, file, 0, index, None, out);
    }
    ast::Document::new()
}

/// The problems of the file at `path` of text `text`; in code each of its templates is a document
/// of its own, as it is for what reads it there
pub fn of_file(ws: &Workspace, path: &Path, text: &str) -> Vec<Diagnostic> {
    if !crate::embedded::is_code(path) {
        return of_text(ws, path, text, text, 0..text.len());
    }
    let Some(doc) = ws.document(path) else { return vec![] };
    let Some(code) = &doc.code else { return vec![] };
    let index = LineIndex::new(text);
    let mut out = vec![];
    for t in &code.templates {
        let one = crate::chunks::without(&text[..t.range.end], &[0..t.range.start]);
        let mut found = of_text(ws, path, text, &one, t.range.clone());
        // nobody knows what the code makes of these
        let made = crate::chunks::of(&one).into_iter().filter(|d| t.holes.iter().any(|h| d.start <= h.start && h.end <= d.end));
        let made: Vec<Range> = made.map(|d| Range::new(index.position(d.start), index.position(d.end))).collect();
        found.retain(|d| !made.iter().any(|m| m.start <= d.range.start && d.range.start <= m.end));
        out.extend(found);
    }
    out
}

/// The problems of `one`, the text with only what is in `within` seen
fn of_text(ws: &Workspace, path: &Path, text: &str, one: &str, within: std::ops::Range<usize>) -> Vec<Diagnostic> {
    let index = LineIndex::new(text);
    let mut out = Vec::new();
    let mut doc = read(path, one, &index, &mut out);
    if doc.definitions.is_empty() {
        return out;
    }
    let Some(file) = doc.sources.keys().next().copied() else { return out };
    // a file of a schema is no queries: only whether it reads
    if doc.definitions.iter().all(|d| !d.is_executable_definition()) {
        return out;
    }
    // the fragments of the other files that this one needs
    let project = ws.index(path, text);
    let own: HashSet<String> = doc
        .definitions
        .iter()
        .filter_map(|d| d.as_fragment_definition().map(|f| f.name.to_string()))
        .collect();
    let Some(this) = project.documents.iter().find(|d| d.path == path) else { return out };
    let trees = this.trees.iter().flat_map(|(base, tree)| tree.children().map(move |n| (*base, n)));
    let of_one: Vec<_> = trees
        .filter(|(base, n)| within.contains(&(base + usize::from(n.text_range().start()))) || within.is_empty())
        .collect();
    let mut spread: Vec<String> = of_one.iter().flat_map(|(_, n)| crate::project::spreads(n)).collect();
    // those past where the parser stopped too
    spread.extend(crate::chunks::spreads(one));
    let mut needed: Vec<String> = project.reached(spread).into_iter().collect();
    needed.sort();
    for name in needed.iter().filter(|n| !own.contains(n.as_str())) {
        if let Some(d) = project.places(name).iter().find_map(|(_, f)| f.ast.clone()) {
            doc.definitions.push(d);
        }
    }

    let mut found = Vec::new();
    match ws.schema.as_ref() {
        None => {
            if let Err(errors) = doc.validate_standalone_executable() {
                to_lsp(&errors, file, 0, &index, None, &mut found);
            }
        }
        Some(schema) => {
            if let Err(with) = doc.to_executable_validate(schema) {
                to_lsp(&with.errors, file, 0, &index, Some((schema, &doc)), &mut found);
            }
        }
    }
    // a selection of names that are none is empty for apollo-compiler, and told once more
    let unknown: Vec<Range> = found
        .iter()
        .filter(|d| {
            matches!(messages::read(&d.message), Problem::UnknownField { .. } | Problem::UnknownFragment(_))
        })
        .map(|d| d.range)
        .collect();
    let left_out = |d: &Diagnostic| match messages::read(&d.message) {
        Problem::NoSelection => unknown.iter().any(|r| d.range.start <= r.start && r.end <= d.range.end),
        // what the compiler does not see: a fragment that is there and does not read, a use of one
        // in another file
        Problem::UnknownFragment(name) => !project.places(name).is_empty(),
        Problem::UnusedFragment(name) => project.is_used(name),
        _ => false,
    };
    out.extend(found.iter().filter(|d| !left_out(d)).cloned());

    // what is wrong in the fragments of the other files, where this one comes to them: the
    // compiler tells what is of this one
    for (base, tree) in &of_one {
        for n in tree.descendants().filter(|n| n.kind() == K::FRAGMENT_SPREAD) {
            let Some(n) = n.children().find(|c| c.kind() == K::FRAGMENT_NAME) else { continue };
            let Some(name) = cst::name_of(&n) else { continue };
            let places = project.places(&name);
            // what is in this document alone the compiler has seen
            if places.iter().all(|(d, f)| d.path == path && within.contains(&f.offset())) {
                continue;
            }
            let Some(problem) = project.problem(&name) else { continue };
            let at = |o: rowan::TextSize| index.position(base + usize::from(o));
            let range = Range::new(at(n.text_range().start()), at(n.text_range().end()));
            out.push(self::problem(range, problem.message(ws.root.as_deref())));
        }
    }
    out
}
