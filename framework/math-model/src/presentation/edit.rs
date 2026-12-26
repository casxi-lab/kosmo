//! Making the presentation tree of an editing structure from its operation
//! tree.
//!
//! Nothing that was typed is left out or drawn as something else, since the
//! cursor needs a place between any two items, so only templates are drawn in
//! two dimensions. The rows nest as in the tree of a line of text. The
//! operations that wait are a list, not calls inside each other.

use alloc::collections::BTreeMap;
use core::{iter, mem, ops::Range};

use super::from_tree::{OTHERWISE, characters, exactly, symbol_of};
use super::{Identifier, Node, NodeKind, Notation, Operator, PresentationTree, Symbol, Table};
use crate::{
    BinaryOp, Fragment, HoleKind, Items, NodeId, OpId, OpKind, OperationTree, Origin, Start,
    TemplateKind, parse,
};

impl PresentationTree {
    /// A formula as it is being edited, read from `start`.
    ///
    /// Templates are drawn in two dimensions and every other item as it was
    /// typed ([`Notation::Typed`]). Each hole of the formula is a
    /// [`NodeKind::Hole`] at its position. A base that is a fraction or a
    /// piecewise value, or has a superscript itself, gets brackets that the
    /// structure does not have. The nodes cover the items as the
    /// [module](super) says, and these have a node of their own:
    ///
    /// - each template;
    /// - each block, with all its items;
    /// - each number, name, sign, bracket and comma, each run of spaces and
    ///   each character that cannot be read;
    /// - each pair of brackets, those of a call too;
    /// - each operation that is written with a sign or a name, unless it is
    ///   all that a pair of brackets holds: its nodes stand in the row of the
    ///   pair. The terms of a sum are one row, and so are the factors of a
    ///   product, with a missing operator as one of its signs, the operands of
    ///   characters `^` one after the other, and those of such comparisons;
    /// - the base of a superscript, with what stands between the two.
    ///
    /// The tree of a complete formula without characters `/`, `^` and calls
    /// that a line of text draws as a shape has the same nodes as
    /// [`PresentationTree::of_line`] gives for the text that conversion writes
    /// for the formula, but for brackets and for the row that is the block
    /// between two bars.
    ///
    /// It is `None` when the tree would have more than
    /// [`MAX_LEVELS`](super::MAX_LEVELS) levels, as with hundreds of
    /// superscripts one after the other. [`linear_text`](crate::linear_text())
    /// writes the formula in one line then.
    ///
    /// ```
    /// use kosmo_math_model::presentation::{NodeKind, PresentationTree};
    /// use kosmo_math_model::{EditBuffer, HoleKind, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// for key in "x+1/".chars() {
    ///     line.type_char(key)?;
    /// }
    /// let tree = PresentationTree::of_structure(&line.snapshot().content(), Start::Input);
    /// let fraction = tree.as_ref().and_then(|tree| tree.root().children().last());
    /// let Some(NodeKind::Fraction { denominator, .. }) = fraction.map(|node| node.kind()) else {
    ///     unreachable!("the key `/` inserts a fraction");
    /// };
    /// assert_eq!(denominator.kind(), &NodeKind::Hole(HoleKind::MissingOperand));
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn of_structure(items: &Items<'_>, start: Start) -> Option<PresentationTree> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::of_structure");
        let tree = parse(items, start);
        let root = Transform::of(&tree).formula(*items)?;
        Some(PresentationTree::new(root))
    }
}

/// What the nodes of a [`Drawn`] are together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Together {
    /// One node.
    Node,
    /// The operands and the signs of operations that stand in one row, which
    /// another operand can join.
    Chain(Chain),
    /// A pair of brackets with what is in it, or a left one without its
    /// partner.
    Brackets,
    /// Any other row.
    Row,
}

/// Operations whose operands stand in one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chain {
    Sum,
    /// Also the character `/` and a missing operator, which bind as `*` does.
    Product,
    /// The character `^`, which groups to the right.
    Power,
    Relation,
    /// Parts that nothing joins, and a value with the hole of what its
    /// condition misses.
    Parts,
}

/// A part of a block that is drawn, before it is known what it stands in.
struct Drawn {
    nodes: Vec<Node>,
    /// The items of its block that the nodes cover.
    range: Range<usize>,
    together: Together,
    /// How many left brackets are without a partner whose hole is not among
    /// the nodes yet.
    open: usize,
}

/// An operation that is still to be drawn, with the items of its block and
/// whether it is all that the block holds.
#[derive(Clone, Copy)]
struct Task<'a> {
    operation: OpId,
    items: Items<'a>,
    is_block: bool,
}

enum Step<'a> {
    /// With its operands before it.
    Enter(Task<'a>),
    /// From its operands, which are the last ones that were drawn.
    Leave(Task<'a>),
}

/// The transform of one formula. Its functions give `None` when the tree would
/// be too deep.
struct Transform<'a> {
    tree: &'a OperationTree,
    /// Where each character that stands in no operation ends, by its block and
    /// where it starts.
    unread: BTreeMap<(NodeId, usize), usize>,
}

impl<'a> Transform<'a> {
    fn of(tree: &'a OperationTree) -> Transform<'a> {
        let unread = tree.unread().iter().filter_map(|&leaf| tree.range(leaf));
        Transform {
            tree,
            unread: unread
                .map(|leaf| ((leaf.block(), leaf.start()), leaf.end()))
                .collect(),
        }
    }

    /// The whole formula, whose items are `items`.
    fn formula(&self, items: Items<'a>) -> Option<Node> {
        let mut drawn: Vec<Drawn> = Vec::new();
        let mut steps = vec![Step::Enter(Task {
            operation: self.tree.root(),
            items,
            is_block: true,
        })];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(task) => {
                    steps.push(Step::Leave(task));
                    steps.extend(self.operands_of(task).into_iter().rev().map(Step::Enter));
                }
                Step::Leave(task) => {
                    let operands = self.tree.children(task.operation).len();
                    let operands = drawn.split_off(drawn.len().checked_sub(operands)?);
                    let mut part = self.draw(task, operands)?;
                    if task.is_block {
                        part = self.block(task.items, part)?;
                    }
                    drawn.push(part);
                }
            }
        }
        one_node(items.block(), drawn.pop()?)
    }

    /// The operands of `task`. What a slot of a template holds is a block of
    /// its own; the base of a superscript stands in the same block.
    fn operands_of(&self, task: Task<'a>) -> Vec<Task<'a>> {
        let operands = self.tree.children(task.operation);
        let template = self.tree.template(task.operation);
        let slots: Vec<Items<'a>> = template
            .into_iter()
            .flat_map(|template| task.items.slots(template))
            .collect();
        let beside = operands.len().saturating_sub(slots.len());
        let places = iter::repeat_n((task.items, false), beside)
            .chain(slots.into_iter().map(|slot| (slot, true)));
        let operand = |(&operation, (items, is_block))| Task {
            operation,
            items,
            is_block,
        };
        operands.iter().zip(places).map(operand).collect()
    }

    /// The items that `operation` covers in its block.
    fn range_of(&self, operation: OpId) -> Range<usize> {
        self.tree.range(operation).map_or(0..0, Fragment::range)
    }

    /// The operation of `task`, made of its operands.
    fn draw(&self, task: Task<'a>, operands: Vec<Drawn>) -> Option<Drawn> {
        let Task {
            operation, items, ..
        } = task;
        let range = self.range_of(operation);
        let mut row = Row::new(self, items, range.start);
        let together = match self.tree.kind(operation) {
            OpKind::Number => {
                let digits = characters(&items, range.clone());
                row.leaf(NodeKind::Number(digits), range)?;
                Together::Node
            }
            // Digits and points that form no number.
            OpKind::Invalid => {
                let text = characters(&items, range.clone());
                row.leaf(NodeKind::Text(text), range)?;
                Together::Node
            }
            OpKind::Name => {
                row.name(operation)?;
                Together::Node
            }
            OpKind::Missing => {
                let hole = self.tree.missing(operation);
                if operands.is_empty() {
                    row.hole(hole?, range.start)?;
                    Together::Node
                } else {
                    let chain = hole.map_or(Chain::Parts, |_| Chain::Product);
                    return row.chain(chain, operands, |row, right| match hole {
                        Some(hole) => row.hole(hole, right),
                        None => Some(()),
                    });
                }
            }
            OpKind::Binary(binary) => {
                let (chain, symbol) = match binary {
                    BinaryOp::Add => (Chain::Sum, Symbol::Plus),
                    BinaryOp::Subtract => (Chain::Sum, Symbol::Minus),
                    BinaryOp::Multiply => (Chain::Product, Symbol::Times),
                    BinaryOp::Divide => (Chain::Product, Symbol::Slash),
                    BinaryOp::Power => (Chain::Power, Symbol::Caret),
                };
                let sign = Operator::infix(symbol);
                return row.chain(chain, operands, |row, _| row.sign(operation, sign));
            }
            OpKind::Relation(relation) => {
                let sign = Operator::infix(symbol_of(relation)).typed();
                return row.chain(Chain::Relation, operands, |row, _| {
                    row.sign(operation, sign)
                });
            }
            OpKind::Negate => {
                let [operand] = exactly(operands).ok()?;
                row.sign(operation, Operator::prefix(Symbol::Minus))?;
                row.part(operand)?;
                Together::Row
            }
            OpKind::Binding => {
                let [value] = exactly(operands).ok()?;
                if self.tree.name(operation).is_some() {
                    row.name(operation)?;
                } else {
                    row.hole(HoleKind::MissingOperand, range.start)?;
                }
                // Without the sign the value is the hole of both.
                if self.tree.sign(operation).is_some() {
                    row.sign(operation, Operator::infix(Symbol::Binding))?;
                }
                row.part(value)?;
                Together::Row
            }
            OpKind::Group => return self.pair(task, operands),
            OpKind::Call => {
                row.name(operation)?;
                row.part(self.pair(task, operands)?)?;
                Together::Row
            }
            OpKind::Template(kind) => {
                let kind = self.template(task, kind, operands)?;
                return Some(Drawn {
                    nodes: vec![Node::new(kind, self.tree.origin(operation)).ok()?],
                    range,
                    together: Together::Node,
                    open: 0,
                });
            }
        };
        Some(row.drawn(together))
    }

    /// The brackets of `task`, a group or a call, with `operands` in them. A
    /// left one without its partner does not grow.
    fn pair(&self, task: Task<'a>, operands: Vec<Drawn>) -> Option<Drawn> {
        let brackets = self.tree.brackets(task.operation)?;
        let left = if brackets.right.is_some() {
            Operator::opening(Symbol::LeftBracket)
        } else {
            Operator::prefix(Symbol::LeftBracket)
        };
        let mut row = Row::new(self, task.items, brackets.left.start());
        row.leaf(NodeKind::Operator(left), brackets.left.range())?;
        match exactly(operands) {
            // A pair in a pair stays a row of its own.
            Ok([only]) if only.together == Together::Brackets => row.part(only)?,
            Ok([only]) => row.nodes_of(only)?,
            Err(operands) => {
                let commas = self.tree.commas(task.operation).iter();
                // An argument that is missing at the end has no comma before it.
                let mut commas = iter::once(None).chain(commas.map(Some));
                for operand in operands {
                    if let Some(Some(comma)) = commas.next() {
                        let sign = Operator::infix(Symbol::Comma);
                        row.leaf(NodeKind::Operator(sign), comma.range())?;
                    }
                    row.part(operand)?;
                }
            }
        }
        if let Some(right) = brackets.right {
            let sign = Operator::closing(Symbol::RightBracket);
            row.leaf(NodeKind::Operator(sign), right.range())?;
        } else {
            row.open += 1;
        }
        // A call that needs no argument can have a left bracket alone.
        let together = match row.nodes.as_slice() {
            [_] => Together::Node,
            _ => Together::Brackets,
        };
        Some(row.drawn(together))
    }

    /// The template of `task`, made of its base, if it has one, and what its
    /// slots hold.
    fn template(
        &self,
        task: Task<'a>,
        kind: TemplateKind,
        operands: Vec<Drawn>,
    ) -> Option<NodeKind> {
        let block = task.items.block();
        match kind {
            TemplateKind::Fraction => {
                let [numerator, denominator] = exactly(operands).ok()?;
                Some(NodeKind::Fraction {
                    numerator: one_node(block, numerator)?,
                    denominator: one_node(block, denominator)?,
                })
            }
            TemplateKind::Superscript => {
                let [base, exponent] = exactly(operands).ok()?;
                Some(NodeKind::Superscript {
                    base: self.base(task, base)?,
                    exponent: one_node(block, exponent)?,
                })
            }
            TemplateKind::SquareRoot => {
                let [radicand] = exactly(operands).ok()?;
                Some(NodeKind::SquareRoot(one_node(block, radicand)?))
            }
            TemplateKind::NthRoot => {
                let [radicand, degree] = exactly(operands).ok()?;
                Some(NodeKind::NthRoot {
                    radicand: one_node(block, radicand)?,
                    degree: one_node(block, degree)?,
                })
            }
            TemplateKind::Absolute => {
                let [content] = exactly(operands).ok()?;
                Some(NodeKind::Row(vec![
                    added(Operator::opening(Symbol::Bar))?,
                    one_node(block, content)?,
                    added(Operator::closing(Symbol::Bar))?,
                ]))
            }
            TemplateKind::Piecewise => {
                let [condition, value, otherwise] = exactly(operands).ok()?;
                let cells = vec![
                    one_node(block, value)?,
                    one_node(block, condition)?,
                    one_node(block, otherwise)?,
                    frame(NodeKind::Text(OTHERWISE.into()))?,
                ];
                Some(NodeKind::Row(vec![
                    added(Operator::opening(Symbol::LeftBrace))?,
                    frame(NodeKind::Table(Table::new(2, cells)?))?,
                ]))
            }
        }
    }

    /// The `base` of the superscript of `task`, with what stands between the
    /// two: the node of a superscript covers all items from its base on.
    fn base(&self, task: Task<'a>, base: Drawn) -> Option<Node> {
        let block = task.items.block();
        let operation = *self.tree.children(task.operation).first()?;
        let needs_brackets = matches!(
            self.tree.kind(operation),
            OpKind::Template(
                TemplateKind::Fraction | TemplateKind::Superscript | TemplateKind::Piecewise
            )
        );
        let range = base.range.clone();
        let mut node = one_node(block, base)?;
        if needs_brackets {
            let nodes = vec![
                added(Operator::opening(Symbol::LeftBracket))?,
                node,
                added(Operator::closing(Symbol::RightBracket))?,
            ];
            // They show what the base does, so they have its place.
            node = row_of(block, nodes, range.clone())?;
        }
        let mut row = Row::new(self, task.items, range.start);
        row.nodes.push(node);
        row.end = range.end;
        row.fill(self.tree.sign(task.operation)?.start())?;
        let together = match row.nodes.as_slice() {
            [_] => Together::Node,
            _ => Together::Row,
        };
        one_node(block, row.drawn(together))
    }

    /// `whole`, all operations of the block of `items`, with whatever stands
    /// beside them, as the one node of the block.
    fn block(&self, items: Items<'a>, whole: Drawn) -> Option<Drawn> {
        let (block, end) = (items.block(), items.items().len());
        let is_whole = whole.range == (0..end);
        let is_the_block = is_whole
            && whole.open == 0
            && whole.together == Together::Node
            && matches!(whole.nodes.first()?.origin(), Origin::Fragment(_));
        if is_the_block {
            return Some(whole);
        }
        let mut row = Row::new(self, items, 0);
        if is_whole || whole.together == Together::Chain(Chain::Parts) {
            row.nodes_of(whole)?;
        } else {
            row.part(whole)?;
        }
        row.fill(end)?;
        row.close()?;
        Some(Drawn {
            nodes: vec![row_of(block, row.nodes, 0..end)?],
            range: 0..end,
            together: Together::Node,
            open: 0,
        })
    }
}

/// The nodes of a row, end to end from one item of a block on.
struct Row<'t, 'a> {
    transform: &'t Transform<'a>,
    items: Items<'a>,
    nodes: Vec<Node>,
    start: usize,
    /// Where the last node ends.
    end: usize,
    /// How many left brackets in it still need the hole of their partner.
    open: usize,
}

impl<'t, 'a> Row<'t, 'a> {
    const fn new(transform: &'t Transform<'a>, items: Items<'a>, start: usize) -> Row<'t, 'a> {
        Row {
            transform,
            items,
            nodes: Vec::new(),
            start,
            end: start,
            open: 0,
        }
    }

    /// Adds what stands before the item `to` in no operation: typed spaces and
    /// characters that cannot be read.
    fn fill(&mut self, to: usize) -> Option<()> {
        let block = self.items.block();
        while self.end < to {
            let from = (block, self.end);
            let mut unread = self.transform.unread.range(from..(block, to));
            let (kind, end) = match unread.next() {
                Some((&(_, start), &end)) if start == self.end => {
                    (unreadable(characters(&self.items, start..end)), end)
                }
                next => {
                    let end = next.map_or(to, |(&(_, start), _)| start);
                    let spaces = characters(&self.items, self.end..end);
                    (NodeKind::Text(spaces), end)
                }
            };
            self.add(kind, self.end..end)?;
        }
        Some(())
    }

    fn add(&mut self, kind: NodeKind, range: Range<usize>) -> Option<()> {
        let origin = Fragment::between(self.items.block(), range.start, range.end);
        let node = Node::new(kind, Origin::Fragment(origin)).ok()?;
        self.nodes.push(node);
        self.end = range.end;
        Some(())
    }

    /// Adds the holes of the right brackets that are missing so far. A left
    /// bracket without its partner holds everything up to the end of the
    /// block, so they are there, and only other holes come after them: what the
    /// operations around the bracket miss.
    fn close(&mut self) -> Option<()> {
        if self.open > 0 {
            let end = self.items.items().len();
            self.fill(end)?;
            for _ in 0..mem::take(&mut self.open) {
                self.add(NodeKind::Hole(HoleKind::MissingRightBracket), end..end)?;
            }
        }
        Some(())
    }

    /// Adds a node without children for the items in `range`.
    fn leaf(&mut self, kind: NodeKind, range: Range<usize>) -> Option<()> {
        self.fill(range.start)?;
        self.close()?;
        self.add(kind, range)
    }

    fn hole(&mut self, kind: HoleKind, at: usize) -> Option<()> {
        self.leaf(NodeKind::Hole(kind), at..at)
    }

    /// Adds the name that `operation` is or starts with.
    fn name(&mut self, operation: OpId) -> Option<()> {
        let name = self.transform.tree.name(operation)?;
        let start = self.transform.range_of(operation).start;
        let range = start..start + name.chars().count();
        let name = Identifier::new(name, Notation::Typed);
        self.leaf(NodeKind::Identifier(name), range)
    }

    /// Adds `sign`, the sign of `operation`.
    fn sign(&mut self, operation: OpId, sign: Operator) -> Option<()> {
        let range = self.transform.tree.sign(operation)?.range();
        self.leaf(NodeKind::Operator(sign), range)
    }

    /// Adds `drawn` as one node.
    fn part(&mut self, drawn: Drawn) -> Option<()> {
        self.fill(drawn.range.start)?;
        self.close()?;
        (self.end, self.open) = (drawn.range.end, drawn.open);
        let node = one_node(self.items.block(), drawn)?;
        self.nodes.push(node);
        Some(())
    }

    /// Adds the nodes of `drawn` as if they stood in this row.
    fn nodes_of(&mut self, mut drawn: Drawn) -> Option<()> {
        self.fill(drawn.range.start)?;
        self.close()?;
        (self.end, self.open) = (drawn.range.end, drawn.open);
        if self.nodes.is_empty() {
            // A long sum is made term by term, and each term adds two nodes.
            self.nodes = drawn.nodes;
        } else {
            self.nodes.append(&mut drawn.nodes);
        }
        Some(())
    }

    /// The two `operands` with what `between` adds before the item where the
    /// second starts. The operand that is a `chain` itself, on the side to
    /// which it groups, is joined.
    fn chain(
        mut self,
        chain: Chain,
        operands: Vec<Drawn>,
        between: impl FnOnce(&mut Self, usize) -> Option<()>,
    ) -> Option<Drawn> {
        let [left, right] = exactly(operands).ok()?;
        let to_the_right = chain == Chain::Power;
        let joins = |operand: &Drawn| operand.together == Together::Chain(chain);
        if joins(&left) && !to_the_right {
            self.nodes_of(left)?;
        } else {
            self.part(left)?;
        }
        between(&mut self, right.range.start)?;
        if joins(&right) && to_the_right {
            self.nodes_of(right)?;
        } else {
            self.part(right)?;
        }
        Some(self.drawn(Together::Chain(chain)))
    }

    fn drawn(self, together: Together) -> Drawn {
        Drawn {
            nodes: self.nodes,
            range: self.start..self.end,
            together,
            open: self.open,
        }
    }
}

/// `drawn`, a part of `block`, as one node.
fn one_node(block: NodeId, mut drawn: Drawn) -> Option<Node> {
    match drawn.together {
        Together::Node => drawn.nodes.pop(),
        _ => row_of(block, drawn.nodes, drawn.range),
    }
}

fn row_of(block: NodeId, nodes: Vec<Node>, range: Range<usize>) -> Option<Node> {
    let origin = Origin::Fragment(Fragment::between(block, range.start, range.end));
    Node::new(NodeKind::Row(nodes), origin).ok()
}

/// A node that no item stands for.
fn frame(kind: NodeKind) -> Option<Node> {
    Node::new(kind, Origin::Frame).ok()
}

/// A sign that no item stands for.
fn added(sign: Operator) -> Option<Node> {
    frame(NodeKind::Operator(sign))
}

/// How characters are drawn that stand in no operation: as the signs that
/// they are, or as text.
fn unreadable(text: String) -> NodeKind {
    let sign = match text.as_str() {
        ")" => Operator::postfix(Symbol::RightBracket),
        "," => Operator::infix(Symbol::Comma),
        "=" => Operator::infix(Symbol::Binding),
        _ => return NodeKind::Text(text),
    };
    NodeKind::Operator(sign)
}

#[cfg(test)]
mod tests;
