//! What the server knows: the schema, the files of GraphQL of the project, the text of those the
//! editor has open.
//!
//! The project is the root the client gives at `initialize`; its `.graphql` and `.gql` files, and
//! the queries in its code of JavaScript and TypeScript (embedded.rs), are read from the disk,
//! those open from the editor, as they are being edited.  A fragment of
//! another file is known to the queries of every file, as a client that sends a query with the
//! fragments it needs from the files beside it.
//!
//! What was read of a file is kept until it changes: an open one when the editor says so, one of
//! the disk by its times, size and inode.  The disk is looked at when the client tells of a change there or
//! is about to send an operation (`look_again`), else a second after the last time (`tick`).

use crate::project::{Document, Index};
use apollo_compiler::Schema;
use apollo_compiler::validation::Valid;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The directories not looked into for files of GraphQL
const SKIPPED: &[&str] = &["node_modules", "target", "build", "dist"];
/// How deep the files of the project are looked for under its root
const DEPTH: usize = 8;

/// How long what was seen of the disk is good while nothing tells of a change there
const FRESH: Duration = Duration::from_secs(1);

/// What tells a file of the disk from what it was.  The time of its text alone may be set, by a tool
/// that puts another file in its place; the time of its inode may not
#[derive(PartialEq)]
struct Stamp {
    inode: (u64, u64),
    size: u64,
    written: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Stamp {
        use std::os::unix::fs::MetadataExt;
        Stamp {
            inode: (m.dev(), m.ino()),
            size: m.len(),
            written: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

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
    /// The files the editor has open, by path
    open: HashMap<PathBuf, Rc<Document>>,
    /// Those of the disk, with what they were told apart by
    read: RefCell<HashMap<PathBuf, (Stamp, Rc<Document>)>>,
    /// The files of the disk as they were looked at last, in the order of their paths, and when
    disk: RefCell<Option<(Instant, Vec<Rc<Document>>)>>,
    /// The documents of the project, those of the editor in the place of theirs
    index: RefCell<Option<Rc<Index>>>,
    /// The values the fields had in the responses the client has told of
    pub values: crate::values::Values,
}

impl Workspace {
    pub fn new(schema: Option<Valid<Schema>>, root: Option<PathBuf>) -> Workspace {
        Workspace { schema, root, ..Workspace::default() }
    }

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

    /// The file as the editor has it: opened, or changed
    pub fn put(&mut self, path: PathBuf, text: String) {
        self.open.insert(path.clone(), Rc::new(Document::read(&path, text)));
        *self.index.borrow_mut() = None;
    }

    pub fn close(&mut self, path: &Path) {
        self.open.remove(path);
        // it is the disk's again, whatever became of it there
        self.look_again();
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.open.contains_key(path)
    }

    /// The files open in the editor
    pub fn opened(&self) -> impl Iterator<Item = &Rc<Document>> {
        self.open.values()
    }

    /// The files of the disk may have changed: they are looked at when they are needed next
    pub fn look_again(&self) {
        *self.disk.borrow_mut() = None;
        *self.index.borrow_mut() = None;
    }

    /// A message has come: what was seen of the disk may be too old
    pub fn tick(&self) {
        let old = self.disk.borrow().as_ref().is_some_and(|(at, _)| at.elapsed() > FRESH);
        if old {
            self.look_again();
        }
    }

    /// The files of the project on the disk
    fn on_disk(&self) -> Vec<Rc<Document>> {
        if let Some((_, files)) = self.disk.borrow().as_ref() {
            return files.clone();
        }
        let mut paths = Vec::new();
        if let Some(root) = &self.root {
            walk(root, 0, &mut paths);
        }
        paths.sort();
        self.read.borrow_mut().retain(|p, _| paths.binary_search(p).is_ok());
        let files: Vec<_> = paths.iter().filter_map(|p| self.from_disk(p)).collect();
        *self.disk.borrow_mut() = Some((Instant::now(), files.clone()));
        files
    }

    /// A file: the editor's when it is open, else the disk's
    pub fn document(&self, path: &Path) -> Option<Rc<Document>> {
        self.open.get(path).cloned().or_else(|| self.from_disk(path))
    }

    /// The text of GraphQL of a file
    pub fn text_of(&self, path: &Path) -> Option<String> {
        self.document(path).map(|d| d.text.clone())
    }

    /// A file of the disk, read when it is another than it was
    fn from_disk(&self, path: &Path) -> Option<Rc<Document>> {
        let meta = std::fs::metadata(path).ok()?;
        let stamp = Stamp::of(&meta);
        if let Some((s, doc)) = self.read.borrow().get(path) {
            if *s == stamp {
                return Some(doc.clone());
            }
        }
        let doc = Rc::new(Document::read(path, std::fs::read_to_string(path).ok()?));
        self.read.borrow_mut().insert(path.to_path_buf(), (stamp, doc.clone()));
        Some(doc)
    }

    /// The documents of the project and those open, in the order of their paths
    fn project(&self) -> Rc<Index> {
        if let Some(index) = self.index.borrow().as_ref() {
            return index.clone();
        }
        let mut documents: Vec<Rc<Document>> =
            self.on_disk().into_iter().filter(|d| !self.open.contains_key(&d.path)).collect();
        documents.extend(self.open.values().cloned());
        documents.sort_by(|a, b| a.path.cmp(&b.path));
        let index = Rc::new(Index::new(documents));
        *self.index.borrow_mut() = Some(index.clone());
        index
    }

    /// The project with the file at `path` of the text `text`
    pub fn index(&self, path: &Path, text: &str) -> Rc<Index> {
        let project = self.project();
        if project.documents.iter().any(|d| d.path == path && d.text == text) {
            return project;
        }
        let mut documents: Vec<Rc<Document>> =
            project.documents.iter().filter(|d| d.path != path).cloned().collect();
        // the text of code is that of its queries already
        let document = match crate::embedded::is_code(path) {
            true => self.document(path),
            false => Some(Rc::new(Document::read(path, text.to_string()))),
        };
        documents.extend(document);
        documents.sort_by(|a, b| a.path.cmp(&b.path));
        Rc::new(Index::new(documents))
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
        } else if kind.is_file() && (is_graphql(&path) || crate::embedded::is_code(&path)) {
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
