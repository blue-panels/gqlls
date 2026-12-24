//! What a place in a query is, by the syntax tree of apollo-parser, which is made of any text, a
//! query being typed too: the token before the cursor, the brackets the cursor is in, and the
//! types of the schema they come to.

use apollo_compiler::Schema;
use apollo_compiler::ast;
use apollo_compiler::schema::ExtendedType;
pub use apollo_parser::SyntaxKind as K;
use apollo_parser::{SyntaxKind, SyntaxNode, SyntaxToken};
use rowan::TextSize;

pub fn tree(text: &str) -> SyntaxNode {
    use apollo_parser::cst::CstNode;
    apollo_parser::Parser::new(text).parse().document().syntax().clone()
}

fn reads(text: &str) -> bool {
    apollo_parser::Parser::new(text).parse().errors().len() == 0
}

/// The tree of the text for the definition at `offset`: another that does not read is left out,
/// as it would take this one in.  Every place is that of the text
pub fn tree_at(text: &str, offset: usize) -> SyntaxNode {
    if reads(text) {
        return tree(text);
    }
    let pieces = crate::chunks::of(text);
    // the blanks after a definition are still of it: it is being written there
    let here = pieces.iter().rposition(|r| r.start <= offset);
    let broken: Vec<_> =
        pieces.into_iter().enumerate().filter(|(i, r)| Some(*i) != here && !reads(&text[r.clone()])).map(|(_, r)| r).collect();
    tree(&crate::chunks::without(text, &broken))
}

/// The trees of the definitions of a text, one of them all when it reads; each with where it starts
pub fn trees(text: &str) -> Vec<(usize, SyntaxNode)> {
    if reads(text) {
        return vec![(0, tree(text))];
    }
    crate::chunks::of(text).into_iter().map(|r| (r.start, tree(&text[r]))).collect()
}

/// Whether the text of a node reads by itself
pub fn complete(node: &SyntaxNode) -> bool {
    reads(&node.text().to_string())
}

fn is_trivia(k: SyntaxKind) -> bool {
    matches!(k, K::WHITESPACE | K::COMMENT)
}

/// A token whose text is a name, keyword or not: `type` is a name of a field as well
pub fn is_name(t: &SyntaxToken) -> bool {
    let s = t.text();
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// The token the cursor is in or right after, if any
pub fn token_left(root: &SyntaxNode, offset: usize) -> Option<SyntaxToken> {
    let at = TextSize::from(offset as u32);
    if at > root.text_range().end() {
        return root.last_token();
    }
    root.token_at_offset(at).left_biased()
}

pub fn prev_significant(t: &SyntaxToken) -> Option<SyntaxToken> {
    let mut p = t.prev_token();
    while let Some(x) = &p {
        if !is_trivia(x.kind()) {
            break;
        }
        p = x.prev_token();
    }
    p
}

/// The name being typed at the cursor, its start and the text before the cursor, and the token
/// before it, what tells where it is; the token before the cursor when no name is being typed
pub struct Place {
    pub typed: Option<(usize, String)>,
    pub before: Option<SyntaxToken>,
}

pub fn place(root: &SyntaxNode, text: &str, offset: usize) -> Place {
    let Some(left) = token_left(root, offset) else { return Place { typed: None, before: None } };
    let range = left.text_range();
    let (start, end) = (usize::from(range.start()), usize::from(range.end()));
    // inside a name, or right after it
    if is_name(&left) && start < offset && offset <= end {
        let typed = text[start..offset].to_string();
        return Place { typed: Some((start, typed)), before: prev_significant(&left) };
    }
    // in a string or a comment: nothing there
    let before = if is_trivia(left.kind()) { prev_significant(&left) } else { Some(left) };
    Place { typed: None, before }
}

/// The closing bracket of a node of brackets, when it has one
fn closing(n: &SyntaxNode) -> Option<SyntaxToken> {
    let want = match n.kind() {
        K::SELECTION_SET | K::OBJECT_VALUE => K::R_CURLY,
        K::ARGUMENTS | K::VARIABLE_DEFINITIONS => K::R_PAREN,
        K::LIST_VALUE => K::R_BRACK,
        _ => return None,
    };
    n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == want)
}

/// The innermost node of brackets around the token that is still open where the cursor is
pub fn container(t: &SyntaxToken, offset: usize) -> Option<SyntaxNode> {
    t.parent_ancestors().find(|n| {
        matches!(
            n.kind(),
            K::SELECTION_SET | K::ARGUMENTS | K::OBJECT_VALUE | K::LIST_VALUE | K::VARIABLE_DEFINITIONS
        ) && closing(n).is_none_or(|c| usize::from(c.text_range().start()) >= offset)
    })
}

/// The text of the first NAME child of a node
pub fn name_of(n: &SyntaxNode) -> Option<String> {
    n.children().find(|c| c.kind() == K::NAME).map(|c| c.text().to_string())
}

fn child(n: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxNode> {
    n.children().find(|c| c.kind() == kind)
}

/// The name of the type of a type condition, `on T`
fn condition_of(n: &SyntaxNode) -> Option<String> {
    let tc = child(n, K::TYPE_CONDITION)?;
    let named = child(&tc, K::NAMED_TYPE)?;
    name_of(&named)
}

/// The type a selection set selects from
pub fn selection_type(schema: &Schema, set: &SyntaxNode) -> Option<String> {
    let parent = set.parent()?;
    match parent.kind() {
        K::OPERATION_DEFINITION => {
            let op = match child(&parent, K::OPERATION_TYPE).map(|t| t.text().to_string()).as_deref() {
                Some("mutation") => ast::OperationType::Mutation,
                Some("subscription") => ast::OperationType::Subscription,
                _ => ast::OperationType::Query,
            };
            schema.root_operation(op).map(|n| n.to_string())
        }
        K::FRAGMENT_DEFINITION => condition_of(&parent),
        K::INLINE_FRAGMENT => condition_of(&parent).or_else(|| {
            let outer = parent.ancestors().skip(1).find(|a| a.kind() == K::SELECTION_SET)?;
            selection_type(schema, &outer)
        }),
        K::FIELD => {
            let field = field_definition(schema, &parent)?;
            Some(field.ty.inner_named_type().to_string())
        }
        _ => None,
    }
}

/// The definition of the field of a FIELD node, by the type it is selected from
pub fn field_definition<'s>(schema: &'s Schema, field: &SyntaxNode) -> Option<&'s ast::FieldDefinition> {
    let outer = field.ancestors().skip(1).find(|a| a.kind() == K::SELECTION_SET)?;
    let ty = selection_type(schema, &outer)?;
    let name = name_of(field)?;
    schema.type_field(&ty, &name).ok().map(|c| &***c)
}

/// The definitions of the arguments of an ARGUMENTS node: of its field or its directive
pub fn argument_definitions<'s>(
    schema: &'s Schema,
    args: &SyntaxNode,
) -> Option<&'s [apollo_compiler::Node<ast::InputValueDefinition>]> {
    let owner = args.parent()?;
    match owner.kind() {
        K::FIELD => field_definition(schema, &owner).map(|f| f.arguments.as_slice()),
        K::DIRECTIVE => {
            let name = name_of(&owner)?;
            schema.directive_definitions.get(name.as_str()).map(|d| d.arguments.as_slice())
        }
        _ => None,
    }
}

/// The type of a variable definition, as written
pub fn written_type(def: &SyntaxNode) -> Option<ast::Type> {
    let ty = def.children().find(|c| matches!(c.kind(), K::NAMED_TYPE | K::LIST_TYPE | K::NON_NULL_TYPE | K::TYPE))?;
    apollo_compiler::parser::Parser::new().parse_type(ty.text().to_string(), "type").ok()
}

/// The type a value at a node is to be of: the node an ARGUMENT, OBJECT_FIELD, LIST_VALUE or
/// DEFAULT_VALUE, or a value in one of them
pub fn expected_type(schema: &Schema, node: &SyntaxNode) -> Option<ast::Type> {
    match node.kind() {
        K::ARGUMENT => {
            let args = node.parent()?;
            let name = name_of(node)?;
            argument_definitions(schema, &args)?.iter().find(|a| a.name.as_str() == name).map(|a| (*a.ty).clone())
        }
        K::OBJECT_FIELD => {
            let object = node.parent()?;
            let ty = expected_type(schema, &object)?;
            let input = schema.get_input_object(ty.inner_named_type())?;
            let name = name_of(node)?;
            input.fields.get(name.as_str()).map(|f| (*f.ty).clone())
        }
        K::DEFAULT_VALUE => written_type(&node.parent()?),
        // a value: the type its place wants; an item of a list, that of the items
        K::OBJECT_VALUE | K::LIST_VALUE | K::VALUE | K::ENUM_VALUE => {
            let parent = node.parent()?;
            let ty = expected_type(schema, &parent)?;
            if parent.kind() == K::LIST_VALUE { Some(ty.item_type().clone()) } else { Some(ty) }
        }
        _ => None,
    }
}

/// The operation or fragment a node is in
pub fn definition_of(node: &SyntaxNode) -> Option<SyntaxNode> {
    node.ancestors().find(|a| matches!(a.kind(), K::OPERATION_DEFINITION | K::FRAGMENT_DEFINITION))
}

/// Whether a fragment on `condition` may be spread where `parent` is selected
pub fn applies(schema: &Schema, condition: &str, parent: &str) -> bool {
    condition == parent
        || schema.is_subtype(condition, parent)
        || schema.is_subtype(parent, condition)
        || match (schema.types.get(condition), schema.types.get(parent)) {
            // two abstract types with an object in common
            (Some(a), Some(b)) if !matches!(a, ExtendedType::Object(_)) && !matches!(b, ExtendedType::Object(_)) => {
                schema.types.iter().any(|(n, t)| {
                    matches!(t, ExtendedType::Object(_)) && schema.is_subtype(condition, n) && schema.is_subtype(parent, n)
                })
            }
            _ => false,
        }
}
