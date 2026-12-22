//! Syntax facts for one buffer revision. The parse owns the buffer text
//! and can be reused for semantic queries without reparsing the file.

use syntax::ast::Span;
use syntax::cst::{self, Element, Kind, Node};
use syntax::lexer::Token;

pub struct Analysis {
    pub parsed: cst::Parse<'static>,
    pub symbols: Vec<Symbol>,
    pub folds: Vec<Span>,
}

pub struct Symbol {
    pub kind: SymbolKind,
    pub name: Span,
    pub range: Span,
    pub children: Vec<Symbol>,
}

pub enum SymbolKind {
    Function,
    Struct,
    Field,
    Environment,
    Binding,
    Dimension,
    Variable,
}

impl Analysis {
    pub fn new(text: String) -> Self {
        let parsed = cst::parse(text);
        let tree = parsed
            .output
            .as_ref()
            .expect("the CST retains even invalid input");
        Self {
            symbols: outline(tree.root()),
            folds: tree.postorder().filter_map(fold_interior).collect(),
            parsed,
        }
    }

    pub fn tree(&self) -> &cst::Tree<'_> {
        self.parsed.output.as_ref().unwrap()
    }

    pub fn selection_ranges(&self, offset: usize) -> Vec<Span> {
        // A token followed by its ancestors in postorder is already a path
        // from the smallest selection outwards. Several nodes can share a span.
        let tree = self.tree();
        let file = tree.root().span();
        let mut ranges: Vec<_> = tree
            .tokens()
            .filter(|token| token.kind() != Token::Whitespace)
            .map(|token| token.span())
            .chain(tree.postorder().map(Node::span))
            .filter(|span| {
                !span.is_empty()
                    && (span.contains(&offset) || (offset == file.end && span.end == offset))
            })
            .collect();
        ranges.push(file);
        ranges.dedup();
        ranges
    }
}

fn outline(root: Node<'_>) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    for stmt in root
        .children()
        .filter(|node| node.kind() == Kind::Statement)
    {
        // Leading attributes belong to the statement, before its declaration.
        let Some(decl) = stmt.children().next_back() else {
            continue;
        };
        if decl.kind() == Kind::Dimensions {
            symbols.extend(decl.children().filter_map(symbol));
        } else if let Some(mut item) = symbol(decl) {
            item.range = stmt.span();
            symbols.push(item);
        }
    }
    symbols
}

fn symbol(node: Node<'_>) -> Option<Symbol> {
    let kind = match node.kind() {
        Kind::Function => SymbolKind::Function,
        Kind::Struct => SymbolKind::Struct,
        Kind::Field => SymbolKind::Field,
        Kind::Environment => SymbolKind::Environment,
        Kind::Binding => SymbolKind::Binding,
        Kind::Dimension => SymbolKind::Dimension,
        Kind::Let => SymbolKind::Variable,
        _ => return None,
    };
    let header = if node.kind() == Kind::Function {
        node.children()
            .find(|child| child.kind() == Kind::Prototype)?
    } else {
        node
    };
    // A missing declaration name must not borrow a name from its initializer.
    let name = header
        .children()
        .next()
        .filter(|n| n.kind() == Kind::Name)?;
    let children = node
        .children()
        .filter(|n| matches!(n.kind(), Kind::Fields | Kind::Members))
        .flat_map(|n| n.children())
        .filter_map(symbol)
        .collect();
    Some(Symbol {
        kind,
        name: name.span(),
        range: node.span(),
        children,
    })
}

fn fold_interior(node: Node<'_>) -> Option<Span> {
    let mut elements = node.elements();
    let Element::Token(open) = elements.next()? else {
        return None;
    };
    if node.kind() == Kind::WhereClause {
        return Some(open.span().end..node.span().end);
    }
    // Both delimiters must be direct children. An incomplete outer block
    // must never consume the closing brace of a nested block.
    let close = match open.kind() {
        Token::LBrace => Token::RBrace,
        Token::LBracket => Token::RBracket,
        Token::LParen => Token::RParen,
        _ => return None,
    };
    let Element::Token(last) = elements.last()? else {
        return None;
    };
    (last.kind() == close).then(|| open.span().end..last.span().start)
}
