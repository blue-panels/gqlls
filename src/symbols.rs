//! The outline of a file: its operations and fragments with what they select, the types of a
//! schema with their fields.
//!
//! A text that does not read gives those of its definitions one by one, as many as they are.

use crate::cst;
use crate::text::LineIndex;
use apollo_parser::{SyntaxKind as K, SyntaxNode};
use lsp_types::{DocumentSymbol, Range, SymbolKind};

struct Outline<'a> {
    index: LineIndex<'a>,
    /// Where the tree starts in the text
    base: usize,
}

impl Outline<'_> {
    /// The place of a node, the blanks around it not of it
    fn range(&self, n: &SyntaxNode) -> Range {
        let text = n.text().to_string();
        let start = self.base + usize::from(n.text_range().start());
        let from = start + (text.len() - text.trim_start().len());
        let to = (start + text.trim_end().len()).max(from);
        Range::new(self.index.position(from), self.index.position(to))
    }

    fn symbol(
        &self,
        n: &SyntaxNode,
        name: String,
        detail: Option<String>,
        kind: SymbolKind,
        children: Vec<DocumentSymbol>,
    ) -> DocumentSymbol {
        let range = self.range(n);
        let named = n.children().find(|c| matches!(c.kind(), K::ALIAS | K::NAME | K::FRAGMENT_NAME | K::ENUM_VALUE));
        #[allow(deprecated)] // the field is to be given all the same
        DocumentSymbol {
            name,
            detail,
            kind,
            tags: None,
            deprecated: None,
            range,
            selection_range: named.map(|c| self.range(&c)).unwrap_or(range),
            children: (!children.is_empty()).then_some(children),
        }
    }

    fn selections(&self, n: &SyntaxNode) -> Vec<DocumentSymbol> {
        let Some(set) = n.children().find(|c| c.kind() == K::SELECTION_SET) else { return vec![] };
        set.children()
            .filter_map(|c| match c.kind() {
                K::FIELD => {
                    let field = cst::name_of(&c)?;
                    let alias = c.children().find(|a| a.kind() == K::ALIAS).and_then(|a| cst::name_of(&a));
                    let (name, detail) = match alias {
                        Some(alias) => (alias, Some(field)),
                        None => (field, None),
                    };
                    Some(self.symbol(&c, name, detail, SymbolKind::FIELD, self.selections(&c)))
                }
                K::FRAGMENT_SPREAD => {
                    let name = c.children().find(|f| f.kind() == K::FRAGMENT_NAME).and_then(|f| cst::name_of(&f))?;
                    Some(self.symbol(&c, format!("...{name}"), None, SymbolKind::CONSTANT, vec![]))
                }
                K::INLINE_FRAGMENT => {
                    let on = condition(&c).map(|t| format!(" on {t}")).unwrap_or_default();
                    Some(self.symbol(&c, format!("...{on}"), None, SymbolKind::STRUCT, self.selections(&c)))
                }
                _ => None,
            })
            .collect()
    }

    /// The fields or the values of a type of a schema
    fn members(&self, n: &SyntaxNode) -> Vec<DocumentSymbol> {
        n.children()
            .filter(|c| matches!(c.kind(), K::FIELDS_DEFINITION | K::INPUT_FIELDS_DEFINITION | K::ENUM_VALUES_DEFINITION))
            .flat_map(|c| c.children().collect::<Vec<_>>())
            .filter_map(|m| match m.kind() {
                K::FIELD_DEFINITION | K::INPUT_VALUE_DEFINITION => {
                    let ty = cst::written_type(&m).map(|t| t.to_string());
                    Some(self.symbol(&m, cst::name_of(&m)?, ty, SymbolKind::FIELD, vec![]))
                }
                K::ENUM_VALUE_DEFINITION => {
                    let v = m.children().find(|c| c.kind() == K::ENUM_VALUE)?;
                    Some(self.symbol(&m, v.text().to_string().trim().to_string(), None, SymbolKind::ENUM_MEMBER, vec![]))
                }
                _ => None,
            })
            .collect()
    }

    fn definition(&self, n: &SyntaxNode) -> Option<DocumentSymbol> {
        let kind = match n.kind() {
            K::OPERATION_DEFINITION => {
                let ty = n.children().find(|c| c.kind() == K::OPERATION_TYPE);
                let ty = ty.map(|t| t.text().to_string().trim().to_string()).unwrap_or_else(|| "query".to_string());
                let name = cst::name_of(n).unwrap_or_else(|| "(anonymous)".to_string());
                return Some(self.symbol(n, name, Some(ty), SymbolKind::FUNCTION, self.selections(n)));
            }
            K::FRAGMENT_DEFINITION => {
                let name = n.children().find(|f| f.kind() == K::FRAGMENT_NAME).and_then(|f| cst::name_of(&f))?;
                let detail = condition(n).map(|t| format!("fragment on {t}"));
                return Some(self.symbol(n, name, detail, SymbolKind::STRUCT, self.selections(n)));
            }
            K::OBJECT_TYPE_DEFINITION | K::OBJECT_TYPE_EXTENSION => SymbolKind::CLASS,
            K::INTERFACE_TYPE_DEFINITION | K::INTERFACE_TYPE_EXTENSION => SymbolKind::INTERFACE,
            K::INPUT_OBJECT_TYPE_DEFINITION | K::INPUT_OBJECT_TYPE_EXTENSION => SymbolKind::STRUCT,
            K::ENUM_TYPE_DEFINITION | K::ENUM_TYPE_EXTENSION => SymbolKind::ENUM,
            K::UNION_TYPE_DEFINITION | K::UNION_TYPE_EXTENSION => SymbolKind::CLASS,
            K::SCALAR_TYPE_DEFINITION | K::SCALAR_TYPE_EXTENSION => SymbolKind::TYPE_PARAMETER,
            K::DIRECTIVE_DEFINITION => SymbolKind::FUNCTION,
            _ => return None,
        };
        Some(self.symbol(n, cst::name_of(n)?, None, kind, self.members(n)))
    }
}

/// The type of a fragment, `on T`
fn condition(n: &SyntaxNode) -> Option<String> {
    let c = n.children().find(|c| c.kind() == K::TYPE_CONDITION)?;
    cst::name_of(&c.children().find(|c| c.kind() == K::NAMED_TYPE)?).map(|n| n.trim().to_string())
}

pub fn of(text: &str) -> Vec<DocumentSymbol> {
    let whole = apollo_parser::Parser::new(text).parse().errors().len() == 0;
    let pieces = if whole { std::iter::once(0..text.len()).collect() } else { crate::chunks::of(text) };
    pieces
        .into_iter()
        .flat_map(|r| {
            let o = Outline { index: LineIndex::new(text), base: r.start };
            let tree = cst::tree(&text[r]);
            tree.children().filter_map(|n| o.definition(&n)).collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(list: &[DocumentSymbol], depth: usize, out: &mut Vec<String>) {
        for s in list {
            let detail = s.detail.as_ref().map(|d| format!(" [{d}]")).unwrap_or_default();
            out.push(format!("{}{}{detail} {}", "  ".repeat(depth), s.name, s.range.start.line));
            assert!(s.range.start <= s.selection_range.start && s.selection_range.end <= s.range.end, "{s:?}");
            shown(s.children.as_deref().unwrap_or(&[]), depth + 1, out);
        }
    }

    fn outline(text: &str) -> Vec<String> {
        let mut out = vec![];
        shown(&of(text), 0, &mut out);
        out
    }

    #[test]
    fn queries() {
        let text = "query A($x: Int) {\n  all: orders { id }\n  ...F\n  ... on Query { b }\n}\n\n\
                    fragment F on Order { id }\n{ c }\n";
        assert_eq!(
            outline(text),
            ["A [query] 0", "  all [orders] 1", "    id 1", "  ...F 2", "  ... on Query 3", "    b 3",
             "F [fragment on Order] 6", "  id 6", "(anonymous) [query] 7", "  c 7"]
        );
    }

    #[test]
    fn a_brace_missing() {
        let text = "# \u{e9}\nmutation A {\n  a {\n\nsubscription B { b }\n";
        assert_eq!(outline(text), ["A [mutation] 1", "  a 2", "B [subscription] 4", "  b 4"]);
    }

    #[test]
    fn a_schema() {
        let text = "\"An order\"\ntype Order { id: ID! }\nenum E { A B }\ninput I { n: [Int!] = [1] }\nunion U = Order\n";
        assert_eq!(outline(text), ["Order 0", "  id [ID!] 1", "E 2", "  A 2", "  B 2", "I 3", "  n [[Int!]] 3", "U 4"]);
    }
}
