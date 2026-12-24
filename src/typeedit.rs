//! gqlls/typeEdit { text, offset, type, mode, fields?, root?, field? }: a type of the schema put into a file of queries,
//! the text of the client and a byte offset in it, as the window of the schema of bluerig asks:
//!
//!   fields     its fields of values at the cursor, in the selection there; in one of another
//!              type it may be, `... on Type { }` around them; those selected there already not
//!   fragment   `fragment TypeFields on Type { ... }` at the end of the file, and its spread at
//!              the cursor when a selection there may have it
//!   query      an operation at the end of the file: the root field that gives the type, its
//!              required arguments as variables, their JSON in "variables"
//!
//! root, field: for query, the root type and its field the operation is to be of, all its arguments
//! as variables; a mutation of the root of mutations.
//!
//! fields: the names of the fields to be taken in place of its fields of values; one of an object
//! comes with the fields of values of that in braces, one with required arguments with their names.
//!
//! The answer: { "edits": [ { "from", "to", "text" } ] }, byte offsets of the text given, the last
//! first, to be applied in their order; an error is a message for the user.
//!
//! gqlls/typeAt { text, offset }: { "type" }, the type the selection at the offset is of, null out
//! of every selection.

use crate::cst::{self, K};
use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;
use serde::Serialize;
use std::collections::HashSet;

pub const TYPE_EDIT: &str = "gqlls/typeEdit";
pub const TYPE_AT: &str = "gqlls/typeAt";

#[derive(Serialize, Debug, PartialEq)]
pub struct Edit {
    pub from: usize,
    pub to: usize,
    pub text: String,
}

/// The variables of an operation, for the client to keep: the name of the operation and their JSON
#[derive(Serialize, Debug)]
pub struct Variables {
    pub operation: String,
    pub text: String,
}

#[derive(Serialize, Debug)]
pub struct Edits {
    pub edits: Vec<Edit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables: Option<Variables>,
}

/// The fields of a type that are values, with no argument to be given
pub fn value_fields(schema: &Schema, ty: &str) -> Vec<String> {
    let fields = match schema.types.get(ty) {
        Some(ExtendedType::Object(o)) => &o.fields,
        Some(ExtendedType::Interface(i)) => &i.fields,
        _ => return vec!["__typename".to_string()],
    };
    let out: Vec<String> = fields
        .values()
        .filter(|f| {
            matches!(
                schema.types.get(f.ty.inner_named_type().as_str()),
                Some(ExtendedType::Scalar(_) | ExtendedType::Enum(_))
            ) && !f.arguments.iter().any(|a| a.ty.is_non_null() && a.default_value.is_none())
        })
        .map(|f| f.name.to_string())
        .collect();
    if out.is_empty() { vec!["__typename".to_string()] } else { out }
}

/// The lines of the fields of a type to be put into a selection but those in `there`: its fields
/// of values, or those chosen by name, one of an object with the fields of values of that
fn field_lines(schema: &Schema, ty: &str, chosen: &[String], there: &HashSet<String>) -> Result<Vec<String>, String> {
    if chosen.is_empty() {
        return Ok(value_fields(schema, ty).into_iter().filter(|f| !there.contains(f)).collect());
    }
    let mut out = Vec::new();
    for name in chosen.iter().filter(|f| !there.contains(*f)) {
        let field = schema.type_field(ty, name).map_err(|_| format!("No field {name} in {ty}"))?;
        let args: Vec<String> = field
            .arguments
            .iter()
            .filter(|a| a.ty.is_non_null() && a.default_value.is_none())
            .map(|a| format!("{}: ", a.name))
            .collect();
        let head = if args.is_empty() { name.clone() } else { format!("{name}({})", args.join(", ")) };
        let of = field.ty.inner_named_type().as_str();
        if matches!(
            schema.types.get(of),
            Some(ExtendedType::Object(_) | ExtendedType::Interface(_) | ExtendedType::Union(_))
        ) {
            out.push(format!("{head} {{"));
            out.extend(value_fields(schema, of).iter().map(|f| format!("  {f}")));
            out.push("}".to_string());
        } else {
            out.push(head);
        }
    }
    Ok(out)
}

/// The indent of the line of an offset, and whether only blanks stand before it on its line
fn line_at(text: &str, offset: usize) -> (String, bool) {
    let bol = text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let before = &text[bol..offset];
    let indent: String = before.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    (indent.clone(), before.len() == indent.len())
}

fn step(indent: &str) -> &'static str {
    if indent.contains('\t') { "\t" } else { "  " }
}

/// Where something may be put into a selection for a cursor at `offset`: not inside a field or a
/// comment, but after it
fn between(set: &apollo_parser::SyntaxNode, offset: usize) -> usize {
    let inside = |r: rowan::TextRange| usize::from(r.start()) < offset && offset < usize::from(r.end());
    let of = |r: rowan::TextRange| usize::from(r.end());
    let comment = set
        .children_with_tokens()
        .chain(set.descendants_with_tokens())
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == K::COMMENT && (inside(t.text_range()) || of(t.text_range()) == offset));
    let after = comment.map(|t| of(t.text_range())).unwrap_or(offset);
    let field = set.children().map(|c| c.text_range()).find(|r| usize::from(r.start()) < after && after < of(*r));
    field.map(of).unwrap_or(after)
}

/// Lines put into a selection at the cursor, as the selection is written: one on a line stays on it
/// while it fits, else each field is on a line, and the brace on its own
fn lines_at(text: &str, set: &apollo_parser::SyntaxNode, offset: usize, lines: &[String]) -> Edit {
    let offset = between(set, offset);
    let open = usize::from(set.text_range().start());
    let written = set.text().to_string();
    let written = written.trim_end();
    let line_of = |at: usize| {
        let bol = text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        (bol, text[at..].find('\n').map(|i| at + i).unwrap_or(text.len()))
    };
    let (bol, eol) = line_of(open);
    let brace = line_at(text, open).0;
    let child = format!("{brace}{}", step(&brace));

    if written.ends_with('}') && !written.contains('\n') {
        let close = open + written.len() - 1;
        let mut fields: Vec<&str> = vec![];
        let children: Vec<(usize, String)> = set
            .children()
            .map(|c| (usize::from(c.text_range().start()), c.text().to_string().trim_end_matches([' ', '\t', ',']).to_string()))
            .collect();
        let inline: Vec<&str> = lines.iter().map(|l| l.trim()).collect();
        fields.extend(children.iter().filter(|(at, _)| *at < offset).map(|(_, t)| t.as_str()));
        fields.extend(&inline);
        fields.extend(children.iter().filter(|(at, _)| *at >= offset).map(|(_, t)| t.as_str()));
        let one = format!("{{ {} }}", fields.join(" "));
        let rest = text[close + 1..eol].trim_end();
        if (text[bol..open].chars().count() + one.chars().count() + rest.chars().count()) <= crate::format::WIDTH {
            return Edit { from: open, to: close + 1, text: one };
        }
        // a line for each: those there, and the new ones with the lines they have
        let mut out = String::from("{");
        for (_, t) in children.iter().filter(|(at, _)| *at < offset) {
            out.push_str(&format!("\n{child}{t}"));
        }
        for l in lines {
            out.push_str(&format!("\n{child}{l}"));
        }
        for (_, t) in children.iter().filter(|(at, _)| *at >= offset) {
            out.push_str(&format!("\n{child}{t}"));
        }
        return Edit { from: open, to: close + 1, text: format!("{out}\n{brace}}}") };
    }

    let (bol, eol) = line_of(offset);
    let before = &text[bol..offset];
    let rest = &text[offset..eol];
    let after = rest.trim();
    let to = if after.is_empty() { offset } else { offset + (rest.len() - rest.trim_start().len()) };
    let (from, indent, first) = if before.trim().is_empty() {
        // a line of its own, at the place it is begun
        (bol, if before.is_empty() { child.clone() } else { before.to_string() }, "")
    } else {
        // under the line; the first of the selection a step in
        let of_brace = bol <= open && text[open + 1..offset].trim().is_empty();
        let indent = if of_brace { child.clone() } else { line_at(text, offset).0 };
        (bol + before.trim_end().len(), indent, "\n")
    };
    let body = lines.join(&format!("\n{indent}"));
    let last = match after.chars().next() {
        None => String::new(),
        Some('}') => format!("\n{brace}"),
        Some(_) => format!("\n{indent}"),
    };
    Edit { from, to, text: format!("{first}{indent}{body}{last}") }
}

/// The selection set at a byte offset, its type
fn selection_at(schema: &Schema, text: &str, offset: usize) -> Option<(apollo_parser::SyntaxNode, String)> {
    let root = cst::tree_at(text, offset);
    let place = cst::place(&root, text, offset);
    let before = place.before?;
    let set = cst::container(&before, offset)
        .filter(|c| c.kind() == K::SELECTION_SET && usize::from(c.text_range().start()) < offset)?;
    let ty = cst::selection_type(schema, &set)?;
    Some((set, ty))
}

/// The type the selection at a byte offset is of
pub fn type_at(schema: &Schema, text: &str, offset: usize) -> Option<String> {
    selection_at(schema, text, crate::text::floor(text, offset)).map(|(_, ty)| ty)
}

fn fields_edit(schema: &Schema, text: &str, offset: usize, ty: &str, chosen: &[String]) -> Result<Edits, String> {
    let (set, sel) =
        selection_at(schema, text, offset).ok_or("Put the cursor of the file in a selection of fields")?;
    if sel == ty || schema.is_subtype(ty, &sel) {
        // those there already not again
        let there: HashSet<String> =
            set.children().filter(|c| c.kind() == K::FIELD).filter_map(|f| cst::name_of(&f)).collect();
        let fields = field_lines(schema, ty, chosen, &there)?;
        if fields.is_empty() {
            return Err(format!("The fields of {ty} are there already"));
        }
        return Ok(Edits { edits: vec![lines_at(text, &set, offset, &fields)], variables: None });
    }
    if cst::applies(schema, ty, &sel) {
        let (indent, _) = line_at(text, offset);
        let s = step(&indent);
        let fields = field_lines(schema, ty, chosen, &HashSet::new())?;
        let mut lines = vec![format!("... on {ty} {{")];
        lines.extend(fields.iter().map(|f| format!("{s}{f}")));
        lines.push("}".to_string());
        return Ok(Edits { edits: vec![lines_at(text, &set, offset, &lines)], variables: None });
    }
    Err(format!("{ty} is not selected there: the selection is of {sel}"))
}

/// The names of the definitions of a text, of a kind
fn names(text: &str, kind: apollo_parser::SyntaxKind) -> HashSet<String> {
    let trees = cst::trees(text);
    trees
        .iter()
        .flat_map(|(_, t)| t.descendants())
        .filter(|n| n.kind() == kind)
        .filter_map(|d| {
            if kind == K::FRAGMENT_DEFINITION {
                d.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n))
            } else {
                cst::name_of(&d)
            }
        })
        .collect()
}

/// Text put at the end of the file, after an empty line
fn at_end(text: &str, block: &str) -> Edit {
    let trimmed = text.trim_end_matches(['\n', ' ', '\t']);
    let sep = if trimmed.is_empty() { "" } else { "\n\n" };
    Edit { from: trimmed.len(), to: text.len(), text: format!("{sep}{block}\n") }
}

fn fragment_edit(schema: &Schema, text: &str, offset: usize, ty: &str, chosen: &[String]) -> Result<Edits, String> {
    let taken = names(text, K::FRAGMENT_DEFINITION);
    let name = crate::newvar::unique(&format!("{ty}Fields"), &taken);
    let fields = field_lines(schema, ty, chosen, &HashSet::new())?;
    let block = format!("fragment {name} on {ty} {{\n  {}\n}}", fields.join("\n  "));
    let mut edits = vec![at_end(text, &block)];
    // the spread at the cursor, where it may be
    if let Some((set, sel)) = selection_at(schema, text, offset) {
        if cst::applies(schema, ty, &sel) {
            edits.push(lines_at(text, &set, offset, &[format!("...{name}")]));
        }
    }
    Ok(Edits { edits, variables: None })
}

/// An operation of a root field: `root` and the name of the field, or, with none given, the field
/// of queries that gives the type.  A field chosen has all its arguments as variables, those not
/// required to be left out; else the required alone
fn query_edit(
    schema: &Schema,
    text: &str,
    ty: &str,
    chosen: &[String],
    root_field: Option<(&str, &str)>,
) -> Result<Edits, String> {
    let mut kind = "query";
    let field: &ast::FieldDefinition = match root_field {
        Some((root, name)) => {
            kind = [
                (ast::OperationType::Query, "query"),
                (ast::OperationType::Mutation, "mutation"),
                (ast::OperationType::Subscription, "subscription"),
            ]
            .into_iter()
            .find(|(op, _)| schema.root_operation(*op).is_some_and(|r| r.as_str() == root))
            .map(|(_, word)| word)
            .ok_or_else(|| format!("{root} is no root type"))?;
            schema.type_field(root, name).map_err(|_| format!("No field {name} in {root}"))?
        }
        None => {
            // one of it before a list of it
            let root = schema
                .root_operation(ast::OperationType::Query)
                .and_then(|r| schema.get_object(r.as_str()))
                .ok_or("The schema has no queries")?;
            let mut candidates: Vec<&ast::FieldDefinition> =
                root.fields.values().map(|f| &***f).filter(|f| f.ty.inner_named_type() == ty).collect();
            candidates.sort_by_key(|f| (f.ty.is_list(), f.arguments.len()));
            candidates.first().copied().ok_or_else(|| format!("No query gives {ty}"))?
        }
    };
    let name = match root_field {
        Some((_, name)) => name[..1].to_uppercase() + &name[1..],
        None => ty.to_string(),
    };
    let op = crate::newvar::unique(&name, &names(text, K::OPERATION_DEFINITION));
    let mut defs = Vec::new();
    let mut args = Vec::new();
    let mut keys = Vec::new();
    for a in &field.arguments {
        let var = a.name.to_string();
        let required = a.ty.is_non_null() && a.default_value.is_none();
        if required {
            defs.push(format!("${var}: {}", a.ty));
            keys.push(format!("\"{var}\": {}", crate::newvar::blank(schema, &a.ty)));
        } else if root_field.is_some() {
            // one with a default may be left out: its variable too
            let ty = a.ty.to_string();
            defs.push(format!("${var}: {}", ty.strip_suffix('!').unwrap_or(&ty)));
        } else {
            continue;
        }
        args.push(format!("{}: ${var}", a.name));
    }
    let defs = if defs.is_empty() { String::new() } else { format!("({})", defs.join(", ")) };
    let args = if args.is_empty() { String::new() } else { format!("({})", args.join(", ")) };
    let of = field.ty.inner_named_type().as_str();
    let body = match schema.types.get(of) {
        Some(ExtendedType::Scalar(_) | ExtendedType::Enum(_)) => String::new(),
        // the fields chosen are of the type given: another field of the root has its own
        _ => {
            let chosen = if of == ty { chosen } else { &[] };
            format!(" {{\n    {}\n  }}", field_lines(schema, of, chosen, &HashSet::new())?.join("\n    "))
        }
    };
    let block = format!("{kind} {op}{defs} {{\n  {}{args}{body}\n}}", field.name);
    let mut variables = None;
    if !keys.is_empty() {
        let json = format!("{{ {} }}", keys.join(", "));
        variables = Some(Variables { operation: op.clone(), text: json });
    }
    Ok(Edits { edits: vec![at_end(text, &block)], variables })
}

/// The edits of a type put into a text, by mode; `chosen`: its fields by name, empty for those of
/// values; `root_field`: for a query, the root type and its field the operation is to be of
pub fn type_edit(
    schema: &Schema,
    text: &str,
    offset: usize,
    ty: &str,
    mode: &str,
    chosen: &[String],
    root_field: Option<(&str, &str)>,
) -> Result<Edits, String> {
    let offset = crate::text::floor(text, offset);
    if !schema.types.contains_key(ty) {
        return Err(format!("No type {ty} in the schema"));
    }
    let mut edits = match mode {
        "fields" => fields_edit(schema, text, offset, ty, chosen)?,
        "fragment" => fragment_edit(schema, text, offset, ty, chosen)?,
        "query" => query_edit(schema, text, ty, chosen, root_field)?,
        _ => return Err(format!("No mode {mode}")),
    };
    // the last first, so that each applies to the text the ones before left
    edits.edits.sort_by(|a, b| b.from.cmp(&a.from));
    Ok(edits)
}
