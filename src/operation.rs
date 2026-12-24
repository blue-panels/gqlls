//! The requests of gqlls for a client that sends the queries itself, as the REST client of
//! bluerig does.
//!
//! gqlls/operation { textDocument, position, range? }: the operation under the cursor, or the one
//! in the range, ready to go:
//!
//!   { "operationName": "Orders" | null, "operationType": "query",
//!     "query": the operation, then the fragments it needs, each once,
//!     "pieces": [ { "uri", "line", "character", "queryLine", "lines" } ],
//!     "variables": { "first": null, ... } }
//!
//! A piece is a definition of the query: its first line, from 0, in the query, its number of
//! lines, and where it starts in its file, to tell the places of the errors of a response.  The
//! fragments come from the file and the other files of the project.  An error is a message for
//! the user: no operation there, a fragment missing, defined twice, or going round.
//!
//! gqlls/variables { textDocument, position, variables, offset, asked? }: what may be written at the
//! byte offset of the JSON of the variables of the operation under the cursor: the names of its
//! variables, the fields of input objects, the values of enums, true, false and null, by the
//! types the operation gives them.  asked, the user wants the list: the values the field had in
//! the responses (values.rs) by what is typed of one, or, with none known, an item whose data has
//! "ask", the query that gets them.
//!
//! gqlls/variablesFill { text, offset, variables }: { "variables" }, the JSON of the variables of
//! the operation at the byte offset with an empty value for each required one it has not; null
//! when none is missing, when the JSON does not read, or while the definitions are being written.

use crate::cst::{self, K};
use crate::text::LineIndex;
use crate::workspace::{Workspace, path_uri};
use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;
use apollo_parser::SyntaxNode;
use lsp_types::{CompletionItem, CompletionItemKind};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const OPERATION: &str = "gqlls/operation";
pub const VARIABLES: &str = "gqlls/variables";
pub const VARIABLES_FILL: &str = "gqlls/variablesFill";

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Piece {
    pub uri: String,
    pub line: u32,
    pub character: u32,
    pub query_line: u32,
    pub lines: u32,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub operation_name: Option<String>,
    pub operation_type: String,
    pub query: String,
    pub pieces: Vec<Piece>,
    pub variables: Map<String, Value>,
}

/// A definition of a file: its node and the file it is in, with the text
struct Def<'a> {
    node: SyntaxNode,
    path: &'a Path,
    text: &'a str,
}

fn fragment_name(f: &SyntaxNode) -> Option<String> {
    f.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n))
}

/// The names of the fragments a node spreads, in their order
fn spreads(node: &SyntaxNode) -> Vec<String> {
    node.descendants()
        .filter(|n| n.kind() == K::FRAGMENT_SPREAD)
        .filter_map(|s| s.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n)))
        .collect()
}

fn operations(root: &SyntaxNode) -> Vec<SyntaxNode> {
    root.descendants().filter(|n| n.kind() == K::OPERATION_DEFINITION).collect()
}

/// The operation under the cursor, or the only one in the range
fn find_operation(root: &SyntaxNode, offset: usize, range: Option<(usize, usize)>) -> Result<SyntaxNode, String> {
    if let Some((start, end)) = range {
        let inside: Vec<SyntaxNode> = operations(root)
            .into_iter()
            .filter(|o| usize::from(o.text_range().start()) >= start && usize::from(o.text_range().end()) <= end)
            .collect();
        return match inside.len() {
            0 => Err("No operation in the selection".to_string()),
            1 => Ok(inside.into_iter().next().unwrap()),
            _ => Err("Select one operation".to_string()),
        };
    }
    let at = |n: &SyntaxNode| {
        usize::from(n.text_range().start()) <= offset && offset <= usize::from(n.text_range().end())
    };
    if let Some(op) = operations(root).into_iter().find(at) {
        return Ok(op);
    }
    if root.descendants().filter(|n| n.kind() == K::FRAGMENT_DEFINITION).any(|f| at(&f)) {
        return Err("Not an operation: put the cursor on a query, mutation or subscription".to_string());
    }
    // the only operation of the file goes from anywhere
    let all = operations(root);
    match all.len() {
        1 => Ok(all.into_iter().next().unwrap()),
        0 => Err("No operation in the file".to_string()),
        _ => Err("No operation under the cursor".to_string()),
    }
}

/// The skeleton of the variables of an operation: each with its default, or null
fn skeleton(op: &SyntaxNode) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(defs) = op.children().find(|c| c.kind() == K::VARIABLE_DEFINITIONS) else { return out };
    for d in defs.children().filter(|d| d.kind() == K::VARIABLE_DEFINITION) {
        let Some(name) = d.children().find(|c| c.kind() == K::VARIABLE).and_then(|v| cst::name_of(&v)) else {
            continue;
        };
        let default = d
            .children()
            .find(|c| c.kind() == K::DEFAULT_VALUE)
            .and_then(|dv| graphql_value_json(&dv))
            .unwrap_or(Value::Null);
        out.insert(name, default);
    }
    out
}

/// The JSON of the variables of the operation at an offset with those missing that it must have,
/// each with an empty value of its type; what is there stays as it is written
pub fn fill(schema: &Schema, text: &str, offset: usize, json: &str) -> Option<String> {
    let root = cst::tree(text);
    let op = find_operation(&root, offset, None).ok()?;
    let defs = op.children().find(|c| c.kind() == K::VARIABLE_DEFINITIONS)?;
    let range = defs.text_range();
    if usize::from(range.start()) < offset && offset < usize::from(range.end()) {
        return None;
    }
    let trimmed = json.trim_end();
    let there: Map<String, Value> =
        if trimmed.trim_start().is_empty() { Map::new() } else { serde_json::from_str(trimmed).ok()? };
    let mut missing = Vec::new();
    for d in defs.children().filter(|d| d.kind() == K::VARIABLE_DEFINITION) {
        let name = d.children().find(|c| c.kind() == K::VARIABLE).and_then(|v| cst::name_of(&v));
        let (Some(name), Some(ty)) = (name, cst::written_type(&d)) else { continue };
        let default = d.children().any(|c| c.kind() == K::DEFAULT_VALUE);
        if ty.is_non_null() && !default && !there.contains_key(&name) {
            missing.push(format!("\"{name}\": {}", crate::newvar::blank(schema, &ty)));
        }
    }
    if missing.is_empty() {
        return None;
    }
    if there.is_empty() {
        return Some(format!("{{ {} }}", missing.join(", ")));
    }
    // after the last value: on its line, or each on a line as that is
    let body = trimmed.strip_suffix('}')?;
    let kept = body.trim_end();
    let sep = if body[kept.len()..].contains('\n') {
        let last = kept.rsplit('\n').next().unwrap_or("");
        let indent: String = last.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        format!(",\n{indent}")
    } else {
        ", ".to_string()
    };
    Some(format!("{kept}{sep}{}{}}}", missing.join(&sep), &body[kept.len()..]))
}

/// The JSON of a constant GraphQL value under a node, when it is one
fn graphql_value_json(node: &SyntaxNode) -> Option<Value> {
    let v = node.children().find(|c| c.kind() != K::EQ)?;
    let text = v.text().to_string();
    match v.kind() {
        K::INT_VALUE | K::FLOAT_VALUE => serde_json::from_str(&text).ok(),
        K::STRING_VALUE => serde_json::from_str(&text).ok(),
        K::BOOLEAN_VALUE => Some(Value::Bool(text == "true")),
        K::NULL_VALUE => Some(Value::Null),
        K::ENUM_VALUE => Some(Value::String(text)),
        _ => None,
    }
}

/// The operation under the cursor of a file, with the fragments it needs
pub fn operation(
    ws: &Workspace,
    path: &Path,
    text: &str,
    offset: usize,
    range: Option<(usize, usize)>,
) -> Result<Operation, String> {
    let root = cst::tree(text);
    let op = find_operation(&root, offset, range)?;

    // the fragments: of the file, then of the others; one name in two places is an error
    let others: Vec<(PathBuf, String)> = ws
        .files()
        .into_iter()
        .filter(|p| p != path)
        .filter_map(|p| ws.text_of(&p).map(|t| (p, t)))
        .collect();
    let other_trees: Vec<SyntaxNode> = others.iter().map(|(_, t)| cst::tree(t)).collect();
    let mut fragments: HashMap<String, Def> = HashMap::new();
    let mut sources: Vec<(SyntaxNode, &Path, &str)> = Vec::new();
    for f in root.descendants().filter(|n| n.kind() == K::FRAGMENT_DEFINITION) {
        sources.push((f, path, text));
    }
    for (i, (p, t)) in others.iter().enumerate() {
        for f in other_trees[i].descendants().filter(|n| n.kind() == K::FRAGMENT_DEFINITION) {
            sources.push((f, p.as_path(), t.as_str()));
        }
    }
    for (node, p, t) in sources {
        let Some(name) = fragment_name(&node) else { continue };
        if let Some(before) = fragments.get(&name) {
            let line = |d: &Def| LineIndex::new(d.text).position(d.node.text_range().start().into()).line + 1;
            let here = Def { node: node.clone(), path: p, text: t };
            return Err(format!(
                "The fragment {name} is twice: {}:{} and {}:{}",
                before.path.display(),
                line(before),
                p.display(),
                line(&here)
            ));
        }
        fragments.insert(name, Def { node, path: p, text: t });
    }

    // those the operation needs, by their spreads and theirs, each once, in the order first named
    let mut order: Vec<String> = Vec::new();
    let mut done: HashSet<String> = HashSet::new();
    fn visit(
        name: &str,
        operation: &str,
        trail: &mut Vec<String>,
        fragments: &HashMap<String, Def>,
        done: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) -> Result<(), String> {
        if done.contains(name) {
            return Ok(());
        }
        if trail.iter().any(|t| t == name) {
            return Err(format!("The fragments go round: {} -> {name}", trail.join(" -> ")));
        }
        let Some(f) = fragments.get(name) else {
            return Err(format!("No fragment {name} (of {})", trail.last().map(String::as_str).unwrap_or(operation)));
        };
        trail.push(name.to_string());
        for s in spreads(&f.node) {
            visit(&s, operation, trail, fragments, done, order)?;
        }
        trail.pop();
        done.insert(name.to_string());
        order.push(name.to_string());
        Ok(())
    }
    let op_name = op.children().find(|c| c.kind() == K::NAME).map(|n| n.text().to_string());
    let shown = op_name.as_deref().unwrap_or("the operation");
    for s in spreads(&op) {
        // the operation is not of the trail: a fragment may have its name
        visit(&s, shown, &mut vec![], &fragments, &mut done, &mut order)?;
    }

    // the query: the operation, then the fragments, each a piece of its file
    let mut query = String::new();
    let mut pieces = Vec::new();
    let mut put = |node: &SyntaxNode, p: &Path, t: &str| {
        let piece = node.text().to_string();
        let start = LineIndex::new(t).position(node.text_range().start().into());
        if !query.is_empty() {
            query.push('\n');
        }
        let query_line = query.matches('\n').count() as u32;
        let lines = piece.matches('\n').count() as u32 + 1;
        query.push_str(&piece);
        pieces.push(Piece { uri: path_uri(p), line: start.line, character: start.character, query_line, lines });
    };
    put(&op, path, text);
    for name in &order {
        let f = &fragments[name];
        put(&f.node, f.path, f.text);
    }
    let operation_type = op
        .children()
        .find(|c| c.kind() == K::OPERATION_TYPE)
        .map(|t| t.text().to_string())
        .unwrap_or_else(|| "query".to_string());
    Ok(Operation { operation_name: op_name, operation_type, query, pieces, variables: skeleton(&op) })
}

// ------------------------------------------------------------------------------------------------
// The JSON of the variables

/// Where the cursor is in a JSON being written: the keys from the top to the object or list it
/// is in (an index for a list), whether a key or a value goes there, and whether it is inside
/// the quotes of a string
#[derive(Debug, PartialEq)]
pub struct JsonPlace {
    pub path: Vec<Option<String>>,
    pub key: bool,
    pub in_string: bool,
    /// the keys given already in the object
    pub given: Vec<String>,
}

enum Frame {
    Object { key: Option<String>, expect_key: bool, given: Vec<String> },
    List,
}

/// The place of a byte offset in a JSON that may be cut there
pub fn json_place(json: &str, offset: usize) -> Option<JsonPlace> {
    let bytes = &json.as_bytes()[..offset.min(json.len())];
    let mut stack: Vec<Frame> = Vec::new();
    let mut path: Vec<Option<String>> = Vec::new();
    let mut i = 0;
    let mut in_string = false;
    let mut string = String::new();
    while i < bytes.len() {
        let c = bytes[i];
        if in_string {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_string = false;
                if let Some(Frame::Object { key, expect_key, given }) = stack.last_mut() {
                    if *expect_key {
                        *key = Some(string.clone());
                        given.push(string.clone());
                    }
                }
            } else {
                string.push(c as char);
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => {
                in_string = true;
                string.clear();
            }
            b'{' => {
                if let Some(Frame::Object { key, .. }) = stack.last() {
                    path.push(key.clone());
                } else if !stack.is_empty() {
                    path.push(None);
                }
                stack.push(Frame::Object { key: None, expect_key: true, given: vec![] });
            }
            b'[' => {
                if let Some(Frame::Object { key, .. }) = stack.last() {
                    path.push(key.clone());
                } else if !stack.is_empty() {
                    path.push(None);
                }
                stack.push(Frame::List);
            }
            b'}' | b']' => {
                stack.pop();
                if !stack.is_empty() {
                    path.pop();
                }
            }
            b':' => {
                if let Some(Frame::Object { expect_key, .. }) = stack.last_mut() {
                    *expect_key = false;
                }
            }
            b',' => {
                if let Some(Frame::Object { expect_key, key, .. }) = stack.last_mut() {
                    *expect_key = true;
                    *key = None;
                }
            }
            _ => {}
        }
        i += 1;
    }
    match stack.last() {
        None => None,
        Some(Frame::List) => Some(JsonPlace { path: path_with(&path, None), key: false, in_string, given: vec![] }),
        Some(Frame::Object { key, expect_key, given }) => {
            let mut given = given.clone();
            // a key being typed is not given yet
            if in_string && *expect_key {
                given.retain(|g| g != &string);
            }
            if *expect_key {
                Some(JsonPlace { path, key: true, in_string, given })
            } else {
                Some(JsonPlace { path: path_with(&path, key.clone()), key: false, in_string, given })
            }
        }
    }
}

fn path_with(path: &[Option<String>], last: Option<String>) -> Vec<Option<String>> {
    let mut p = path.to_vec();
    p.push(last);
    p
}

/// The type at a path of keys from the variables of an operation
fn type_at(schema: &Schema, vars: &HashMap<String, ast::Type>, path: &[Option<String>]) -> Option<ast::Type> {
    let (first, rest) = path.split_first()?;
    let mut ty = vars.get(first.as_deref()?)?.clone();
    for step in rest {
        match step {
            // an item of a list
            None => ty = ty.item_type().clone(),
            Some(field) => {
                let input = schema.get_input_object(ty.inner_named_type())?;
                ty = (*input.fields.get(field.as_str())?.ty).clone();
            }
        }
    }
    Some(ty)
}

fn json_item(label: &str, insert: String, kind: CompletionItemKind, detail: Option<String>, doc: Option<&str>) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        detail,
        insert_text: Some(insert),
        documentation: doc.filter(|d| !d.is_empty()).map(|d| lsp_types::Documentation::String(d.to_string())),
        ..CompletionItem::default()
    }
}

/// What may be written at a byte offset of the JSON of the variables of the operation under the
/// cursor of a file
pub fn variables(
    ws: &Workspace,
    text: &str,
    offset: usize,
    json: &str,
    json_offset: usize,
    asked: bool,
) -> Vec<CompletionItem> {
    let root = cst::tree(text);
    let Ok(op) = find_operation(&root, offset, None) else { return vec![] };
    let mut vars: HashMap<String, ast::Type> = HashMap::new();
    let mut order = Vec::new();
    if let Some(defs) = op.children().find(|c| c.kind() == K::VARIABLE_DEFINITIONS) {
        for d in defs.children().filter(|d| d.kind() == K::VARIABLE_DEFINITION) {
            let name = d.children().find(|c| c.kind() == K::VARIABLE).and_then(|v| cst::name_of(&v));
            if let (Some(name), Some(ty)) = (name, cst::written_type(&d)) {
                order.push(name.clone());
                vars.insert(name, ty);
            }
        }
    }
    let Some(place) = json_place(json, json_offset) else {
        // nothing yet: the object of a variable, its value empty, or of none
        let mut out = Vec::new();
        if let Some(schema) = ws.schema.as_deref().filter(|_| json.trim().is_empty()) {
            for name in &order {
                let insert = format!("{{\"{name}\": {}}}", crate::newvar::blank(schema, &vars[name]));
                out.push(json_item(name, insert, CompletionItemKind::VARIABLE, Some(vars[name].to_string()), None));
            }
        }
        out.push(json_item("{}", "{}".to_string(), CompletionItemKind::VALUE, None, None));
        return out;
    };
    let quote = |s: &str| if place.in_string { s.to_string() } else { format!("\"{s}\"") };
    let schema = ws.schema.as_deref();
    let mut out = Vec::new();
    if place.key {
        if place.path.is_empty() {
            for name in order.iter().filter(|n| !place.given.contains(n)) {
                let ty = vars[name].to_string();
                let insert = if place.in_string { name.clone() } else { format!("\"{name}\": ") };
                out.push(json_item(name, insert, CompletionItemKind::VARIABLE, Some(ty), None));
            }
        } else if let Some(schema) = schema {
            let Some(ty) = type_at(schema, &vars, &place.path) else { return out };
            if let Some(input) = schema.get_input_object(ty.inner_named_type()) {
                for f in input.fields.values().filter(|f| !place.given.iter().any(|g| g == f.name.as_str())) {
                    let insert = if place.in_string { f.name.to_string() } else { format!("\"{}\": ", f.name) };
                    out.push(json_item(&f.name, insert, CompletionItemKind::PROPERTY, Some(f.ty.to_string()), f.description.as_deref()));
                }
            }
        }
        return out;
    }
    // a value
    let Some(ty) = (match schema {
        Some(s) => type_at(s, &vars, &place.path),
        None => place.path.first().and_then(|f| f.as_ref()).and_then(|f| vars.get(f)).cloned(),
    }) else {
        return out;
    };
    let named = ty.inner_named_type().to_string();
    if let Some(schema) = schema {
        match schema.types.get(named.as_str()) {
            Some(ExtendedType::Enum(e)) => {
                for v in e.values.values() {
                    out.push(json_item(&v.value, quote(&v.value), CompletionItemKind::ENUM_MEMBER, Some(named.clone()), v.description.as_deref()));
                }
            }
            Some(ExtendedType::InputObject(_)) if !place.in_string => {
                out.push(json_item("{}", "{}".to_string(), CompletionItemKind::VALUE, Some(named.clone()), None));
            }
            _ => {}
        }
    }
    // the values it had, by what is typed of one or of its name
    if let Some(schema) = schema.filter(|_| asked) {
        if let Some(source) = crate::values::source(schema, &op, &place.path) {
            let end = json_offset.min(json.len());
            let typed = if place.in_string { json[..end].rsplit('"').next().unwrap_or("") } else { "" };
            let typed = typed.to_lowercase();
            let known = ws.values.of(&source);
            for k in known {
                let value = k.value.as_str().map(String::from).unwrap_or_else(|| k.value.to_string());
                if !value.to_lowercase().starts_with(&typed) && !k.label.to_lowercase().starts_with(&typed) {
                    continue;
                }
                let insert = if k.value.is_string() && !place.in_string { k.value.to_string() } else { value.clone() };
                out.push(json_item(&value, insert, CompletionItemKind::VALUE, Some(k.label.clone()), None));
            }
            if known.is_empty() {
                if let Some((query, what)) = crate::values::question(schema, &source) {
                    let mut i = json_item(
                        &format!("Ask the server: {what}"),
                        String::new(),
                        CompletionItemKind::REFERENCE,
                        None,
                        None,
                    );
                    i.data = Some(serde_json::json!({ "ask": query }));
                    out.push(i);
                }
            }
        }
    }
    if place.in_string {
        return out;
    }
    if named == "Boolean" {
        for b in ["true", "false"] {
            out.push(json_item(b, b.to_string(), CompletionItemKind::VALUE, Some(named.clone()), None));
        }
    }
    // a value of a scalar of any text or number: the empty one of its kind, to be filled
    let blank = match named.as_str() {
        _ if ty.is_list() => None,
        "ID" | "String" => Some("\"\""),
        "Int" => Some("0"),
        "Float" => Some("0.0"),
        _ => match schema.and_then(|s| s.types.get(named.as_str())) {
            Some(ExtendedType::Scalar(_)) => Some("\"\""),
            _ => None,
        },
    };
    if let Some(b) = blank {
        out.push(json_item(b, b.to_string(), CompletionItemKind::VALUE, Some(ty.to_string()), None));
    }
    if ty.is_list() {
        out.push(json_item("[]", "[]".to_string(), CompletionItemKind::VALUE, Some(ty.to_string()), None));
    }
    if !ty.is_non_null() {
        out.push(json_item("null", "null".to_string(), CompletionItemKind::VALUE, None, None));
    }
    out
}

// ------------------------------------------------------------------------------------------------
// The block of variables of bluerig in the file

/// A block "# @variables {%" ... "# %}" right after an operation, as the REST client of bluerig
/// keeps the variables of an operation in its file, every line a comment: the JSON of its lines
/// without "#" and one blank, and where the cursor is in it
pub struct VariablesBlock {
    pub json: String,
    pub json_offset: usize,
    /// an offset in the operation the block is of
    pub operation: usize,
}

/// The text of a comment line after "#" and one blank, and the bytes before it; None for a line
/// that is no comment
fn block_content(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start().strip_prefix('#')?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    Some((line.len() - rest.len(), rest))
}

fn is_start(line: &str) -> bool {
    let t = line.trim();
    t.strip_prefix('#')
        .map(str::trim_start)
        .and_then(|r| r.strip_prefix("@variables"))
        .is_some_and(|r| r.trim() == "{%")
}

fn is_end(line: &str) -> bool {
    let t = line.trim();
    t.strip_prefix('#').is_some_and(|r| r.trim() == "%}")
}

/// The block of variables the byte offset is in, inside its JSON, if it is in one
pub fn variables_block(text: &str, offset: usize) -> Option<VariablesBlock> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let line_of = |o: usize| starts.partition_point(|&s| s <= o) - 1;
    let line_text = |l: usize| {
        let s = starts[l];
        let e = starts.get(l + 1).map(|&e| e - 1).unwrap_or(text.len());
        text[s..e].trim_end_matches('\r')
    };
    let cursor_line = line_of(offset);
    // up to the start of the block, every line a comment
    let mut first = cursor_line;
    loop {
        let l = line_text(first);
        if is_start(l) {
            break;
        }
        if block_content(l).is_none() || is_end(l) && first != cursor_line || first == 0 {
            return None;
        }
        first -= 1;
    }
    if first == cursor_line {
        return None;
    }
    // down to its end, or the last comment line
    let mut last = cursor_line;
    while last + 1 < starts.len() && !is_end(line_text(last)) {
        let next = line_text(last + 1);
        if block_content(next).is_none() {
            break;
        }
        last += 1;
    }
    if is_end(line_text(cursor_line)) {
        return None;
    }
    let mut json = String::new();
    let mut json_offset = 0;
    for l in first + 1..=last {
        let line = line_text(l);
        if is_end(line) {
            break;
        }
        let (prefix, content) = block_content(line)?;
        if l == cursor_line {
            json_offset = json.len() + (offset - starts[l]).saturating_sub(prefix).min(content.len());
        }
        json.push_str(content);
        json.push('\n');
    }
    // the operation it follows
    let root = cst::tree(text);
    let block_start = starts[first];
    let op = operations(&root).into_iter().filter(|o| usize::from(o.text_range().end()) <= block_start).last()?;
    Some(VariablesBlock { json, json_offset, operation: usize::from(op.text_range().start()) })
}
