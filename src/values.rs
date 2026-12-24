//! The values a field had in the responses, offered for a filter by that field: a schema tells
//! that the code of a continent is a text, not which codes there are.  They are kept in memory
//! alone, till the server ends or gqlls/forgetValues, as when the client goes to another server.
//!
//! gqlls/responseValues { query, body }: the values in the body of a response to a query, taken in.
//! The answer: { "types" }, how many types it had rows of.
//!
//! Where a variable stands tells whose values it takes: for `continents(filter: $filter)` and the
//! path filter, code, in, those of the field code of Continent, what continents gives.  A field of
//! an object, as continent in the filter of countries, is taken as its code or its id.

use crate::cst::{self, K};
use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;
use apollo_parser::SyntaxNode;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub const RESPONSE_VALUES: &str = "gqlls/responseValues";
pub const FORGET_VALUES: &str = "gqlls/forgetValues";

/// How many values of a field are kept and asked for
const MOST: usize = 200;
/// A longer text is no key to filter by
const LONGEST: usize = 80;
/// The fields that tell a person what a row is, and those that tell it to the server
const LABELS: &[&str] = &["name", "title", "label"];
const KEYS: &[&str] = &["code", "id", "key", "slug"];

/// A value of a field, and what the row it was in is called
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub value: Value,
    pub label: String,
}

#[derive(Default)]
pub struct Values {
    /// By the type and the field
    known: HashMap<(String, String), Vec<Known>>,
}

/// The type and the field whose values are taken at a place
#[derive(Debug, PartialEq)]
pub struct Source {
    pub ty: String,
    pub field: String,
}

fn fields<'s>(schema: &'s Schema, ty: &str) -> Vec<&'s ast::FieldDefinition> {
    match schema.types.get(ty) {
        Some(ExtendedType::Object(o)) => o.fields.values().map(|f| &***f).collect(),
        Some(ExtendedType::Interface(i)) => i.fields.values().map(|f| &***f).collect(),
        _ => vec![],
    }
}

fn is_plain(schema: &Schema, f: &ast::FieldDefinition) -> bool {
    !f.ty.is_list()
        && matches!(
            schema.types.get(f.ty.inner_named_type().as_str()),
            Some(ExtendedType::Scalar(_) | ExtendedType::Enum(_))
        )
}

fn needs_arguments(f: &ast::FieldDefinition) -> bool {
    f.arguments.iter().any(|a| a.ty.is_non_null() && a.default_value.is_none())
}

/// The first of the names that is a plain field of a type, to be had without arguments
fn first_of<'n>(schema: &Schema, ty: &str, names: &[&'n str], but: &str) -> Option<&'n str> {
    let all = fields(schema, ty);
    names
        .iter()
        .copied()
        .filter(|n| *n != but)
        .find(|n| all.iter().any(|f| f.name.as_str() == *n && is_plain(schema, f) && !needs_arguments(f)))
}

impl Values {
    pub fn forget(&mut self) {
        self.known.clear();
    }

    pub fn of(&self, source: &Source) -> &[Known] {
        self.known.get(&(source.ty.clone(), source.field.clone())).map(Vec::as_slice).unwrap_or(&[])
    }

    fn add_row(&mut self, ty: &str, row: &[(String, Value)]) {
        for (field, value) in row {
            let text = match value {
                Value::String(s) if !s.is_empty() && s.chars().count() <= LONGEST => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => continue,
            };
            let names = if LABELS.contains(&field.as_str()) { KEYS } else { LABELS };
            let label = names
                .iter()
                .find_map(|n| row.iter().find(|(f, _)| f == n))
                .map(|(_, v)| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
                .filter(|l| *l != text)
                .unwrap_or_default();
            let list = self.known.entry((ty.to_string(), field.clone())).or_default();
            if let Some(k) = list.iter_mut().find(|k| k.value == *value) {
                // a later response may tell its name
                if k.label.is_empty() {
                    k.label = label;
                }
            } else if list.len() < MOST {
                list.push(Known { value: value.clone(), label });
            }
        }
    }

    /// The values of the body of a response to a query, its fragments with it
    pub fn take(&mut self, schema: &Schema, query: &str, body: &str) -> usize {
        let Ok(body) = serde_json::from_str::<Value>(body) else { return 0 };
        let Some(data) = body.get("data") else { return 0 };
        let root = cst::tree(query);
        let Some(op) = root.children().find(|n| n.kind() == K::OPERATION_DEFINITION) else { return 0 };
        let Some(set) = op.children().find(|c| c.kind() == K::SELECTION_SET) else { return 0 };
        let Some(ty) = cst::selection_type(schema, &set) else { return 0 };
        let mut rows = Vec::new();
        walk(schema, &root, &set, &ty, data, &mut rows, 0);
        let mut types: Vec<&str> = rows.iter().map(|(t, _)| t.as_str()).collect();
        types.sort_unstable();
        types.dedup();
        let count = types.len();
        for (ty, row) in &rows {
            self.add_row(ty, row);
        }
        count
    }
}

type Rows = Vec<(String, Vec<(String, Value)>)>;

/// The rows of a value selected by a set, those under it too
fn walk(schema: &Schema, root: &SyntaxNode, set: &SyntaxNode, ty: &str, value: &Value, rows: &mut Rows, depth: usize) {
    if depth > 64 {
        return;
    }
    match value {
        Value::Array(items) => {
            for v in items {
                walk(schema, root, set, ty, v, rows, depth + 1);
            }
        }
        Value::Object(map) => {
            let mut row = Vec::new();
            select(schema, root, set, ty, map, &mut row, rows, depth, &mut HashSet::new());
            if !row.is_empty() {
                rows.push((ty.to_string(), row));
            }
        }
        _ => {}
    }
}

/// The plain fields of one object into its row; its objects, into rows of theirs
#[allow(clippy::too_many_arguments)]
fn select(
    schema: &Schema,
    root: &SyntaxNode,
    set: &SyntaxNode,
    ty: &str,
    map: &Map<String, Value>,
    row: &mut Vec<(String, Value)>,
    rows: &mut Rows,
    depth: usize,
    // the fragments the object has had: one more time they give the same
    seen: &mut HashSet<String>,
) {
    if depth > 64 {
        return;
    }
    let inner = |n: &SyntaxNode| n.children().find(|c| c.kind() == K::SELECTION_SET);
    for s in set.children() {
        match s.kind() {
            K::FIELD => {
                let Some(name) = cst::name_of(&s) else { continue };
                let alias = s.children().find(|c| c.kind() == K::ALIAS).and_then(|a| cst::name_of(&a));
                let Some(value) = map.get(alias.as_deref().unwrap_or(&name)) else { continue };
                let Some(def) = cst::field_definition(schema, &s) else { continue };
                match inner(&s) {
                    Some(set) => walk(schema, root, &set, def.ty.inner_named_type().as_str(), value, rows, depth + 1),
                    None if !row.iter().any(|(f, _)| *f == name) => row.push((name, value.clone())),
                    None => {}
                }
            }
            K::INLINE_FRAGMENT => {
                if let Some(set) = inner(&s) {
                    select(schema, root, &set, ty, map, row, rows, depth + 1, seen);
                }
            }
            K::FRAGMENT_SPREAD => {
                let named = |n: &SyntaxNode| {
                    n.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n))
                };
                let name = named(&s);
                if name.as_ref().is_none_or(|n| !seen.insert(n.clone())) {
                    continue;
                }
                let fragment = root
                    .children()
                    .find(|n| n.kind() == K::FRAGMENT_DEFINITION && name.is_some() && named(n) == name);
                if let Some(set) = fragment.as_ref().and_then(inner) {
                    select(schema, root, &set, ty, map, row, rows, depth + 1, seen);
                }
            }
            _ => {}
        }
    }
}

/// Whose values a place in the JSON of the variables takes: `path` from the name of the variable,
/// None for an item of a list
pub fn source(schema: &Schema, op: &SyntaxNode, path: &[Option<String>]) -> Option<Source> {
    let (var, rest) = path.split_first()?;
    let var = var.as_deref()?;
    let rest: Vec<&str> = rest.iter().filter_map(|k| k.as_deref()).collect();
    // a pattern is no value
    if rest.last().is_some_and(|k| ["regex", "like", "match", "contains", "glob"].iter().any(|p| k.contains(p))) {
        return None;
    }
    op.descendants()
        .filter(|n| n.kind() == K::VARIABLE && cst::name_of(n).as_deref() == Some(var))
        .filter(|n| n.parent().is_some_and(|p| p.kind() != K::VARIABLE_DEFINITION))
        .find_map(|n| {
            // the keys of the objects around it, then the argument
            let mut keys = Vec::new();
            let mut argument = None;
            for a in n.ancestors() {
                match a.kind() {
                    K::OBJECT_FIELD => keys.insert(0, cst::name_of(&a)?),
                    K::ARGUMENT => {
                        argument = Some(a);
                        break;
                    }
                    _ => {}
                }
            }
            let argument = argument?;
            keys.insert(0, cst::name_of(&argument)?);
            keys.extend(rest.iter().map(|k| k.to_string()));
            let field = argument.parent()?.parent().filter(|f| f.kind() == K::FIELD)?;
            let ty = cst::field_definition(schema, &field)?.ty.inner_named_type().to_string();
            keys.iter().find_map(|k| {
                let f = fields(schema, &ty).into_iter().find(|f| f.name.as_str() == k)?;
                if is_plain(schema, f) {
                    return Some(Source { ty: ty.clone(), field: k.clone() });
                }
                let of = f.ty.inner_named_type().to_string();
                let field = first_of(schema, &of, KEYS, "")?.to_string();
                Some(Source { ty: of, field })
            })
        })
}

/// A small query that asks the server for the values of a source, and what it is: a list the root
/// of queries gives without arguments; None when there is none
pub fn question(schema: &Schema, source: &Source) -> Option<(String, String)> {
    let root = schema.root_operation(ast::OperationType::Query)?;
    let list = fields(schema, root.as_str())
        .into_iter()
        .find(|f| f.ty.is_list() && f.ty.inner_named_type().as_str() == source.ty && !needs_arguments(f))?;
    let names = if LABELS.contains(&source.field.as_str()) { KEYS } else { LABELS };
    let mut asked = vec![source.field.as_str()];
    asked.extend(first_of(schema, &source.ty, names, &source.field));
    // no more than are kept, where the list may be cut
    let cut = list
        .arguments
        .iter()
        .find(|a| ["first", "limit"].contains(&a.name.as_str()) && a.ty.inner_named_type() == "Int")
        .map(|a| format!("({}: {MOST})", a.name))
        .unwrap_or_default();
    Some((
        format!("query Values {{ {}{cut} {{ {} }} }}", list.name, asked.join(" ")),
        format!("{} of {}", asked.join(", "), list.name),
    ))
}
