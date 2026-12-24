//! The documents of the project and the fragments in them, read once for all the functions.
//!
//! A document is read again when its text changes; the index of the fragments is made of them:
//! where each is, which others it spreads, and which come to an operation at all.  A document that
//! does not read gives its definitions one by one (chunks.rs), each with what does read of it, and
//! the spreads written in it wherever the parser stopped.

use crate::cst;
use crate::embedded::{self, Template};
use apollo_compiler::ast;
use apollo_parser::{SyntaxKind as K, SyntaxNode};
use std::cell::RefCell;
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
    /// It does not read: good for going to it, not for a query
    pub broken: bool,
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
    /// Of a file of code: what it is, and the queries in it.  The text is that of these alone
    pub code: Option<Code>,
}

pub struct Code {
    pub source: String,
    pub templates: Vec<Template>,
}

fn name_of_fragment(n: &SyntaxNode) -> Option<String> {
    n.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n))
}

/// The names of the fragments a node spreads, in their order
pub fn spreads(node: &SyntaxNode) -> Vec<String> {
    let names = node.descendants().filter(|n| n.kind() == K::FRAGMENT_SPREAD).filter_map(|s| name_of_fragment(&s));
    names.filter(|n| !embedded::stands_for_code(n)).collect()
}

impl Document {
    pub fn read(path: &Path, text: String) -> Document {
        let (text, code) = if embedded::is_code(path) {
            let (queries, templates) = embedded::of(&text);
            // that of a file with none is not kept: a project has many
            let source = if templates.is_empty() { String::new() } else { text };
            (queries, Some(Code { source, templates }))
        } else {
            (text, None)
        };
        let mut doc = Document {
            path: path.to_path_buf(),
            text: String::new(),
            trees: vec![],
            fragments: vec![],
            used: vec![],
            code,
        };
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
        doc.text = text;
        doc
    }

    /// Whether something of GraphQL is at an offset of the text: all of it, but for one of code
    pub fn is_query(&self, offset: usize) -> bool {
        let Some(code) = &self.code else { return true };
        code.templates.iter().any(|t| t.range.start <= offset && offset <= t.range.end)
    }

    /// Which of two fragments of a name is that of the project: one of a file of queries, then of
    /// code, then of a file a tool writes, a copy of the others
    fn rank(&self) -> u8 {
        match self.code {
            None => 0,
            Some(_) if embedded::is_generated(&self.path) => 2,
            Some(_) => 1,
        }
    }

    fn place(&self, f: &Fragment) -> Place {
        let line = self.text.as_bytes()[..f.offset()].iter().filter(|&&b| b == b'\n').count() + 1;
        Place { path: self.path.clone(), line }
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
                        broken,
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

/// A fragment with its document
pub type Needed<'a> = (&'a Document, &'a Fragment);

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    /// From 1
    pub line: usize,
}

/// Why a fragment cannot be sent.  by: the fragment that needs it, and its file; none when it is
/// the one asked for
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Missing { name: String, by: Option<(String, PathBuf)> },
    Twice { name: String, by: Option<(String, PathBuf)>, places: Vec<Place> },
    Broken { name: String, by: Option<(String, PathBuf)>, at: Place },
    /// The first again at the end; the files they are in
    Round { names: Vec<String>, paths: Vec<PathBuf> },
}

impl Problem {
    fn name(&self) -> Option<&str> {
        match self {
            Problem::Missing { name, .. } | Problem::Twice { name, .. } | Problem::Broken { name, .. } => Some(name),
            Problem::Round { .. } => None,
        }
    }

    fn by_none(&self) -> Problem {
        let mut p = self.clone();
        match &mut p {
            Problem::Missing { by, .. } | Problem::Twice { by, .. } | Problem::Broken { by, .. } => *by = None,
            Problem::Round { .. } => {}
        }
        p
    }

    /// As a diagnostic tells it, the paths from `root`
    pub fn message(&self, root: Option<&Path>) -> String {
        let place = |p: &Place| {
            let path = root.and_then(|r| p.path.strip_prefix(r).ok()).unwrap_or(&p.path);
            format!("{}:{}", path.display(), p.line)
        };
        let which = |by: &Option<(String, PathBuf)>| {
            by.as_ref().map(|(n, _)| format!(", which `{n}` uses,")).unwrap_or_default()
        };
        match self {
            Problem::Missing { name, by } => format!("fragment `{name}`{} is not defined", which(by)),
            Problem::Twice { name, by, places } => {
                let places: Vec<String> = places.iter().map(place).collect();
                format!("fragment `{name}`{} is defined more than once: {}", which(by), places.join(", "))
            }
            Problem::Broken { name, by, at } => format!("fragment `{name}`{} does not read: {}", which(by), place(at)),
            Problem::Round { names, .. } => format!("the fragments go round: {}", names.join(" -> ")),
        }
    }
}

#[derive(Default)]
pub struct Index {
    pub documents: Vec<Rc<Document>>,
    /// The fragments of a name: the document and the fragment in it, by their numbers
    places: HashMap<String, Vec<(usize, usize)>>,
    /// The fragments that come to an operation of the project
    used: HashSet<String>,
    /// What was found of each fragment asked for: why it cannot be sent, or nothing
    problems: RefCell<HashMap<String, Option<Rc<Problem>>>>,
}

impl Index {
    pub fn new(documents: Vec<Rc<Document>>) -> Index {
        let mut places: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (d, doc) in documents.iter().enumerate() {
            for (f, fragment) in doc.fragments.iter().enumerate() {
                places.entry(fragment.name.clone()).or_default().push((d, f));
            }
        }
        for of_name in places.values_mut().filter(|p| p.len() > 1) {
            let rank = |d: usize| documents[d].rank();
            let best = of_name.iter().map(|&(d, _)| rank(d)).min();
            of_name.retain(|&(d, _)| Some(rank(d)) == best);
        }
        let mut index = Index { documents, places, ..Index::default() };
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

    /// Why the fragment cannot be sent: it, or one it comes to, is not there, is there more than
    /// once, does not read, or comes to itself.  Each is looked at once, whoever asks
    pub fn problem(&self, name: &str) -> Option<Rc<Problem>> {
        if let Some(known) = self.problems.borrow().get(name) {
            return known.clone();
        }
        // those being looked at, each with how many of its spreads are done: a chain of fragments
        // may be longer than the stack of the program is deep
        let mut trail: Vec<(String, Option<Needed>, usize)> = vec![(name.to_string(), None, 0)];
        let mut on_trail: HashSet<String> = HashSet::from([name.to_string()]);
        let mut problems = self.problems.borrow_mut();
        let found = loop {
            let by = trail.len().checked_sub(2).map(|i| &trail[i]);
            let by = by.and_then(|(n, at, _)| at.map(|(d, _)| (n.clone(), d.path.clone())));
            let Some((name, at, done)) = trail.last_mut() else { break None };
            let (doc, f) = match *at {
                Some(needed) => needed,
                None => {
                    let places = self.places(name);
                    match places.as_slice() {
                        [] => break Some(Problem::Missing { name: name.clone(), by }),
                        [(d, f)] if f.broken => {
                            break Some(Problem::Broken { name: name.clone(), by, at: d.place(f) });
                        }
                        [(d, f)] => *at.insert((&***d, *f)),
                        all => {
                            let places = all.iter().map(|(d, f)| d.place(f)).collect();
                            break Some(Problem::Twice { name: name.clone(), by, places });
                        }
                    }
                }
            };
            let Some(next) = f.spreads.get(*done).cloned() else {
                problems.insert(name.clone(), None);
                on_trail.remove(name);
                trail.pop();
                continue;
            };
            *done += 1;
            match problems.get(&next) {
                Some(None) => {}
                Some(Some(known)) => {
                    // that of one looked at before, told of this one by the first it is needed by
                    let known = match &**known {
                        Problem::Missing { name, by: None } => {
                            Problem::Missing { name: name.clone(), by: Some((f.name.clone(), doc.path.clone())) }
                        }
                        Problem::Twice { name, by: None, places } => Problem::Twice {
                            name: name.clone(),
                            by: Some((f.name.clone(), doc.path.clone())),
                            places: places.clone(),
                        },
                        Problem::Broken { name, by: None, at } => Problem::Broken {
                            name: name.clone(),
                            by: Some((f.name.clone(), doc.path.clone())),
                            at: at.clone(),
                        },
                        other => other.clone(),
                    };
                    break Some(known);
                }
                None if on_trail.contains(&next) => {
                    let from = trail.iter().position(|(n, _, _)| *n == next).unwrap_or(0);
                    let mut names: Vec<String> = trail[from..].iter().map(|(n, _, _)| n.clone()).collect();
                    names.push(next);
                    let paths = trail[from..].iter().filter_map(|(_, at, _)| at.map(|(d, _)| d.path.clone())).collect();
                    break Some(Problem::Round { names, paths });
                }
                None => {
                    on_trail.insert(next.clone());
                    trail.push((next, None, 0));
                }
            }
        };
        // all that come to it have it, but it is told of the last without who needs it
        let found = found.map(Rc::new);
        if let Some(problem) = &found {
            let last = trail.len() - 1;
            for (i, (n, _, _)) in trail.into_iter().enumerate() {
                let own = if i == last && problem.name() == Some(n.as_str()) { Rc::new(problem.by_none()) } else { problem.clone() };
                problems.insert(n, Some(own));
            }
        }
        drop(problems);
        self.problems.borrow().get(name).cloned().flatten()
    }

    /// The fragments these need, each once, those a fragment needs before it
    pub fn resolve<'a>(&'a self, names: &[String]) -> Result<Vec<Needed<'a>>, Rc<Problem>> {
        let mut out = vec![];
        let mut done: HashSet<&'a str> = HashSet::new();
        for name in names {
            if let Some(problem) = self.problem(name) {
                return Err(problem);
            }
            let mut trail: Vec<(Needed<'a>, usize)> = vec![];
            let mut enter = |name: &str, trail: &mut Vec<(Needed<'a>, usize)>| {
                let Some((d, f)) = self.places(name).into_iter().next() else { return };
                if done.insert(f.name.as_str()) {
                    trail.push(((&**d, f), 0));
                }
            };
            enter(name, &mut trail);
            while let Some((needed, i)) = trail.last_mut() {
                match needed.1.spreads.get(*i) {
                    Some(next) => {
                        *i += 1;
                        enter(next, &mut trail);
                    }
                    None => {
                        out.push(*needed);
                        trail.pop();
                    }
                }
            }
        }
        Ok(out)
    }
}
