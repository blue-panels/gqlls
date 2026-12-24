//! What the server knows: the schema, the files of GraphQL of the project, the text of those the
//! editor has open.
//!
//! The project is the root the client gives at `initialize`; its `.graphql` and `.gql` files are
//! read from the disk, those open from the editor, as they are being edited.  A fragment of
//! another file is known to the queries of every file, as a client that sends a query with the
//! fragments it needs from the files beside it.

use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::validation::Valid;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The directories not looked into for files of GraphQL
const SKIPPED: &[&str] = &["node_modules", "target", "build", "dist"];
/// How deep the files of the project are looked for under its root
const DEPTH: usize = 8;

#[derive(Default)]
pub struct Workspace {
    pub root: Option<PathBuf>,
    /// The file the schema is read from: SDL, or the JSON of an introspection
    pub schema_path: Option<PathBuf>,
    pub schema: Option<Valid<Schema>>,
    /// Why there is no schema, when a file of one was given
    pub schema_error: Option<String>,
    /// What is wrong in the schema, taken all the same
    pub schema_note: Option<String>,
    /// The text of the files the editor has open, by path
    pub open: HashMap<PathBuf, String>,
    /// The values the fields had in the responses the client has told of
    pub values: crate::values::Values,
}

impl Workspace {
    /// The schema read again from its file: kept, or the reason why not, the one before kept
    pub fn load_schema(&mut self) {
        if self.schema_path.is_none() {
            self.schema_path = self.root.as_ref().and_then(|root| {
                crate::schema::NAMES.iter().map(|n| root.join(n)).find(|p| p.is_file())
            });
        }
        let Some(path) = self.schema_path.clone() else { return };
        match std::fs::read_to_string(&path) {
            Err(e) => self.schema_error = Some(format!("{}: {e}", path.display())),
            Ok(text) => match crate::schema::read(&text, &path.to_string_lossy()) {
                Ok((schema, note)) => {
                    self.schema = Some(schema);
                    self.schema_note = note;
                    self.schema_error = None;
                }
                Err(e) => self.schema_error = Some(format!("{}: {e}", path.display())),
            },
        }
    }

    /// The path of the schema as the client gives it, from the root when it is not absolute
    pub fn set_schema_path(&mut self, path: PathBuf) {
        self.schema_path = Some(match &self.root {
            Some(root) => root.join(path),
            None => path,
        });
    }

    /// The text of a file: the editor's when it is open, else the disk's
    pub fn text_of(&self, path: &Path) -> Option<String> {
        self.open.get(path).cloned().or_else(|| std::fs::read_to_string(path).ok())
    }

    /// The files of GraphQL of the project and those open, sorted
    pub fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self.open.keys().cloned().collect();
        if let Some(root) = &self.root {
            walk(root, 0, &mut files);
        }
        files.sort();
        files.dedup();
        files
    }

    /// The fragments of the files of the project but `except`: each with the file it is in
    pub fn fragments_except(&self, except: &Path) -> Vec<(PathBuf, ast::Definition)> {
        let mut out = Vec::new();
        for path in self.files() {
            if path == except {
                continue;
            }
            let Some(text) = self.text_of(&path) else { continue };
            // a file that does not read gives the fragments that do
            let doc = match ast::Document::parse(text, &path) {
                Ok(doc) => doc,
                Err(with) => with.partial,
            };
            for d in doc.definitions {
                if matches!(d, ast::Definition::FragmentDefinition(_)) {
                    out.push((path.clone(), d));
                }
            }
        }
        out
    }
}

pub fn is_graphql(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()), Some("graphql" | "gql"))
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if depth < DEPTH && !name.starts_with('.') && !SKIPPED.contains(&name.as_ref()) {
                walk(&path, depth + 1, out);
            }
        } else if kind.is_file() && is_graphql(&path) {
            out.push(path);
        }
    }
}

/// The path of a URI of a file; None for another scheme
pub fn uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// The URI of a file
pub fn path_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris() {
        let p = Path::new("/home/u/a b/\u{e9}.graphql");
        let uri = path_uri(p);
        assert_eq!(uri, "file:///home/u/a%20b/%C3%A9.graphql");
        assert_eq!(uri_path(&uri).unwrap(), p);
        assert!(uri_path("untitled:1").is_none());
    }
}
