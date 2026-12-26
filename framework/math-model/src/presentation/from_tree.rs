//! Making the presentation tree of a line of text from its operation tree.
//!
//! What stands in the line decides what is drawn: the functions here rewrite
//! only what `docs/architecture.md` lists under "What a presentation may
//! rewrite". The operations that wait are a list, not calls inside each
//! other, because the operation tree of a long sum is as deep as the sum is
//! long.

use core::ops::Range;

use super::{Identifier, MAX_NODES, Node, NodeKind, Operator, PresentationTree, Symbol, Table};
use crate::{
    BinaryOp, Brackets, Completeness, Fragment, Item, Items, OpId, OpKind, OperationTree, Origin,
    RelationOp, Start, parse,
};

impl PresentationTree {
    /// The formula that a line of text writes, read from `start`.
    ///
    /// `/` and `^` are drawn as a fraction and a superscript, `sqrt`,
    /// `rootn`, `abs` and `piecewise` as roots, bars and a table, and `and`,
    /// `or` and `not` as ∧, ∨ and ¬. Every other operation keeps its sign,
    /// and every other function its name and its brackets. Nothing is
    /// computed, and no terms or factors change places. The terms of a sum
    /// stand in one row, and so do the factors of a product. The origin of the
    /// root is the whole line.
    ///
    /// The children of a node are in reading order, which is that of the line
    /// but for two shapes: a piecewise value has each value before its
    /// condition, and a root its degree before its radicand.
    ///
    /// The line is one [`NodeKind::Text`] of all its characters when it is
    /// not complete, and when its tree would have more than [`MAX_NODES`]
    /// nodes or more than [`MAX_LEVELS`](super::MAX_LEVELS) levels. A line
    /// with a template in it is not a line of text and is shown like this
    /// too, each template as U+FFFD.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::of_line` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    ///
    /// ```
    /// use kosmo_math_model::presentation::{NodeKind, PresentationTree};
    /// use kosmo_math_model::{EditBuffer, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("(x + 1)/2")?;
    /// let tree = PresentationTree::of_line(&line.snapshot().content(), Start::Input);
    /// let NodeKind::Fraction { numerator, .. } = tree.root().kind() else {
    ///     unreachable!("a division is a fraction");
    /// };
    /// // The brackets around the numerator are not drawn.
    /// assert_eq!(numerator.children().count(), 3);
    /// assert_eq!(tree.linear_text(), "(x + 1)/2");
    ///
    /// line.insert_text("+")?;
    /// let unfinished = PresentationTree::of_line(&line.snapshot().content(), Start::Input);
    /// assert_eq!(unfinished.root().kind(), &NodeKind::Text("(x + 1)/2+".into()));
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn of_line(items: &Items<'_>, start: Start) -> PresentationTree {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::of_line");
        read(items, start, false)
    }

    /// The condition of a result, as [`PresentationTree::of_line`] reads it
    /// from [`Start::Condition`], but for an outermost `and`: the conditions
    /// that it joins are a [`NodeKind::ConditionList`], which has the origin
    /// of the call.
    pub(super) fn of_condition(items: &Items<'_>) -> PresentationTree {
        read(items, Start::Condition, true)
    }

    /// The characters of `items` as one [`NodeKind::Text`], without a look
    /// at what they mean.
    pub(crate) fn of_text(items: &Items<'_>) -> PresentationTree {
        let text = characters(items, 0..items.items().len());
        PresentationTree::new(Node::text(text, line_of(items)))
    }
}

/// What stands beside the last value of a piecewise value, in the place of a
/// condition.
pub(super) const OTHERWISE: &str = "otherwise";

/// All of `items`, which the root of their tree shows.
fn line_of(items: &Items<'_>) -> Origin {
    Origin::Fragment(Fragment::between(items.block(), 0, items.items().len()))
}

/// The tree of a line. With `listed`, the conditions that an outermost `and`
/// joins stand one below the other.
fn read(items: &Items<'_>, start: Start, listed: bool) -> PresentationTree {
    let tree = parse(items, start);
    let mut formula = None;
    if matches!(tree.completeness(), Completeness::Complete) {
        let transform = Transform {
            items,
            tree: &tree,
            listed,
            nodes: 0,
        };
        formula = transform.formula();
    }
    formula.map_or_else(|| PresentationTree::of_text(items), PresentationTree::new)
}

/// The characters of the items in `range`.
pub(super) fn characters(items: &Items<'_>, range: Range<usize>) -> String {
    let items = items.items().get(range).unwrap_or_default();
    let character = |item: &Item| match *item {
        Item::Char(c) => c,
        Item::Template(..) => char::REPLACEMENT_CHARACTER,
    };
    items.iter().map(character).collect()
}

/// A function that is not drawn as its name and its brackets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    SquareRoot,
    NthRoot,
    Bars,
    Piecewise,
    /// `and` or `or`, by its sign.
    Connective(Symbol),
    Not,
}

/// The shape of the function `name` with `arguments` arguments. A complete
/// line has `and`, `or` and `not` only where a condition stands.
fn shape_of(name: &str, arguments: usize) -> Option<Shape> {
    let shape = match (name, arguments) {
        ("sqrt", 1) => Shape::SquareRoot,
        ("rootn", 2) => Shape::NthRoot,
        ("abs", 1) => Shape::Bars,
        ("piecewise", 3) => Shape::Piecewise,
        ("and", _) => Shape::Connective(Symbol::And),
        ("or", _) => Shape::Connective(Symbol::Or),
        ("not", 1) => Shape::Not,
        _ => return None,
    };
    Some(shape)
}

/// What the nodes of a [`Drawn`] are together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Together {
    /// One node.
    Node,
    /// The terms of a sum and their signs, which another term can join.
    Sum,
    /// The factors of a product and their signs, which another factor can
    /// join.
    Product,
    /// The two sides of a comparison and its sign.
    Relation,
    /// Conditions and the ∧ or ∨ between them.
    Connective,
    /// The brace and the table of a piecewise value.
    Piecewise,
    /// What these brackets hold, without them.
    Brackets(Brackets),
    /// Any other row.
    Row,
}

/// A part of the line that is drawn, before it is known what it stands in:
/// brackets hold the nodes of a row and not the row, and a fraction has no use
/// for the brackets around its numerator.
struct Drawn {
    nodes: Vec<Node>,
    origin: Origin,
    together: Together,
}

/// The transform of one line.
struct Transform<'a> {
    items: &'a Items<'a>,
    tree: &'a OperationTree,
    /// Whether an `and` that is the whole line is a list of conditions.
    listed: bool,
    /// The nodes that were made, all of which are in the tree in the end.
    nodes: usize,
}

/// An operation that is still to be drawn.
enum Step {
    /// With its operands before it.
    Enter(OpId),
    /// From its operands, which are the last ones that were drawn.
    Leave(OpId),
}

/// The functions give `None` when the line cannot be drawn as a formula.
impl<'a> Transform<'a> {
    /// The whole line.
    fn formula(mut self) -> Option<Node> {
        let mut drawn: Vec<Drawn> = Vec::new();
        let mut steps = vec![Step::Enter(self.tree.root())];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(operation) => {
                    steps.push(Step::Leave(operation));
                    let operands = self.tree.children(operation).iter().rev();
                    steps.extend(operands.map(|&operand| Step::Enter(operand)));
                }
                Step::Leave(operation) => {
                    let first = drawn
                        .len()
                        .checked_sub(self.tree.children(operation).len())?;
                    let operands = drawn.split_off(first);
                    drawn.push(self.draw(operation, operands)?);
                }
            }
        }
        let whole = drawn.pop()?;
        let root = self.one_node(whole)?;
        // The root also has the spaces before and after the formula.
        let line = line_of(self.items);
        if root.origin() == line {
            return Some(root);
        }
        self.node(NodeKind::Row(vec![root]), line)
    }

    /// `operation`, made of its operands.
    fn draw(&mut self, operation: OpId, operands: Vec<Drawn>) -> Option<Drawn> {
        let origin = self.tree.origin(operation);
        match self.tree.kind(operation) {
            OpKind::Number => {
                let digits = self.text_at(origin)?;
                self.single(NodeKind::Number(digits), origin)
            }
            OpKind::Name => {
                let name = Identifier::from(self.tree.name(operation)?);
                self.single(NodeKind::Identifier(name), origin)
            }
            OpKind::Negate => {
                let [operand] = exactly(operands).ok()?;
                let minus = self.sign(operation, Operator::prefix(Symbol::Minus))?;
                let nodes = vec![minus, self.one_node(operand)?];
                Some(row(nodes, origin, Together::Row))
            }
            OpKind::Binary(binary) => {
                let [left, right] = exactly(operands).ok()?;
                self.binary(operation, binary, left, right)
            }
            OpKind::Relation(relation) => {
                let [left, right] = exactly(operands).ok()?;
                let left = self.one_node(left)?;
                let sign = self.sign(operation, Operator::infix(symbol_of(relation)))?;
                let nodes = vec![left, sign, self.one_node(right)?];
                Some(row(nodes, origin, Together::Relation))
            }
            OpKind::Binding => {
                let [value] = exactly(operands).ok()?;
                let name = self.name_before(operation, origin)?;
                let sign = self.sign(operation, Operator::infix(Symbol::Binding))?;
                let nodes = vec![name, sign, self.one_node(value)?];
                Some(row(nodes, origin, Together::Row))
            }
            OpKind::Group => {
                let [inside] = exactly(operands).ok()?;
                let brackets = self.tree.brackets(operation)?;
                let inside = self.inside(inside)?;
                Some(row(inside, origin, Together::Brackets(brackets)))
            }
            OpKind::Call => {
                let name = self.tree.name(operation)?;
                match shape_of(name, operands.len()) {
                    Some(Shape::Connective(Symbol::And))
                        if self.listed && operation == self.tree.root() =>
                    {
                        let conditions = operands.into_iter().map(|one| self.one_node(one));
                        let conditions = conditions.collect::<Option<_>>()?;
                        self.single(NodeKind::ConditionList(conditions), origin)
                    }
                    Some(shape) => self.shaped(operation, shape, operands),
                    None => self.call(operation, operands),
                }
            }
            // The last two are in no complete line, and a template is in no
            // line of text.
            OpKind::Template(_) | OpKind::Missing | OpKind::Invalid => None,
        }
    }

    fn binary(
        &mut self,
        operation: OpId,
        binary: BinaryOp,
        left: Drawn,
        right: Drawn,
    ) -> Option<Drawn> {
        let origin = self.tree.origin(operation);
        let (symbol, together) = match binary {
            BinaryOp::Add => (Symbol::Plus, Together::Sum),
            BinaryOp::Subtract => (Symbol::Minus, Together::Sum),
            BinaryOp::Multiply => (Symbol::Times, Together::Product),
            BinaryOp::Divide => {
                let numerator = self.slot(left)?;
                let denominator = self.slot(right)?;
                let kind = NodeKind::Fraction {
                    numerator,
                    denominator,
                };
                return self.single(kind, origin);
            }
            BinaryOp::Power => {
                let base = if left.together == Together::Piecewise {
                    self.in_added_brackets(left)?
                } else {
                    self.one_node(left)?
                };
                let exponent = self.slot(right)?;
                return self.single(NodeKind::Superscript { base, exponent }, origin);
            }
        };
        let mut nodes = if left.together == together {
            left.nodes
        } else {
            vec![self.one_node(left)?]
        };
        nodes.push(self.sign(operation, Operator::infix(symbol))?);
        nodes.push(self.one_node(right)?);
        Some(row(nodes, origin, together))
    }

    /// A function by its name and its brackets.
    fn call(&mut self, call: OpId, arguments: Vec<Drawn>) -> Option<Drawn> {
        let origin = self.tree.origin(call);
        let name = self.name_before(call, origin)?;
        let inside = match exactly(arguments) {
            Ok([only]) => self.inside(only)?,
            Err(arguments) => self.between(arguments, call, Symbol::Comma, Transform::one_node)?,
        };
        let brackets = self.tree.brackets(call)?;
        let held = Fragment::between(
            brackets.left.block(),
            brackets.left.start(),
            brackets.right?.end(),
        );
        let pair = self.in_brackets(brackets, inside, Origin::Fragment(held))?;
        Some(row(vec![name, pair], origin, Together::Row))
    }

    /// A function by its shape.
    fn shaped(&mut self, call: OpId, shape: Shape, arguments: Vec<Drawn>) -> Option<Drawn> {
        let origin = self.tree.origin(call);
        match shape {
            Shape::SquareRoot => {
                let [radicand] = exactly(arguments).ok()?;
                let radicand = self.one_node(radicand)?;
                self.single(NodeKind::SquareRoot(radicand), origin)
            }
            Shape::NthRoot => {
                let [radicand, degree] = exactly(arguments).ok()?;
                let radicand = self.one_node(radicand)?;
                let degree = self.one_node(degree)?;
                self.single(NodeKind::NthRoot { radicand, degree }, origin)
            }
            Shape::Bars => {
                let [inside] = exactly(arguments).ok()?;
                let mut nodes = vec![self.added(Operator::opening(Symbol::Bar))?];
                nodes.append(&mut self.inside(inside)?);
                nodes.push(self.added(Operator::closing(Symbol::Bar))?);
                self.single(NodeKind::Row(nodes), origin)
            }
            Shape::Piecewise => {
                let [condition, value, otherwise] = exactly(arguments).ok()?;
                let cells = vec![
                    self.one_node(value)?,
                    self.one_node(condition)?,
                    self.one_node(otherwise)?,
                    self.node(NodeKind::Text(OTHERWISE.into()), Origin::Frame)?,
                ];
                let table = NodeKind::Table(Table::new(2, cells)?);
                let nodes = vec![
                    self.added(Operator::opening(Symbol::LeftBrace))?,
                    self.node(table, Origin::Frame)?,
                ];
                Some(row(nodes, origin, Together::Piecewise))
            }
            Shape::Connective(symbol) => {
                let nodes = self.between(arguments, call, symbol, |transform, operand| {
                    if operand.together == Together::Connective {
                        transform.in_added_brackets(operand)
                    } else {
                        transform.one_node(operand)
                    }
                })?;
                Some(row(nodes, origin, Together::Connective))
            }
            Shape::Not => {
                let [operand] = exactly(arguments).ok()?;
                let name = self.name_range(call, origin)?;
                let not = NodeKind::Operator(Operator::prefix(Symbol::Not));
                let not = self.node(not, Origin::Fragment(name))?;
                let operand = match operand.together {
                    Together::Relation | Together::Connective => self.in_added_brackets(operand)?,
                    _ => self.one_node(operand)?,
                };
                Some(row(vec![not, operand], origin, Together::Row))
            }
        }
    }

    /// The operands of `call`, each made a node by `node`, with `symbol` for
    /// each comma between them.
    fn between(
        &mut self,
        operands: Vec<Drawn>,
        call: OpId,
        symbol: Symbol,
        node: impl Fn(&mut Transform<'a>, Drawn) -> Option<Node>,
    ) -> Option<Vec<Node>> {
        let mut nodes = Vec::with_capacity(2 * operands.len());
        let mut commas = self.tree.commas(call).iter();
        for operand in operands {
            if !nodes.is_empty() {
                let sign = NodeKind::Operator(Operator::infix(symbol));
                nodes.push(self.node(sign, Origin::Fragment(*commas.next()?))?);
            }
            nodes.push(node(self, operand)?);
        }
        Some(nodes)
    }

    /// `drawn` as one node.
    fn one_node(&mut self, drawn: Drawn) -> Option<Node> {
        match drawn.together {
            Together::Node => drawn.nodes.into_iter().next(),
            Together::Brackets(brackets) => self.in_brackets(brackets, drawn.nodes, drawn.origin),
            _ => self.node(NodeKind::Row(drawn.nodes), drawn.origin),
        }
    }

    /// `drawn` as a numerator, a denominator or an exponent: its position
    /// groups it, so one pair of brackets around the whole is not drawn. The
    /// origin of the row still includes them.
    fn slot(&mut self, drawn: Drawn) -> Option<Node> {
        match drawn.together {
            Together::Brackets(_) => self.node(NodeKind::Row(drawn.nodes), drawn.origin),
            _ => self.one_node(drawn),
        }
    }

    /// `drawn` as what brackets or bars hold: the nodes of a row. A piecewise
    /// value and another pair of brackets stay a row of their own.
    fn inside(&mut self, drawn: Drawn) -> Option<Vec<Node>> {
        match drawn.together {
            Together::Piecewise | Together::Brackets(_) => Some(vec![self.one_node(drawn)?]),
            _ => Some(drawn.nodes),
        }
    }

    /// The row of `brackets` and the nodes inside them.
    fn in_brackets(
        &mut self,
        brackets: Brackets,
        inside: Vec<Node>,
        origin: Origin,
    ) -> Option<Node> {
        let left = NodeKind::Operator(Operator::opening(Symbol::LeftBracket));
        let right = NodeKind::Operator(Operator::closing(Symbol::RightBracket));
        let mut nodes = vec![self.node(left, Origin::Fragment(brackets.left))?];
        nodes.extend(inside);
        nodes.push(self.node(right, Origin::Fragment(brackets.right?))?);
        self.node(NodeKind::Row(nodes), origin)
    }

    /// `drawn` in brackets that the line does not have. They show what
    /// `drawn` does, so they have its origin and nothing else has it.
    fn in_added_brackets(&mut self, mut drawn: Drawn) -> Option<Node> {
        let origin = drawn.origin;
        drawn.origin = Origin::Frame;
        let mut nodes = vec![self.added(Operator::opening(Symbol::LeftBracket))?];
        nodes.append(&mut self.inside(drawn)?);
        nodes.push(self.added(Operator::closing(Symbol::RightBracket))?);
        self.node(NodeKind::Row(nodes), origin)
    }

    /// The sign of `operation`.
    fn sign(&mut self, operation: OpId, sign: Operator) -> Option<Node> {
        let origin = Origin::Fragment(self.tree.sign(operation)?);
        self.node(NodeKind::Operator(sign), origin)
    }

    /// A sign that the line does not have.
    fn added(&mut self, sign: Operator) -> Option<Node> {
        self.node(NodeKind::Operator(sign), Origin::Frame)
    }

    /// The name that `operation`, a call or a binding, starts with.
    fn name_before(&mut self, operation: OpId, origin: Origin) -> Option<Node> {
        let range = self.name_range(operation, origin)?;
        let name = Identifier::from(self.tree.name(operation)?);
        self.node(NodeKind::Identifier(name), Origin::Fragment(range))
    }

    /// The items of the name that `operation` starts with, whose origin is
    /// `origin`.
    fn name_range(&self, operation: OpId, origin: Origin) -> Option<Fragment> {
        let Origin::Fragment(whole) = origin else {
            return None;
        };
        let length = self.tree.name(operation)?.chars().count();
        let start = whole.start();
        Some(Fragment::between(whole.block(), start, start + length))
    }

    fn text_at(&self, origin: Origin) -> Option<String> {
        match origin {
            Origin::Fragment(fragment) => Some(characters(self.items, fragment.range())),
            Origin::Template(_) | Origin::Frame => None,
        }
    }

    fn single(&mut self, kind: NodeKind, origin: Origin) -> Option<Drawn> {
        self.node(kind, origin).map(single)
    }

    /// A new node, unless it is one too many or nests too deep.
    fn node(&mut self, kind: NodeKind, origin: Origin) -> Option<Node> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return None;
        }
        Node::new(kind, origin).ok()
    }
}

/// The operands, when there are `N` of them.
pub(super) fn exactly<T, const N: usize>(operands: Vec<T>) -> Result<[T; N], Vec<T>> {
    operands.try_into()
}

fn single(node: Node) -> Drawn {
    Drawn {
        origin: node.origin(),
        nodes: vec![node],
        together: Together::Node,
    }
}

const fn row(nodes: Vec<Node>, origin: Origin, together: Together) -> Drawn {
    Drawn {
        nodes,
        origin,
        together,
    }
}

pub(super) const fn symbol_of(relation: RelationOp) -> Symbol {
    match relation {
        RelationOp::Equal => Symbol::Equal,
        RelationOp::NotEqual => Symbol::NotEqual,
        RelationOp::Less => Symbol::Less,
        RelationOp::LessOrEqual => Symbol::LessOrEqual,
        RelationOp::Greater => Symbol::Greater,
        RelationOp::GreaterOrEqual => Symbol::GreaterOrEqual,
    }
}

#[cfg(test)]
mod tests;
