//! gqlls/extract and the code action "Values to variables": the values written in an operation made
//! its variables.
//!
//! gqlls/extract { text, offset, range?: { from, to }, variables }: the operation at the byte
//! offset, or with a range the values it touches; variables, the JSON the client has for it.  The
//! answer: { "edits", "variables": { "operation", "text" } }, as that of gqlls/typeEdit; an error is
//! a message for the user.
//!
//! A value of an argument goes whole, an object too; one that has variables in it already gives
//! those of its fields that have none.  Each variable has the name and the type of its argument, a
//! number after a name taken.  null stays, and so do the arguments of directives.
//!
//! The code action is for a client that has no place for the variables: the values become their
//! defaults, `$first: Int = 5`.

use crate::cst::{self, K};
use crate::newvar;
use crate::text::{LineIndex, floor};
use crate::typeedit::{Edit, Edits, Variables};
use apollo_compiler::ast::{self, Selection, Value};
use apollo_compiler::{Node, Schema};
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

pub const EXTRACT: &str = "gqlls/extract";

/// The JSON of a constant value, its numbers as they are written; None with a variable in it
fn json(value: &Value) -> Option<String> {
    let string = |s: &str| serde_json::Value::from(s).to_string();
    Some(match value {
        Value::Variable(_) => return None,
        Value::Null => "null".to_string(),
        Value::Enum(name) => string(name),
        Value::String(s) => string(s),
        Value::Int(i) => i.as_str().to_string(),
        Value::Float(f) => f.as_str().to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::List(items) => {
            let items: Option<Vec<String>> = items.iter().map(|v| json(v)).collect();
            format!("[{}]", items?.join(", "))
        }
        Value::Object(fields) if fields.is_empty() => "{}".to_string(),
        Value::Object(fields) => {
            let fields: Option<Vec<String>> =
                fields.iter().map(|(n, v)| json(v).map(|v| format!("{}: {v}", string(n)))).collect();
            format!("{{ {} }}", fields?.join(", "))
        }
    })
}

/// A value to be a variable
struct Found {
    /// In the text
    at: Range<usize>,
    /// Of the argument, or of the field of an object
    name: String,
    ty: ast::Type,
    json: String,
    /// The argument it is of: one written twice with one value is one variable
    of: String,
}

struct Search<'a> {
    schema: &'a Schema,
    /// Where the operation starts in the text
    base: usize,
    range: Option<Range<usize>>,
    found: Vec<Found>,
}

impl Search<'_> {
    fn selections(&mut self, ty: &str, set: &[Selection]) {
        for s in set {
            match s {
                Selection::Field(f) => {
                    let Ok(def) = self.schema.type_field(ty, &f.name) else { continue };
                    for a in &f.arguments {
                        if let Some(d) = def.arguments.iter().find(|d| d.name == a.name) {
                            self.value(&a.name, &d.ty, &a.value, format!("{ty}.{}.{}", f.name, a.name));
                        }
                    }
                    self.selections(def.ty.inner_named_type(), &f.selection_set);
                }
                Selection::InlineFragment(f) => {
                    self.selections(f.type_condition.as_ref().map(|t| t.as_str()).unwrap_or(ty), &f.selection_set);
                }
                Selection::FragmentSpread(_) => {}
            }
        }
    }

    fn value(&mut self, name: &str, ty: &ast::Type, value: &Node<Value>, of: String) {
        let Some(span) = value.location() else { return };
        let at = self.base + span.offset()..self.base + span.end_offset();
        let object = matches!(&**value, Value::Object(_));
        let whole = match &self.range {
            None => true,
            Some(r) if r.end <= at.start || at.end <= r.start => return,
            // an object with some of it selected gives that
            Some(r) => !object || (r.start <= at.start && at.end <= r.end),
        };
        if matches!(&**value, Value::Null) {
            return;
        }
        if let Some(json) = json(value).filter(|_| whole) {
            self.found.push(Found { at, name: name.to_string(), ty: ty.clone(), json, of });
            return;
        }
        let Value::Object(fields) = &**value else { return };
        let Some(input) = self.schema.get_input_object(ty.inner_named_type()) else { return };
        for (n, v) in fields {
            if let Some(d) = input.fields.get(n.as_str()) {
                self.value(n, &d.ty, v, format!("{of}.{n}"));
            }
        }
    }
}

/// Where the values go
pub enum To<'a> {
    /// Into the JSON the client has for the operation
    Json(&'a str),
    /// Into the definitions of the variables
    Defaults,
}

/// The edits that make variables of the values of the operation at an offset, and their JSON
pub fn extract(
    schema: &Schema,
    text: &str,
    offset: usize,
    range: Option<Range<usize>>,
    to: To,
) -> Result<Edits, String> {
    let range = range.map(|r| floor(text, r.start)..floor(text, r.end)).filter(|r| r.start < r.end);
    let offset = range.as_ref().map(|r| r.start).unwrap_or(floor(text, offset));
    let root = cst::tree_at(text, offset);
    let op = crate::operation::find_operation(&root, offset)?;
    let start = usize::from(op.text_range().start());
    let source = op.text().to_string();
    let doc = ast::Document::parse(&source, Path::new("operation")).map_err(|_| "The operation does not read")?;
    let Some(ast::Definition::OperationDefinition(def)) = doc.definitions.first() else {
        return Err("The operation does not read".to_string());
    };
    let ty = schema.root_operation(def.operation_type).ok_or("The schema has no such operations")?;
    let mut search = Search { schema, base: start, range, found: vec![] };
    search.selections(ty, &def.selection_set);
    if search.found.is_empty() {
        return Err("No values there to make variables of".to_string());
    }

    // a name of the JSON is taken too: its value is of something else
    let mut taken: HashSet<String> = newvar::taken(schema, &op);
    if let To::Json(json) = to {
        if let Ok(serde_json::Value::Object(there)) = serde_json::from_str(json) {
            taken.extend(there.into_iter().map(|(k, _)| k));
        }
    }
    let mut made: Vec<(&Found, String)> = vec![];
    let mut edits = vec![];
    for f in &search.found {
        let same = made.iter().find(|(m, _)| m.of == f.of && m.json == f.json).map(|(_, name)| name.clone());
        let name = same.unwrap_or_else(|| {
            let name = newvar::unique(&f.name, &taken);
            taken.insert(name.clone());
            made.push((f, name.clone()));
            name
        });
        edits.push(Edit { from: f.at.start, to: f.at.end, text: format!("${name}") });
    }
    let index = LineIndex::new(text);
    let define = |(f, name): &(&Found, String)| match to {
        To::Json(_) => format!("${name}: {}", f.ty),
        To::Defaults => format!("${name}: {} = {}", f.ty, &text[f.at.clone()]),
    };
    let definitions: Vec<String> = made.iter().map(define).collect();
    let e = newvar::definition_edit(&index, &op, &definitions.join(", "));
    edits.push(Edit { from: index.offset(e.range.start), to: index.offset(e.range.end), text: e.new_text });
    let kept = match to {
        To::Json(json) => {
            let pairs: Vec<(String, String)> = made.iter().map(|(f, name)| (name.clone(), f.json.clone())).collect();
            let json = crate::operation::with_keys(json, &pairs).ok_or("The variables are no JSON object")?;
            let operation = def.name.as_ref().map(|n| n.to_string()).unwrap_or_default();
            Some(Variables { operation, text: json })
        }
        To::Defaults => None,
    };
    edits.sort_by(|a, b| b.from.cmp(&a.from));
    Ok(Edits { edits, variables: kept })
}

/// The edits of the code action at a range, when there is something to extract
pub fn is_there(schema: &Schema, text: &str, range: Range<usize>) -> Option<Edits> {
    let selected = (range.start < range.end).then(|| range.clone());
    let root = cst::tree_at(text, range.start);
    let op = crate::operation::find_operation(&root, range.start).ok()?;
    // from anywhere in a file of one operation it is a surprise
    let r = op.text_range();
    if op.kind() != K::OPERATION_DEFINITION || range.start < usize::from(r.start()) || usize::from(r.end()) < range.start {
        return None;
    }
    extract(schema, text, range.start, selected, To::Defaults).ok()
}
