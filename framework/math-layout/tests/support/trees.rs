//! Formulas as presentation trees of an editing structure, with the number of
//! items of each of its blocks, so that a test knows every cursor position
//! without asking the engine.
//!
//! Sums and products stand in one block, in brackets where a line of text
//! would need them. A quotient is a fraction and a power a superscript, both
//! templates, and each of their slots is a block of its own.

use kosmo_math_model::presentation::{Node, NodeKind, Operator, Symbol, Table};
use kosmo_math_model::{Fragment, HoleKind, NodeId, Origin};

/// What stands in a block or in a part of one.
#[derive(Clone, Debug)]
pub enum Expr {
    /// The number 1.
    One,
    /// The name x.
    X,
    /// A number or a name of several characters.
    Token(&'static str),
    /// A minus sign before its operand.
    Negate(Box<Expr>),
    /// An operation of two operands.
    Binary(Binary, Box<Expr>, Box<Expr>),
    /// A square root.
    Root(Box<Expr>),
    /// A root of the first with the second as its degree.
    RootOf(Box<Expr>, Box<Expr>),
    /// The absolute value.
    Absolute(Box<Expr>),
    /// A piecewise value: a value, its condition and the value otherwise.
    Cases(Box<[Expr; 3]>),
    /// One after the other, in the row of the block.
    Line(Vec<Expr>),
    /// A sign between two operands.
    Sign(Symbol),
    /// That many typed spaces.
    Spaces(usize),
    /// A hole, which is no item.
    Missing(HoleKind),
}

/// An operation of two operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Plus,
    Minus,
    Times,
    Divide,
    Power,
}

/// A formula with what a test needs to know of it.
pub struct Written {
    /// The tree.
    pub root: Node,
    /// The blocks with the number of items in each. The first is that of the
    /// whole formula.
    pub blocks: Vec<(NodeId, usize)>,
    /// The templates with the items that select each: itself, after the base
    /// of a superscript.
    pub templates: Vec<(NodeId, Fragment)>,
}

/// Every formula with up to `levels` levels: the two leaves alone, and then
/// each operation over all formulas with one level less.
pub fn up_to(levels: usize) -> Vec<Expr> {
    formulas(levels, false)
}

/// Those of [`up_to`] with the roots, the absolute value and the piecewise value
/// with the condition x > 1 among the operations.
#[allow(dead_code, reason = "not every test with this module uses it")]
pub fn up_to_with_functions(levels: usize) -> Vec<Expr> {
    formulas(levels, true)
}

fn formulas(levels: usize, with_functions: bool) -> Vec<Expr> {
    let leaves = [Expr::One, Expr::X];
    let mut all = leaves.to_vec();
    for _ in 1..levels {
        let mut next = leaves.to_vec();
        next.extend(all.iter().map(|inside| negate(inside.clone())));
        for operation in [
            Binary::Plus,
            Binary::Minus,
            Binary::Times,
            Binary::Divide,
            Binary::Power,
        ] {
            for left in &all {
                next.extend(all.iter().map(|right| binary(operation, left, right)));
            }
        }
        if with_functions {
            let one = |inside: &Expr| Box::new(inside.clone());
            next.extend(all.iter().map(|inside| Expr::Root(one(inside))));
            next.extend(all.iter().map(|inside| Expr::Absolute(one(inside))));
            for left in &all {
                next.extend(all.iter().map(|right| Expr::RootOf(one(left), one(right))));
                next.extend(all.iter().map(|right| {
                    let condition = vec![Expr::X, Expr::Sign(Symbol::Greater), Expr::One];
                    let parts = [left.clone(), Expr::Line(condition), right.clone()];
                    Expr::Cases(Box::new(parts))
                }));
            }
        }
        all = next;
    }
    all
}

pub fn negate(inside: Expr) -> Expr {
    Expr::Negate(Box::new(inside))
}

pub fn binary(operation: Binary, left: &Expr, right: &Expr) -> Expr {
    Expr::Binary(operation, Box::new(left.clone()), Box::new(right.clone()))
}

/// `expr` in the block 0.
pub fn write(expr: &Expr) -> Written {
    let mut writer = Writer {
        next: 0,
        blocks: Vec::new(),
        templates: Vec::new(),
    };
    let root = writer.slot(expr);
    Written {
        root,
        blocks: writer.blocks,
        templates: writer.templates,
    }
}

struct Writer {
    /// The identity of the next block or template.
    next: u64,
    blocks: Vec<(NodeId, usize)>,
    templates: Vec<(NodeId, Fragment)>,
}

/// A block, with the number of items that it has so far.
struct Block {
    id: NodeId,
    items: usize,
}

impl Block {
    /// The items from `start` on.
    fn since(&self, start: usize) -> Fragment {
        match Fragment::new(self.id, start..self.items) {
            Some(items) => items,
            None => unreachable!("a block only grows"),
        }
    }

    /// The next `count` items.
    fn take(&mut self, count: usize) -> Origin {
        let start = self.items;
        self.items += count;
        Origin::Fragment(self.since(start))
    }
}

/// The node of `kind` that shows `origin`.
fn node(kind: NodeKind, origin: Origin) -> Node {
    match Node::new(kind, origin) {
        Ok(node) => node,
        Err(error) => unreachable!("{error}"),
    }
}

impl Writer {
    fn identity(&mut self) -> NodeId {
        self.next += 1;
        NodeId::new(self.next - 1)
    }

    /// A new block with `expr`. What a single node with items shows is that
    /// node, and everything else is a row.
    fn slot(&mut self, expr: &Expr) -> Node {
        let id = self.identity();
        let place = self.blocks.len();
        self.blocks.push((id, 0));
        let mut block = Block { id, items: 0 };
        let written = self.write(expr, &mut block);
        self.blocks[place].1 = block.items;
        match written.origin() {
            Origin::Template(_) => node(
                NodeKind::Row(vec![written]),
                Origin::Fragment(block.since(0)),
            ),
            _ => written,
        }
    }

    /// `expr` after what `block` has.
    fn write(&mut self, expr: &Expr, block: &mut Block) -> Node {
        let start = block.items;
        let nodes = match expr {
            Expr::One => return node(NodeKind::Number("1".into()), block.take(1)),
            Expr::X => return node(NodeKind::Identifier("x".into()), block.take(1)),
            Expr::Token(text) => {
                let kind = if text.starts_with(|c: char| c.is_ascii_digit()) {
                    NodeKind::Number((*text).into())
                } else {
                    NodeKind::Identifier((*text).into())
                };
                return node(kind, block.take(text.len()));
            }
            Expr::Sign(symbol) => {
                return node(NodeKind::Operator(Operator::infix(*symbol)), block.take(1));
            }
            Expr::Spaces(count) => {
                return node(NodeKind::Text(" ".repeat(*count)), block.take(*count));
            }
            Expr::Missing(kind) => return node(NodeKind::Hole(*kind), block.take(0)),
            Expr::Root(inside) => {
                let template = self.template(block, start);
                return node(NodeKind::SquareRoot(self.slot(inside)), template);
            }
            Expr::RootOf(radicand, degree) => {
                let template = self.template(block, start);
                let kind = NodeKind::NthRoot {
                    radicand: self.slot(radicand),
                    degree: self.slot(degree),
                };
                return node(kind, template);
            }
            Expr::Cases(parts) => {
                let template = self.template(block, start);
                let [value, condition, other] = parts.each_ref().map(|part| self.slot(part));
                let word = node(NodeKind::Text("otherwise".into()), Origin::Frame);
                let table = match Table::new(2, vec![value, condition, other, word]) {
                    Some(table) => node(NodeKind::Table(table), Origin::Frame),
                    None => unreachable!("four cells fill two rows"),
                };
                let brace = NodeKind::Operator(Operator::opening(Symbol::LeftBrace));
                let nodes = vec![node(brace, Origin::Frame), table];
                return node(NodeKind::Row(nodes), template);
            }
            Expr::Absolute(inside) => {
                let template = self.template(block, start);
                let bar = |sign| node(NodeKind::Operator(sign), Origin::Frame);
                let nodes = vec![
                    bar(Operator::opening(Symbol::Bar)),
                    self.slot(inside),
                    bar(Operator::closing(Symbol::Bar)),
                ];
                return node(NodeKind::Row(nodes), template);
            }
            Expr::Binary(Binary::Divide, left, right) => {
                let template = self.template(block, start);
                let kind = NodeKind::Fraction {
                    numerator: self.slot(left),
                    denominator: self.slot(right),
                };
                return node(kind, template);
            }
            Expr::Binary(Binary::Power, left, right) => {
                let base = self.base(left, block);
                let template = self.template(block, start);
                let exponent = self.slot(right);
                return node(NodeKind::Superscript { base, exponent }, template);
            }
            Expr::Negate(inside) => {
                let sign = NodeKind::Operator(Operator::prefix(Symbol::Minus));
                let sign = node(sign, block.take(1));
                let is_low = is_sum(inside);
                vec![sign, self.operand(inside, is_low, block)]
            }
            Expr::Binary(operation, left, right) => {
                let (symbol, left_is_low) = match operation {
                    Binary::Plus => (Symbol::Plus, false),
                    Binary::Minus => (Symbol::Minus, false),
                    _ => (Symbol::Times, is_sum(left)),
                };
                let right_is_low = is_sum(right) || symbol == Symbol::Times && is_product(right);
                vec![
                    self.operand(left, left_is_low, block),
                    node(NodeKind::Operator(Operator::infix(symbol)), block.take(1)),
                    self.operand(right, right_is_low, block),
                ]
            }
            Expr::Line(parts) => parts.iter().map(|part| self.write(part, block)).collect(),
        };
        node(NodeKind::Row(nodes), Origin::Fragment(block.since(start)))
    }

    /// The next item of `block` as a new template, which the items from
    /// `start` on select.
    fn template(&mut self, block: &mut Block, start: usize) -> Origin {
        block.items += 1;
        let id = self.identity();
        self.templates.push((id, block.since(start)));
        Origin::Template(id)
    }

    /// An operand, in brackets that are typed when `is_low`.
    fn operand(&mut self, expr: &Expr, is_low: bool, block: &mut Block) -> Node {
        if !is_low {
            return self.write(expr, block);
        }
        let start = block.items;
        let left = NodeKind::Operator(Operator::opening(Symbol::LeftBracket));
        let left = node(left, block.take(1));
        let inside = self.write(expr, block);
        let right = NodeKind::Operator(Operator::closing(Symbol::RightBracket));
        let right = node(right, block.take(1));
        let origin = Origin::Fragment(block.since(start));
        node(NodeKind::Row(vec![left, inside, right]), origin)
    }

    /// The base of a superscript. A fraction, a piecewise value and another
    /// superscript are in brackets that only show where the base ends and are no
    /// items.
    fn base(&mut self, expr: &Expr, block: &mut Block) -> Node {
        if !matches!(
            expr,
            Expr::Cases(_) | Expr::Binary(Binary::Divide | Binary::Power, ..)
        ) {
            let is_low = is_sum(expr) || is_product(expr);
            return self.operand(expr, is_low, block);
        }
        let start = block.items;
        let bracket = |sign| node(NodeKind::Operator(sign), Origin::Frame);
        let nodes = vec![
            bracket(Operator::opening(Symbol::LeftBracket)),
            self.write(expr, block),
            bracket(Operator::closing(Symbol::RightBracket)),
        ];
        node(NodeKind::Row(nodes), Origin::Fragment(block.since(start)))
    }
}

/// Whether `expr` binds less than a product, so that a line of text has it in
/// brackets where it is an operand of one.
fn is_sum(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Negate(_) | Expr::Binary(Binary::Plus | Binary::Minus, ..)
    )
}

fn is_product(expr: &Expr) -> bool {
    matches!(expr, Expr::Binary(Binary::Times, ..))
}
