//! Variables made by completion.
//!
//! In the parentheses of the variables of an operation, after "(", "," or "$": the variables the
//! operation uses and does not define, each with the type of the place it is used in.
//!
//! At a value of an argument or of a field of an input object: a new variable of the name of the
//! argument, `$code`, and with it, as additional edits of the one completion, its definition
//! `$code: ID!` in the operation (its parentheses made when it has none) and its key with an
//! empty value of its type in the block "# @variables {%" after the operation, as the REST client
//! of bluerig keeps them (the block made when there is none).  A name taken gets a number.

use crate::cst::{self, K};
use crate::text::LineIndex;
use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;
use apollo_parser::SyntaxNode;
use lsp_types::{CompletionItem, CompletionItemKind, Range, TextEdit};
use std::collections::BTreeMap;
use std::collections::HashSet;

/// The names of the variables an operation defines
fn defined(op: &SyntaxNode) -> HashSet<String> {
    op.children()
        .filter(|c| c.kind() == K::VARIABLE_DEFINITIONS)
        .flat_map(|d| d.children().filter(|c| c.kind() == K::VARIABLE_DEFINITION).collect::<Vec<_>>())
        .filter_map(|d| d.children().find(|c| c.kind() == K::VARIABLE).and_then(|v| cst::name_of(&v)))
        .collect()
}

/// The type a variable at a node is to be of, by the place it is in
fn type_of_use(schema: &Schema, var: &SyntaxNode) -> Option<ast::Type> {
    let parent = var.parent()?;
    match parent.kind() {
        K::ARGUMENT | K::OBJECT_FIELD => cst::expected_type(schema, &parent),
        K::LIST_VALUE => cst::expected_type(schema, &parent).map(|t| t.item_type().clone()),
        _ => None,
    }
}

/// The variables the operation uses and does not define, by name, with their types
fn undefined(schema: &Schema, op: &SyntaxNode) -> BTreeMap<String, Option<ast::Type>> {
    let have = defined(op);
    let mut out = BTreeMap::new();
    for v in op.descendants().filter(|n| n.kind() == K::VARIABLE) {
        if v.ancestors().any(|a| a.kind() == K::VARIABLE_DEFINITIONS) {
            continue;
        }
        let Some(name) = cst::name_of(&v) else { continue };
        if have.contains(&name) {
            continue;
        }
        let ty = type_of_use(schema, &v);
        let entry = out.entry(name).or_insert(None);
        if entry.is_none() {
            *entry = ty;
        }
    }
    out
}

/// The definitions of the variables used and not defined, for the parentheses of an operation;
/// `dollar`: the $ is typed already
pub fn definitions(schema: &Schema, op: &SyntaxNode, dollar: bool) -> Vec<CompletionItem> {
    undefined(schema, op)
        .into_iter()
        .map(|(name, ty)| {
            let ty = ty.map(|t| t.to_string()).unwrap_or_else(|| "String".to_string());
            let text = format!("${name}: {ty}");
            CompletionItem {
                label: text.clone(),
                kind: Some(CompletionItemKind::VARIABLE),
                detail: Some("used, not defined".to_string()),
                filter_text: Some(name.clone()),
                insert_text: Some(if dollar { format!("{name}: {ty}") } else { text }),
                ..CompletionItem::default()
            }
        })
        .collect()
}

/// An empty value of a type in JSON, to be filled
pub fn blank(schema: &Schema, ty: &ast::Type) -> String {
    if ty.is_list() {
        return "[]".to_string();
    }
    let named = ty.inner_named_type();
    match named.as_str() {
        "Int" => "0".to_string(),
        "Float" => "0.0".to_string(),
        "Boolean" => "false".to_string(),
        _ => match schema.types.get(named.as_str()) {
            Some(ExtendedType::Enum(e)) => {
                e.values.keys().next().map(|v| format!("\"{v}\"")).unwrap_or_else(|| "\"\"".to_string())
            }
            Some(ExtendedType::InputObject(_)) => "{}".to_string(),
            _ => "\"\"".to_string(),
        },
    }
}

fn edit_at(index: &LineIndex, offset: usize, text: String) -> TextEdit {
    let p = index.position(offset);
    TextEdit { range: Range::new(p, p), new_text: text }
}

/// The edit that puts the definition of a variable into its operation
fn definition_edit(index: &LineIndex, op: &SyntaxNode, def: &str) -> TextEdit {
    if let Some(defs) = op.children().find(|c| c.kind() == K::VARIABLE_DEFINITIONS) {
        let close = defs.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == K::R_PAREN);
        let has = defs.children().any(|c| c.kind() == K::VARIABLE_DEFINITION);
        let at = close.map(|c| usize::from(c.text_range().start())).unwrap_or(usize::from(defs.text_range().end()));
        return edit_at(index, at, if has { format!(", {def}") } else { def.to_string() });
    }
    if let Some(name) = op.children().find(|c| c.kind() == K::NAME) {
        return edit_at(index, usize::from(name.text_range().end()), format!("({def})"));
    }
    if let Some(ty) = op.children().find(|c| c.kind() == K::OPERATION_TYPE) {
        return edit_at(index, usize::from(ty.text_range().end()), format!("({def})"));
    }
    // a query without its keyword
    edit_at(index, usize::from(op.text_range().start()), format!("query({def}) "))
}

/// The edit that puts the key of a variable into the block of variables after the operation, or
/// the block with it
fn block_edit(text: &str, index: &LineIndex, op: &SyntaxNode, key: &str, value: &str) -> TextEdit {
    let pair = format!("\"{key}\": {value}");
    let op_end = usize::from(op.text_range().end());
    let eol = text[op_end..].find('\n').map(|i| op_end + i).unwrap_or(text.len());
    // the lines after the operation: blank ones, then the block
    let mut pos = eol;
    let mut block: Option<(usize, usize)> = None;
    while pos < text.len() {
        let start = pos + 1;
        let end = text[start..].find('\n').map(|i| start + i).unwrap_or(text.len());
        let line = text[start..end].trim();
        if line.is_empty() {
            pos = end;
            continue;
        }
        let is_start = line
            .strip_prefix('#')
            .map(str::trim_start)
            .and_then(|r| r.strip_prefix("@variables"))
            .is_some_and(|r| r.trim() == "{%");
        if is_start {
            // its lines, to the end
            let mut p = end;
            while p < text.len() {
                let s = p + 1;
                let e = text[s..].find('\n').map(|i| s + i).unwrap_or(text.len());
                let l = text[s..e].trim();
                if l.strip_prefix('#').is_some_and(|r| r.trim() == "%}") || !l.starts_with('#') {
                    block = Some((end + 1, s));
                    break;
                }
                p = e;
            }
        }
        break;
    }
    if let Some((from, to)) = block {
        // the last } of the JSON of the block: the key before it
        let json = &text[from..to];
        if let Some(close) = json.rfind('}') {
            let open = json.find('{');
            let inside = open.map(|o| json[o + 1..close].lines().map(|l| l.trim_start_matches(|c| c == '#' || c == ' ')).collect::<String>());
            let empty = inside.as_deref().is_none_or(|i| i.trim().is_empty());
            // after the last of the object, on its line: the } may stand on a line of its own
            let before = json[..close].trim_end_matches(|c: char| c.is_whitespace() || c == '#');
            let at = from + before.len();
            let sep = if empty { " " } else { ", " };
            // a blank before the } when there is none
            let tail = if text[at..].starts_with('}') { " " } else { "" };
            return edit_at(index, at, format!("{sep}{pair}{tail}"));
        }
        // a block with no object: one put at its start
        return edit_at(index, from, format!("# {{ {pair} }}\n"));
    }
    edit_at(index, eol, format!("\n# @variables {{%\n# {{ {pair} }}\n# %}}"))
}

/// The completion of a new variable at the value of an argument or a field of an input object,
/// `node`, its type `ty`; `dollar`: the $ is typed already
pub fn new_variable(
    schema: &Schema,
    text: &str,
    node: &SyntaxNode,
    ty: &ast::Type,
    dollar: bool,
) -> Option<CompletionItem> {
    let op = cst::definition_of(node).filter(|d| d.kind() == K::OPERATION_DEFINITION)?;
    let base = cst::name_of(node)?;
    let taken: HashSet<String> = defined(&op).into_iter().chain(undefined(schema, &op).into_keys()).collect();
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}{n}");
        n += 1;
    }
    let index = LineIndex::new(text);
    let def = format!("${name}: {ty}");
    let edits = vec![definition_edit(&index, &op, &def), block_edit(text, &index, &op, &name, &blank(schema, ty))];
    Some(CompletionItem {
        label: format!("${name}"),
        kind: Some(CompletionItemKind::VARIABLE),
        detail: Some(format!("new variable {ty}")),
        filter_text: Some(name.clone()),
        insert_text: Some(if dollar { name } else { format!("${name}") }),
        additional_text_edits: Some(edits),
        sort_text: Some("~~new".to_string()),
        ..CompletionItem::default()
    })
}
