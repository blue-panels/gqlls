//! What may be written at the cursor of a query, by the schema.
//!
//! The place is told by the token before the cursor, or before the name being typed, and by the
//! brackets still open around it:
//!
//!   in a selection set           the fields of its type, `__typename`
//!   after `...`                  the fragments that may be spread there, `on`
//!   after `on`                   the types a fragment may be on
//!   in the arguments of a field  its arguments not given yet; after `:`, values of the type
//!   in an object value           the fields of its input type not given yet
//!   in a list value              values of the type of its items
//!   after `@`                    the directives
//!   after `$`                    the variables of the operation
//!   after `:` of a variable      the input types
//!   out of every definition      query, mutation, subscription, fragment
//!
//! A value of a type: the values of an enum, true and false, null when it may be null, and the
//! variables of the operation.

use crate::cst::{self, K};
use crate::workspace::Workspace;
use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;
use apollo_parser::{SyntaxNode, SyntaxToken};
use lsp_types::{CompletionItem, CompletionItemKind, CompletionItemTag, Documentation, MarkupContent, MarkupKind};
use std::collections::HashSet;
use std::path::Path;

fn doc(description: Option<&str>) -> Option<Documentation> {
    description.filter(|d| !d.is_empty()).map(|d| {
        Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value: d.to_string() })
    })
}

fn item(label: &str, kind: CompletionItemKind, detail: Option<String>, description: Option<&str>) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        detail,
        documentation: doc(description),
        ..CompletionItem::default()
    }
}

fn deprecated(mut i: CompletionItem, directives: &ast::DirectiveList) -> CompletionItem {
    if directives.get("deprecated").is_some() {
        i.tags = Some(vec![CompletionItemTag::DEPRECATED]);
    }
    i
}

fn keywords(words: &[&str]) -> Vec<CompletionItem> {
    words.iter().map(|w| item(w, CompletionItemKind::KEYWORD, None, None)).collect()
}

/// The snippet of a field: its required arguments to be given, the cursor in the first, and
/// braces for a type of fields over three lines at `indent`, the cursor in them when there is no
/// argument; None for the name alone, as when a bracket follows already
fn field_snippet(schema: &Schema, f: &ast::FieldDefinition, bracket_after: bool, indent: &str) -> Option<String> {
    if bracket_after {
        return None;
    }
    let required: Vec<&str> = f
        .arguments
        .iter()
        .filter(|a| a.ty.is_non_null() && a.default_value.is_none())
        .map(|a| a.name.as_str())
        .collect();
    let of_fields = matches!(
        schema.types.get(f.ty.inner_named_type().as_str()),
        Some(ExtendedType::Object(_) | ExtendedType::Interface(_) | ExtendedType::Union(_))
    );
    if required.is_empty() && !of_fields {
        return None;
    }
    let mut out = f.name.to_string();
    if !required.is_empty() {
        let args: Vec<String> =
            required.iter().enumerate().map(|(i, a)| format!("{a}: ${}", i + 1)).collect();
        out.push_str(&format!("({})", args.join(", ")));
    }
    // the braces over lines: the cursor in them a step deeper, the closing one under the field
    if of_fields {
        let step = if indent.contains('\t') { "\t" } else { "  " };
        out.push_str(&format!(" {{\n{indent}{step}$0\n{indent}}}"));
    }
    Some(out)
}

fn fields(schema: &Schema, ty: &str, bracket_after: bool, indent: &str) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let defs = match schema.types.get(ty) {
        Some(ExtendedType::Object(o)) => Some(&o.fields),
        Some(ExtendedType::Interface(i)) => Some(&i.fields),
        _ => None,
    };
    for f in defs.into_iter().flat_map(|d| d.values()) {
        let mut i = item(&f.name, CompletionItemKind::FIELD, Some(f.ty.to_string()), f.description.as_deref());
        if let Some(snippet) = field_snippet(schema, f, bracket_after, indent) {
            i.insert_text = Some(snippet);
            i.insert_text_format = Some(lsp_types::InsertTextFormat::SNIPPET);
        }
        out.push(deprecated(i, &f.directives));
    }
    out.push(item("__typename", CompletionItemKind::FIELD, Some("String!".to_string()), None));
    out
}

/// The names given already in a node of arguments or of an object value
fn given(container: &SyntaxNode, entry: apollo_parser::SyntaxKind) -> HashSet<String> {
    container.children().filter(|c| c.kind() == entry).filter_map(|c| cst::name_of(&c)).collect()
}

fn arguments(schema: &Schema, args: &SyntaxNode) -> Vec<CompletionItem> {
    let done = given(args, K::ARGUMENT);
    cst::argument_definitions(schema, args)
        .into_iter()
        .flatten()
        .filter(|a| !done.contains(a.name.as_str()))
        .map(|a| {
            let i = item(&a.name, CompletionItemKind::PROPERTY, Some(a.ty.to_string()), a.description.as_deref());
            deprecated(i, &a.directives)
        })
        .collect()
}

fn input_fields(schema: &Schema, object: &SyntaxNode) -> Vec<CompletionItem> {
    let Some(ty) = cst::expected_type(schema, object) else { return vec![] };
    let Some(input) = schema.get_input_object(ty.inner_named_type()) else { return vec![] };
    let done = given(object, K::OBJECT_FIELD);
    input
        .fields
        .values()
        .filter(|f| !done.contains(f.name.as_str()))
        .map(|f| item(&f.name, CompletionItemKind::PROPERTY, Some(f.ty.to_string()), f.description.as_deref()))
        .collect()
}

/// The variables of the operation a node is in: name and type
fn variables_of(node: &SyntaxNode) -> Vec<(String, String)> {
    let Some(op) = cst::definition_of(node) else { return vec![] };
    let Some(defs) = op.children().find(|c| c.kind() == K::VARIABLE_DEFINITIONS) else { return vec![] };
    defs.children()
        .filter(|d| d.kind() == K::VARIABLE_DEFINITION)
        .filter_map(|d| {
            let var = d.children().find(|c| c.kind() == K::VARIABLE)?;
            let name = cst::name_of(&var)?;
            let ty = cst::written_type(&d).map(|t| t.to_string()).unwrap_or_default();
            Some((name, ty))
        })
        .collect()
}

fn variables(node: &SyntaxNode, dollar: bool) -> Vec<CompletionItem> {
    variables_of(node)
        .into_iter()
        .map(|(name, ty)| {
            let label = if dollar { name.clone() } else { format!("${name}") };
            item(&label, CompletionItemKind::VARIABLE, Some(ty), None)
        })
        .collect()
}

fn values(schema: &Schema, ty: Option<&ast::Type>, node: &SyntaxNode) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    if let Some(ty) = ty {
        let named = ty.inner_named_type();
        match schema.types.get(named.as_str()) {
            Some(ExtendedType::Enum(e)) => {
                for v in e.values.values() {
                    let i = item(&v.value, CompletionItemKind::ENUM_MEMBER, Some(named.to_string()), v.description.as_deref());
                    out.push(deprecated(i, &v.directives));
                }
            }
            Some(ExtendedType::Scalar(s)) if s.name == "Boolean" => {
                out.extend(keywords(&["true", "false"]).into_iter().map(|mut i| {
                    i.kind = Some(CompletionItemKind::VALUE);
                    i
                }));
            }
            _ => {}
        }
        if !ty.is_non_null() {
            let mut null = item("null", CompletionItemKind::VALUE, None, None);
            null.sort_text = Some("~null".to_string());
            out.push(null);
        }
    }
    out.extend(variables(node, false));
    out
}

/// The fragments of the file and of the files beside it that may be spread in a set of type
/// `parent`, then `on`
fn spreads(ws: &Workspace, schema: &Schema, path: &Path, root: &SyntaxNode, parent: Option<&str>) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |name: &str, on: &str| {
        if parent.is_none_or(|p| cst::applies(schema, on, p)) && seen.insert(name.to_string()) {
            out.push(item(name, CompletionItemKind::REFERENCE, Some(format!("on {on}")), None));
        }
    };
    for f in root.descendants().filter(|n| n.kind() == K::FRAGMENT_DEFINITION) {
        let name = f.children().find(|c| c.kind() == K::FRAGMENT_NAME).and_then(|n| cst::name_of(&n));
        let on = f
            .children()
            .find(|c| c.kind() == K::TYPE_CONDITION)
            .and_then(|tc| tc.children().find(|c| c.kind() == K::NAMED_TYPE))
            .and_then(|n| cst::name_of(&n));
        if let (Some(name), Some(on)) = (name, on) {
            add(&name, &on);
        }
    }
    for (_, d) in ws.fragments_except(path) {
        if let Some(f) = d.as_fragment_definition() {
            add(&f.name, &f.type_condition);
        }
    }
    out.push(item("on", CompletionItemKind::KEYWORD, None, None));
    out
}

/// The types a fragment may be on: in a set of type `parent`, that type and those it may be
fn composite_types(schema: &Schema, parent: Option<&str>) -> Vec<CompletionItem> {
    schema
        .types
        .iter()
        .filter(|(n, t)| {
            !t.is_built_in()
                && matches!(t, ExtendedType::Object(_) | ExtendedType::Interface(_) | ExtendedType::Union(_))
                && parent.is_none_or(|p| cst::applies(schema, n, p))
        })
        .map(|(n, t)| item(n, CompletionItemKind::CLASS, None, t.description().map(|d| &**d)))
        .collect()
}

fn input_types(schema: &Schema) -> Vec<CompletionItem> {
    schema
        .types
        .iter()
        .filter(|(n, t)| {
            !n.starts_with("__")
                && matches!(t, ExtendedType::Scalar(_) | ExtendedType::Enum(_) | ExtendedType::InputObject(_))
        })
        .map(|(n, t)| item(n, CompletionItemKind::CLASS, None, t.description().map(|d| &**d)))
        .collect()
}

fn directives(schema: &Schema) -> Vec<CompletionItem> {
    use ast::DirectiveLocation as L;
    schema
        .directive_definitions
        .values()
        .filter(|d| {
            d.locations.iter().any(|l| {
                matches!(
                    l,
                    L::Query | L::Mutation | L::Subscription | L::Field | L::FragmentDefinition
                        | L::FragmentSpread | L::InlineFragment | L::VariableDefinition
                )
            })
        })
        .map(|d| item(&d.name, CompletionItemKind::FUNCTION, None, d.description.as_deref()))
        .collect()
}

/// The set of a selection set around a token, open where the cursor is
fn set_around(t: &SyntaxToken, offset: usize) -> Option<SyntaxNode> {
    cst::container(t, offset).filter(|c| c.kind() == K::SELECTION_SET)
}

/// What may be written at a byte offset of the file at `path`
pub fn at(ws: &Workspace, path: &Path, text: &str, offset: usize) -> Vec<CompletionItem> {
    let root = cst::tree(text);
    // in the block of variables of an operation, as bluerig keeps it: its JSON
    if let Some(block) = crate::operation::variables_block(text, offset) {
        return crate::operation::variables(ws, text, block.operation, &block.json, block.json_offset);
    }
    // in a string or a comment: nothing
    if let Some(left) = cst::token_left(&root, offset) {
        let (start, end) = (usize::from(left.text_range().start()), usize::from(left.text_range().end()));
        let inside = start < offset && (offset < end || left.kind() == K::COMMENT);
        if (left.kind() == K::STRING || left.kind() == K::COMMENT) && inside {
            return vec![];
        }
    }
    let place = cst::place(&root, text, offset);
    let Some(before) = place.before else {
        return keywords(&["query", "mutation", "subscription", "fragment"]);
    };
    let Some(schema) = ws.schema.as_ref().map(|s| &**s) else {
        return match cst::container(&before, offset) {
            None => keywords(&["query", "mutation", "subscription", "fragment"]),
            Some(_) => vec![],
        };
    };
    let parent = before.parent();
    match before.kind() {
        K::SPREAD => {
            let set = set_around(&before, offset);
            let ty = set.as_ref().and_then(|s| cst::selection_type(schema, s));
            return spreads(ws, schema, path, &root, ty.as_deref());
        }
        K::on_KW => {
            let in_inline = parent.as_ref().and_then(|p| p.parent()).is_some_and(|p| p.kind() == K::INLINE_FRAGMENT);
            let ty = if in_inline {
                set_around(&before, offset).and_then(|s| cst::selection_type(schema, &s))
            } else {
                None
            };
            return composite_types(schema, ty.as_deref());
        }
        K::AT => return directives(schema),
        K::DOLLAR => {
            // in the definitions: those used and not defined
            if parent.as_ref().and_then(|p| p.parent()).is_some_and(|p| p.kind() == K::VARIABLE_DEFINITION) {
                return cst::definition_of(&before.parent().unwrap())
                    .map(|op| {
                        let mut out = crate::newvar::definitions(schema, &op, true);
                        out.extend(crate::newvar::for_arguments(schema, text, &op, true));
                        out
                    })
                    .unwrap_or_default();
            }
            let mut out = variables(&before.parent().unwrap_or(root.clone()), true);
            // a value: a new variable for it too
            if let Some(place) = parent.as_ref().and_then(|v| v.parent()) {
                if matches!(place.kind(), K::ARGUMENT | K::OBJECT_FIELD) {
                    if let Some(ty) = cst::expected_type(schema, &place) {
                        out.extend(crate::newvar::new_variable(schema, text, &place, &ty, true));
                    }
                }
            }
            return out;
        }
        K::COLON => match parent.as_ref().map(|p| p.kind()) {
            Some(K::ARGUMENT) | Some(K::OBJECT_FIELD) => {
                let p = parent.unwrap();
                let ty = cst::expected_type(schema, &p);
                let mut out = values(schema, ty.as_ref(), &p);
                if let Some(ty) = ty {
                    out.extend(crate::newvar::new_variable(schema, text, &p, &ty, false));
                }
                return out;
            }
            Some(K::VARIABLE_DEFINITION) => return input_types(schema),
            // an alias: the field it names
            Some(K::ALIAS) => {}
            _ => {}
        },
        K::EQ if parent.as_ref().is_some_and(|p| p.kind() == K::DEFAULT_VALUE) => {
            let p = parent.unwrap();
            return values(schema, cst::expected_type(schema, &p).as_ref(), &p);
        }
        _ => {}
    }
    match cst::container(&before, offset) {
        Some(c) if c.kind() == K::SELECTION_SET => {
            // a { or ( right after the name being typed: the name alone
            let end = place.typed.as_ref().map(|(start, t)| start + t.len()).unwrap_or(offset);
            let rest = text[end.min(text.len())..].trim_start_matches([' ', '\t']);
            let bracket_after = rest.starts_with('{') || rest.starts_with('(');
            // the indent of the line of the cursor, for the braces of a field of fields
            let bol = text[..offset.min(text.len())].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let indent: String = text[bol..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            cst::selection_type(schema, &c).map(|t| fields(schema, &t, bracket_after, &indent)).unwrap_or_default()
        }
        Some(c) if c.kind() == K::ARGUMENTS => arguments(schema, &c),
        Some(c) if c.kind() == K::OBJECT_VALUE => input_fields(schema, &c),
        Some(c) if c.kind() == K::LIST_VALUE => {
            let ty = cst::expected_type(schema, &c).map(|t| t.item_type().clone());
            values(schema, ty.as_ref(), &c)
        }
        // in the parentheses of the definitions: those used and not defined
        Some(c) if c.kind() == K::VARIABLE_DEFINITIONS => {
            cst::definition_of(&c)
                .map(|op| {
                    let mut out = crate::newvar::definitions(schema, &op, false);
                    out.extend(crate::newvar::for_arguments(schema, text, &op, false));
                    out
                })
                .unwrap_or_default()
        }
        Some(_) => vec![],
        None => keywords(&["query", "mutation", "subscription", "fragment"]),
    }
}
