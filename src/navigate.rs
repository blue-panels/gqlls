//! Hover, definition and references: what a name under the cursor is, where it is defined, and
//! where it is used.
//!
//! Hover tells a field as `Type.field: T` with its arguments, an argument, a type, a value of an
//! enum, a variable, a fragment, a directive, each with its description.  Definition goes from a
//! spread to its fragment, in the file or in another of the project, and from a variable to its
//! definition in the operation.  References are those of a fragment, in every file of the project,
//! and of a variable, in its operation.

use crate::cst::{self, K};
use crate::text::LineIndex;
use crate::workspace::{Workspace, path_uri};
use apollo_compiler::Schema;
use apollo_compiler::schema::ExtendedType;
use apollo_parser::{SyntaxNode, SyntaxToken};
use lsp_types::{Location, Range};
use std::path::Path;

/// The name token under the cursor: the one it is in, or touches
fn name_at(root: &SyntaxNode, offset: usize) -> Option<SyntaxToken> {
    let at = rowan::TextSize::from(offset.min(usize::from(root.text_range().end())) as u32);
    let t = root.token_at_offset(at);
    t.clone().right_biased().filter(cst::is_name).or_else(|| t.left_biased().filter(cst::is_name))
}

/// What a name node (its parent) is: the kind of the node above the NAME
fn owner(t: &SyntaxToken) -> Option<SyntaxNode> {
    let name = t.parent()?;
    if name.kind() != K::NAME {
        return None;
    }
    name.parent()
}

fn with_description(head: String, description: Option<&str>) -> String {
    match description.filter(|d| !d.is_empty()) {
        Some(d) => format!("```graphql\n{head}\n```\n\n{d}"),
        None => format!("```graphql\n{head}\n```"),
    }
}

fn type_hover(schema: &Schema, name: &str) -> Option<String> {
    let t = schema.types.get(name)?;
    let kind = match t {
        ExtendedType::Scalar(_) => "scalar",
        ExtendedType::Object(_) => "type",
        ExtendedType::Interface(_) => "interface",
        ExtendedType::Union(_) => "union",
        ExtendedType::Enum(_) => "enum",
        ExtendedType::InputObject(_) => "input",
    };
    Some(with_description(format!("{kind} {name}"), t.description().map(|d| &**d)))
}

/// The markdown of the hover of the name at a byte offset, and its range
pub fn hover(ws: &Workspace, path: &Path, text: &str, offset: usize) -> Option<(String, Range)> {
    let root = cst::tree(text);
    let token = name_at(&root, offset)?;
    let index = LineIndex::new(text);
    let range = Range::new(
        index.position(token.text_range().start().into()),
        index.position(token.text_range().end().into()),
    );
    let node = owner(&token)?;
    let name = token.text().to_string();
    let schema = ws.schema.as_deref();
    let markdown = match node.kind() {
        K::FIELD => {
            let schema = schema?;
            let outer = node.ancestors().skip(1).find(|a| a.kind() == K::SELECTION_SET)?;
            let ty = cst::selection_type(schema, &outer)?;
            let f = cst::field_definition(schema, &node)?;
            let args: Vec<String> = f.arguments.iter().map(|a| format!("{}: {}", a.name, a.ty)).collect();
            let args = if args.is_empty() { String::new() } else { format!("({})", args.join(", ")) };
            with_description(format!("{ty}.{}{args}: {}", f.name, f.ty), f.description.as_deref())
        }
        K::ARGUMENT => {
            let schema = schema?;
            let args = node.parent()?;
            let a = cst::argument_definitions(schema, &args)?.iter().find(|a| a.name.as_str() == name)?;
            with_description(format!("{}: {}", a.name, a.ty), a.description.as_deref())
        }
        K::OBJECT_FIELD => {
            let schema = schema?;
            let ty = cst::expected_type(schema, &node.parent()?)?;
            let input = schema.get_input_object(ty.inner_named_type())?;
            let f = input.fields.get(name.as_str())?;
            with_description(format!("{}.{}: {}", input.name, f.name, f.ty), f.description.as_deref())
        }
        K::NAMED_TYPE => type_hover(schema?, &name)?,
        K::ENUM_VALUE => {
            let schema = schema?;
            let ty = cst::expected_type(schema, &node)?;
            let e = schema.get_enum(ty.inner_named_type())?;
            let v = e.values.get(name.as_str())?;
            with_description(format!("{}.{}", e.name, v.value), v.description.as_deref())
        }
        K::VARIABLE => {
            let def = variable_definition(&node, &name)?;
            let ty = cst::written_type(&def).map(|t| t.to_string()).unwrap_or_default();
            with_description(format!("${name}: {ty}"), None)
        }
        K::FRAGMENT_NAME => {
            let (_, on) = fragment(ws, path, &root, &name)?;
            with_description(format!("fragment {name} on {on}"), None)
        }
        K::DIRECTIVE => {
            let d = schema?.directive_definitions.get(name.as_str())?;
            with_description(format!("@{}", d.name), d.description.as_deref())
        }
        _ => return None,
    };
    Some((markdown, range))
}

/// The definition of a variable of name in the operation of a node
fn variable_definition(node: &SyntaxNode, name: &str) -> Option<SyntaxNode> {
    let op = cst::definition_of(node)?;
    let defs = op.children().find(|c| c.kind() == K::VARIABLE_DEFINITIONS)?;
    defs.children().filter(|d| d.kind() == K::VARIABLE_DEFINITION).find(|d| {
        d.children().find(|c| c.kind() == K::VARIABLE).and_then(|v| cst::name_of(&v)).as_deref() == Some(name)
    })
}

/// A fragment definition of a tree by name: its node
fn fragment_in(root: &SyntaxNode, name: &str) -> Option<SyntaxNode> {
    root.descendants().filter(|n| n.kind() == K::FRAGMENT_DEFINITION).find(|f| {
        f.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n)).as_deref() == Some(name)
    })
}

fn condition(f: &SyntaxNode) -> Option<String> {
    let tc = f.children().find(|c| c.kind() == K::TYPE_CONDITION)?;
    cst::name_of(&tc.children().find(|c| c.kind() == K::NAMED_TYPE)?)
}

/// A fragment by name: in the file, else in another of the project; its location and its type
fn fragment(ws: &Workspace, path: &Path, root: &SyntaxNode, name: &str) -> Option<(Location, String)> {
    let found = |file: &Path, text: &str, tree: &SyntaxNode| -> Option<(Location, String)> {
        let f = fragment_in(tree, name)?;
        let n = f.children().find(|c| c.kind() == K::FRAGMENT_NAME)?;
        let index = LineIndex::new(text);
        let range = Range::new(
            index.position(n.text_range().start().into()),
            index.position(n.text_range().end().into()),
        );
        let uri = path_uri(file).parse().ok()?;
        Some((Location { uri, range }, condition(&f).unwrap_or_default()))
    };
    let text = ws.text_of(path).unwrap_or_else(|| root.text().to_string());
    if let Some(hit) = found(path, &text, root) {
        return Some(hit);
    }
    for other in ws.files() {
        if other == path {
            continue;
        }
        let Some(text) = ws.text_of(&other) else { continue };
        let tree = cst::tree(&text);
        if let Some(hit) = found(&other, &text, &tree) {
            return Some(hit);
        }
    }
    None
}

/// Where the name at a byte offset is defined
pub fn definition(ws: &Workspace, path: &Path, text: &str, offset: usize) -> Option<Location> {
    let root = cst::tree(text);
    let token = name_at(&root, offset)?;
    let node = owner(&token)?;
    let name = token.text().to_string();
    match node.kind() {
        K::FRAGMENT_NAME => fragment(ws, path, &root, &name).map(|(l, _)| l),
        K::VARIABLE => {
            let def = variable_definition(&node, &name)?;
            let var = def.children().find(|c| c.kind() == K::VARIABLE)?;
            let index = LineIndex::new(text);
            let range = Range::new(
                index.position(var.text_range().start().into()),
                index.position(var.text_range().end().into()),
            );
            Some(Location { uri: path_uri(path).parse().ok()?, range })
        }
        _ => None,
    }
}

/// Where the fragment or the variable at a byte offset is used, its definition too with
/// `declaration`: in the order of the files, the file of the cursor first
pub fn references(ws: &Workspace, path: &Path, text: &str, offset: usize, declaration: bool) -> Vec<Location> {
    let root = cst::tree(text);
    let Some(token) = name_at(&root, offset) else { return vec![] };
    let Some(node) = owner(&token) else { return vec![] };
    let name = token.text().to_string();
    let mut out = Vec::new();
    let mut collect = |file: &Path, text: &str, under: &SyntaxNode, kind: apollo_parser::SyntaxKind| {
        let Ok(uri) = path_uri(file).parse::<lsp_types::Uri>() else { return };
        let index = LineIndex::new(text);
        let of_definition = if kind == K::VARIABLE { K::VARIABLE_DEFINITION } else { K::FRAGMENT_DEFINITION };
        for n in under.descendants().filter(|n| n.kind() == kind) {
            let defined = n.parent().is_some_and(|p| p.kind() == of_definition);
            if cst::name_of(&n).as_deref() == Some(&name) && (declaration || !defined) {
                let range = Range::new(
                    index.position(n.text_range().start().into()),
                    index.position(n.text_range().end().into()),
                );
                out.push(Location { uri: uri.clone(), range });
            }
        }
    };
    match node.kind() {
        K::VARIABLE => {
            if let Some(op) = cst::definition_of(&node) {
                collect(path, text, &op, K::VARIABLE);
            }
        }
        K::FRAGMENT_NAME => {
            collect(path, text, &root, K::FRAGMENT_NAME);
            for other in ws.files().into_iter().filter(|p| p != path) {
                if let Some(text) = ws.text_of(&other) {
                    collect(&other, &text, &cst::tree(&text), K::FRAGMENT_NAME);
                }
            }
        }
        _ => {}
    }
    out
}
