//! textDocument/prepareRename, textDocument/rename and gqlls/rename: a fragment, a variable or an
//! operation under another name.
//!
//!   - a fragment where it is defined and where it is spread, in all the files of the project;
//!   - a variable in its operation; not one a fragment uses, which is of every operation that
//!     spreads the fragment;
//!   - an operation in its file.
//!
//! A name that is taken is refused, and so is a file that does not read where the name is: what is
//! renamed is all of it, or nothing.
//!
//! gqlls/rename { uri, text, offset, newName?, variables }, the text of the client and a byte offset
//! in it; variables, the JSON it has for the operation there.  With no newName the answer is { "kind",
//! "name" }: what would be renamed.  With one: { "kind", "name", "operation", "files": [ { "path",
//! "open", "edits" } ], "variables" }, the edits as those of gqlls/typeEdit; open, the client has the
//! file open; variables, the JSON with the key of a variable renamed.  An error is a message for the
//! user.

use crate::cst::{self, K};
use crate::project::Document;
use crate::text::floor;
use crate::typeedit::Edit;
use crate::workspace::Workspace;
use apollo_parser::SyntaxNode;
use serde::Serialize;
use std::ops::Range;
use std::path::{Path, PathBuf};

pub const RENAME: &str = "gqlls/rename";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Fragment,
    Variable,
    Operation,
}

/// What the cursor is on
pub struct Target {
    pub kind: Kind,
    pub name: String,
    /// The name in the text, without the $ of a variable
    pub range: Range<usize>,
    /// The operation it is of, or is; none for a fragment
    operation: Option<SyntaxNode>,
}

#[derive(Debug, Serialize)]
pub struct File {
    pub path: PathBuf,
    pub open: bool,
    pub edits: Vec<Edit>,
}

#[derive(Debug, Serialize)]
pub struct Renamed {
    pub kind: Kind,
    pub name: String,
    /// The name of the operation of a variable, or of the one renamed as it was
    pub operation: String,
    pub files: Vec<File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables: Option<String>,
}

fn name_node(n: &SyntaxNode) -> Option<SyntaxNode> {
    n.children().find(|c| c.kind() == K::NAME)
}

/// The place of a name, the blanks after it not of it
fn place(n: &SyntaxNode, base: usize) -> Range<usize> {
    let start = base + usize::from(n.text_range().start());
    start..start + n.text().to_string().trim_end().len()
}

/// What may be renamed at a byte offset
pub fn target(text: &str, offset: usize) -> Result<Target, String> {
    const WHAT: &str = "Put the cursor on the name of a fragment, a variable or an operation";
    let offset = floor(text, offset);
    let root = cst::tree_at(text, offset);
    // the innermost that is there, the cursor right after a name still on it
    let found = root
        .descendants()
        .filter(|n| matches!(n.kind(), K::FRAGMENT_NAME | K::VARIABLE | K::OPERATION_DEFINITION))
        .filter_map(|n| name_node(&n).map(|name| (n, place(&name, 0))))
        .filter(|(n, r)| r.start - usize::from(n.kind() == K::VARIABLE && r.start > 0) <= offset && offset <= r.end)
        .last();
    let (node, range) = found.ok_or(WHAT)?;
    let name = text[range.clone()].to_string();
    let (kind, operation) = match node.kind() {
        K::FRAGMENT_NAME => (Kind::Fragment, None),
        K::VARIABLE => {
            let of = cst::definition_of(&node).filter(|d| d.kind() == K::OPERATION_DEFINITION);
            let message = "The variable is of the operations that spread the fragment: put the cursor on it in one of them";
            (Kind::Variable, Some(of.ok_or(message)?))
        }
        _ => (Kind::Operation, Some(node)),
    };
    Ok(Target { kind, name, range, operation })
}

fn valid(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// The places of a fragment in a document; an error when it is written where the text does not read
fn of_fragment(doc: &Document, name: &str) -> Result<Vec<Range<usize>>, String> {
    let mut out = vec![];
    let mut spread = 0;
    for (base, tree) in &doc.trees {
        for n in tree.descendants().filter(|n| n.kind() == K::FRAGMENT_NAME) {
            if cst::name_of(&n).as_deref().map(str::trim_end) == Some(name) {
                spread += usize::from(n.parent().is_some_and(|p| p.kind() == K::FRAGMENT_SPREAD));
                out.extend(name_node(&n).map(|n| place(&n, *base)));
            }
        }
    }
    let written = crate::chunks::spreads(&doc.text).iter().filter(|s| *s == name).count();
    if written != spread {
        return Err(format!("{} does not read where {name} is: put it right first", doc.path.display()));
    }
    Ok(out)
}

/// The JSON of an object with the key `old` of it named `new`; the same text without such a key
fn with_key(json: &str, old: &str, new: &str) -> Result<String, String> {
    if json.trim().is_empty() {
        return Ok(json.to_string());
    }
    let Ok(serde_json::Value::Object(there)) = serde_json::from_str(json) else {
        return Err("The variables are no JSON object".to_string());
    };
    if !there.contains_key(old) {
        return Ok(json.to_string());
    }
    if there.contains_key(new) {
        return Err(format!("The variables have a value of {new} already"));
    }
    let b = json.as_bytes();
    let (mut depth, mut i) = (0, 0);
    let mut out = String::new();
    let mut from = 0;
    while i < b.len() {
        match b[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let start = i;
                i += 1;
                while b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let string = &json[start..=i];
                let key = depth == 1 && json[i + 1..].trim_start().starts_with(':');
                if key && serde_json::from_str::<String>(string).is_ok_and(|s| s == old) {
                    out.push_str(&json[from..start]);
                    out.push_str(&format!("\"{new}\""));
                    from = i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&json[from..]);
    Ok(out)
}

/// The edits that give what is at an offset another name
pub fn rename(
    ws: &Workspace,
    path: &Path,
    text: &str,
    offset: usize,
    new: &str,
    variables: Option<&str>,
) -> Result<Renamed, String> {
    let t = target(text, offset)?;
    let new = if t.kind == Kind::Variable { new.trim().trim_start_matches('$') } else { new.trim() };
    if !valid(new) || (t.kind == Kind::Fragment && new == "on") {
        return Err(format!("{new} is no name: letters, digits and _, no digit first"));
    }
    let mut done = Renamed {
        kind: t.kind,
        name: t.name.clone(),
        operation: t.operation.as_ref().and_then(cst::name_of).map(|n| n.trim_end().to_string()).unwrap_or_default(),
        files: vec![],
        variables: variables.map(String::from),
    };
    if new == t.name {
        return Ok(done);
    }
    let mut put = |path: &Path, places: Vec<Range<usize>>| {
        if places.is_empty() {
            return;
        }
        let mut edits: Vec<Edit> =
            places.into_iter().map(|r| Edit { from: r.start, to: r.end, text: new.to_string() }).collect();
        edits.sort_by(|a, b| b.from.cmp(&a.from));
        edits.dedup();
        done.files.push(File { path: path.to_path_buf(), open: ws.is_open(path), edits });
    };
    let index = ws.index(path, text);
    match (t.kind, &t.operation) {
        (Kind::Variable, Some(op)) => {
            let named = |n: &SyntaxNode, name: &str| {
                n.kind() == K::VARIABLE && cst::name_of(n).as_deref().map(str::trim_end) == Some(name)
            };
            if op.descendants().any(|n| named(&n, new)) {
                return Err(format!("The operation has a variable {new} already"));
            }
            let mut reached: Vec<String> = index.reached(crate::project::spreads(op)).into_iter().collect();
            reached.sort();
            for name in reached {
                for (d, f) in index.places(&name) {
                    for v in [t.name.as_str(), new] {
                        if f.node.descendants().any(|n| named(&n, v)) {
                            let at = d.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            return Err(format!("The fragment {name} of {at} uses ${v}, which is of all its operations"));
                        }
                    }
                }
            }
            let places = op.descendants().filter(|n| named(n, &t.name)).filter_map(|n| name_node(&n));
            put(path, places.map(|n| place(&n, 0)).collect());
        }
        (Kind::Operation, _) => {
            let taken = cst::trees(text)
                .iter()
                .flat_map(|(_, t)| t.children())
                .filter(|n| n.kind() == K::OPERATION_DEFINITION)
                .any(|n| cst::name_of(&n).as_deref().map(str::trim_end) == Some(new));
            if taken {
                return Err(format!("The file has an operation {new} already"));
            }
            put(path, vec![t.range.clone()]);
        }
        _ => {
            if let Some((d, _)) = index.places(new).first() {
                return Err(format!("There is a fragment {new} in {} already", d.path.display()));
            }
            if index.places(&t.name).len() > 1 {
                return Err(index.problem(&t.name).map(|p| p.message(ws.root.as_deref())).unwrap_or_default());
            }
            // the file of the cursor first
            let (own, others): (Vec<_>, Vec<_>) = index.documents.iter().partition(|d| d.path == path);
            for d in own.into_iter().chain(others) {
                put(&d.path, of_fragment(d, &t.name)?);
            }
        }
    }
    if t.kind == Kind::Variable {
        done.variables = variables.map(|v| with_key(v, &t.name, new)).transpose()?;
    }
    Ok(done)
}
