//! The documents of the project and the fragments in them, read once for all the functions.
//!
//! A document is read again when its text changes; the index of the fragments is made of them:
//! where each is, which others it spreads, and which come to an operation at all.  A document that
//! does not read gives its definitions one by one (chunks.rs), each with what does read of it, and
//! the spreads written in it wherever the parser stopped.

use crate::cst;
use apollo_compiler::ast;
use apollo_parser::{SyntaxKind as K, SyntaxNode};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct Fragment {
    pub name: String,
    /// The type it is on
    pub on: String,
    pub node: SyntaxNode,
    /// Where the tree of the node starts in the text
    pub base: usize,
    /// The fragments it spreads
    pub spreads: Vec<String>,
    /// For the compiler; none when it does not read at all
    pub ast: Option<ast::Definition>,
}

impl Fragment {
    /// The byte offset of its start in the text of its document
    pub fn offset(&self) -> usize {
        self.base + usize::from(self.node.text_range().start())
    }
}

pub struct Document {
    pub path: PathBuf,
    pub text: String,
    /// The trees of the text, each with where it starts: one, when it reads
    pub trees: Vec<(usize, SyntaxNode)>,
    pub fragments: Vec<Fragment>,
    /// The fragments the operations spread
    pub used: Vec<String>,
}

fn name_of_fragment(n: &SyntaxNode) -> Option<String> {
    n.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n))
}

/// The names of the fragments a node spreads, in their order
pub fn spreads(node: &SyntaxNode) -> Vec<String> {
    node.descendants().filter(|n| n.kind() == K::FRAGMENT_SPREAD).filter_map(|s| name_of_fragment(&s)).collect()
}

impl Document {
    pub fn read(path: &Path, text: String) -> Document {
        let mut doc = Document { path: path.to_path_buf(), text, trees: vec![], fragments: vec![], used: vec![] };
        let text = doc.text.clone();
        match ast::Document::parse(&text, path) {
            Ok(ast) => doc.add(0, &text, ast, false),
            Err(_) => {
                for r in crate::chunks::of(&text) {
                    match ast::Document::parse(&text[r.clone()], path) {
                        Ok(ast) => doc.add(r.start, &text[r], ast, false),
                        Err(with) => doc.add(r.start, &text[r], with.partial, true),
                    }
                }
            }
        }
        doc
    }

    /// A piece of the text, from `base`
    fn add(&mut self, base: usize, piece: &str, ast: ast::Document, broken: bool) {
        let tree = cst::tree(piece);
        let mut asts: HashMap<String, ast::Definition> = ast
            .definitions
            .into_iter()
            .filter_map(|d| d.as_fragment_definition().map(|f| f.name.to_string()).map(|n| (n, d)))
            .collect();
        // those written, past where the parser stopped too
        let mut written = if broken { crate::chunks::spreads(piece) } else { vec![] };
        for n in tree.children() {
            match n.kind() {
                K::FRAGMENT_DEFINITION => {
                    let Some(name) = name_of_fragment(&n) else { continue };
                    let on = n.children().find(|c| c.kind() == K::TYPE_CONDITION);
                    let on = on.and_then(|c| c.children().find(|c| c.kind() == K::NAMED_TYPE));
                    let mut spread = spreads(&n);
                    spread.append(&mut written);
                    self.fragments.push(Fragment {
                        ast: asts.remove(&name),
                        name,
                        on: on.and_then(|n| cst::name_of(&n)).unwrap_or_default(),
                        node: n,
                        base,
                        spreads: spread,
                    });
                }
                K::OPERATION_DEFINITION => self.used.append(&mut spreads(&n)),
                _ => {}
            }
        }
        self.used.append(&mut written);
        self.trees.push((base, tree));
    }
}

#[derive(Default)]
pub struct Index {
    pub documents: Vec<Rc<Document>>,
    /// The fragments of a name: the document and the fragment in it, by their numbers
    places: HashMap<String, Vec<(usize, usize)>>,
    /// The fragments that come to an operation of the project
    used: HashSet<String>,
}

impl Index {
    pub fn new(documents: Vec<Rc<Document>>) -> Index {
        let mut places: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (d, doc) in documents.iter().enumerate() {
            for (f, fragment) in doc.fragments.iter().enumerate() {
                places.entry(fragment.name.clone()).or_default().push((d, f));
            }
        }
        let mut index = Index { documents, places, used: HashSet::new() };
        let first = index.documents.iter().flat_map(|d| d.used.iter().cloned()).collect();
        index.used = index.reached(first);
        index
    }

    /// The fragments of a name, each with its document
    pub fn places(&self, name: &str) -> Vec<(&Rc<Document>, &Fragment)> {
        let places = self.places.get(name).map(Vec::as_slice).unwrap_or(&[]);
        places.iter().map(|&(d, f)| (&self.documents[d], &self.documents[d].fragments[f])).collect()
    }

    /// Whether an operation of the project uses the fragment, by itself or by others
    pub fn is_used(&self, name: &str) -> bool {
        self.used.contains(name)
    }

    /// These names and all the fragments they come to
    pub fn reached(&self, names: Vec<String>) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut left = names;
        while let Some(name) = left.pop() {
            if out.contains(&name) {
                continue;
            }
            for (_, f) in self.places(&name) {
                left.extend(f.spreads.iter().cloned());
            }
            out.insert(name);
        }
        out
    }

    /// Why the fragment has no one meaning: it, or one it comes to, is defined more than once.
    /// Those of one document alone are told by the compiler
    pub fn conflict(&self, name: &str, root: Option<&Path>) -> Option<String> {
        let mut names: Vec<String> = self.reached(vec![name.to_string()]).into_iter().collect();
        // the one asked for first
        names.sort_by_key(|n| (n != name, n.clone()));
        for n in names {
            let places = self.places(&n);
            if places.len() < 2 || places.iter().all(|(d, _)| d.path == places[0].0.path) {
                continue;
            }
            let shown: Vec<String> = places
                .iter()
                .map(|(d, f)| {
                    let path = root.and_then(|r| d.path.strip_prefix(r).ok()).unwrap_or(&d.path);
                    let line = d.text.as_bytes()[..f.offset()].iter().filter(|&&b| b == b'\n').count() + 1;
                    format!("{}:{line}", path.display())
                })
                .collect();
            let by = if n == name { String::new() } else { format!(", which `{name}` uses,") };
            return Some(format!("fragment `{n}`{by} is defined more than once: {}", shown.join(", ")));
        }
        None
    }
}
