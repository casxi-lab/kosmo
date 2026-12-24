//! Writing a presentation tree in one line.
//!
//! The functions here push the [`Part`]s of a node or a row in their order.
//! The parts that wait are a list, not calls inside each other.

use core::fmt::Write as _;
use core::slice;

use super::{Elided, Ellipsis, Form, Node, NodeKind, Operator, Symbol, Table};
use crate::Origin;

/// A part of the line that is still to be written.
enum Part<'n> {
    Text(&'n str),
    Ellipsis(Ellipsis),
    Node(&'n Node),
    /// A row, or a part of a row between two commas or two connectives, as
    /// [`along`] gives its nodes.
    Row(Vec<&'n Node>),
}

/// The text of `node`, as [`Node::linear_text`] describes.
pub(super) fn text_of(node: &Node) -> String {
    let mut out = String::new();
    // The next part is the last one.
    let mut waiting = vec![by_itself(node)];
    while let Some(part) = waiting.pop() {
        let known = waiting.len();
        match part {
            Part::Text(text) => out.push_str(text),
            Part::Ellipsis(ellipsis) => write_ellipsis(ellipsis, &mut out),
            Part::Node(node) => push_node(node, &mut waiting),
            Part::Row(nodes) => push_row(&nodes, &mut waiting),
        }
        if let Some(new) = waiting.get_mut(known..) {
            new.reverse();
        }
    }
    out
}

/// Pushes the parts of `node`.
fn push_node<'n>(node: &'n Node, out: &mut Vec<Part<'n>>) {
    match node.kind() {
        NodeKind::Number(text) | NodeKind::Text(text) => out.push(Part::Text(text)),
        NodeKind::Identifier(name) => out.push(Part::Text(name.written())),
        NodeKind::Operator(operator) => out.push(Part::Text(operator.symbol().written())),
        NodeKind::Row(nodes) => out.push(Part::Row(along(nodes))),
        NodeKind::Fraction {
            numerator,
            denominator,
        } => {
            push_operand(numerator, Raised::Stays, out);
            out.push(Part::Text("/"));
            push_operand(denominator, Raised::Stays, out);
        }
        NodeKind::SquareRoot(radicand) => push_call("sqrt(", &[radicand], out),
        NodeKind::NthRoot { radicand, degree } => push_call("rootn(", &[radicand, degree], out),
        NodeKind::Superscript { base, exponent } => {
            push_operand(base, Raised::GetsBrackets, out);
            out.push(Part::Text("^"));
            push_operand(exponent, Raised::GetsBrackets, out);
        }
        NodeKind::Subscript { base, subscript } => {
            push_operand(base, Raised::GetsBrackets, out);
            push_subscript(subscript, out);
        }
        NodeKind::SubSuperscript {
            base,
            subscript,
            exponent,
        } => {
            push_operand(base, Raised::GetsBrackets, out);
            push_subscript(subscript, out);
            out.push(Part::Text("^"));
            push_operand(exponent, Raised::GetsBrackets, out);
        }
        NodeKind::Table(table) => push_table(table, out),
        NodeKind::Hole(_) => out.push(Part::Text("□")),
        NodeKind::Ellipsis(ellipsis) => out.push(Part::Ellipsis(*ellipsis)),
        NodeKind::ConditionList(nodes) => push_conditions(nodes, out),
        NodeKind::Badge(text) => {
            out.extend([Part::Text("["), Part::Text(text), Part::Text("]")]);
        }
        NodeKind::ErrorMark(marked) => out.push(Part::Node(marked)),
    }
}

/// What happens to an operand that has a superscript itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Raised {
    /// It is written as it is, as in `x^2/3`.
    Stays,
    /// It gets brackets, as in `(x^2)^3`.
    GetsBrackets,
}

/// Pushes `node`, in brackets unless it is one operand.
fn push_operand<'n>(node: &'n Node, raised: Raised, out: &mut Vec<Part<'n>>) {
    let bare = is_operand(node) && (raised == Raised::Stays || !has_superscript(node));
    if bare {
        out.push(Part::Node(node));
    } else {
        push_in_brackets(node, out);
    }
}

/// `node` where nothing surrounds it.
fn by_itself(node: &Node) -> Part<'_> {
    Part::Row(without_added_brackets(&along(slice::from_ref(node))))
}

fn push_in_brackets<'n>(node: &'n Node, out: &mut Vec<Part<'n>>) {
    out.extend([Part::Text("("), Part::Node(node), Part::Text(")")]);
}

/// Pushes a call that starts with `start`, its name and the left bracket.
fn push_call<'n>(start: &'n str, arguments: &[&'n Node], out: &mut Vec<Part<'n>>) {
    out.push(Part::Text(start));
    for (k, argument) in arguments.iter().enumerate() {
        if k > 0 {
            out.push(Part::Text(", "));
        }
        out.push(Part::Node(argument));
    }
    out.push(Part::Text(")"));
}

fn push_subscript<'n>(subscript: &'n Node, out: &mut Vec<Part<'n>>) {
    out.extend([Part::Text("_["), Part::Node(subscript), Part::Text("]")]);
}

/// Pushes an operator of a row, with the spaces that part it from what
/// stands before and after it.
fn push_operator(operator: Operator, before: bool, after: bool, out: &mut Vec<Part<'_>>) {
    let spaced = operator.form() == Form::Infix
        && !matches!(
            operator.symbol(),
            Symbol::Times
                | Symbol::Cross
                | Symbol::InvisibleTimes
                | Symbol::Application
                | Symbol::Slash
                | Symbol::Caret
        );
    if spaced && before {
        out.push(Part::Text(" "));
    }
    out.push(Part::Text(operator.symbol().written()));
    if spaced && after {
        out.push(Part::Text(" "));
    }
}

/// The nodes of a row as they are read: marks taken off, a row inside it in
/// its place unless it is a unit, and typed spaces left out.
fn along(nodes: &[Node]) -> Vec<&Node> {
    let mut read = Vec::with_capacity(nodes.len());
    let mut rows = vec![nodes.iter()];
    while let Some(row) = rows.last_mut() {
        let Some(node) = row.next().map(unmarked) else {
            rows.pop();
            continue;
        };
        match node.kind() {
            NodeKind::Row(inside) if !is_unit(inside) => rows.push(inside.iter()),
            NodeKind::Text(text) if text.bytes().all(|byte| byte == b' ') => {}
            _ => read.push(node),
        }
    }
    read
}

/// Whether a row is a pair of brackets or bars or a piecewise value: only
/// these start with a stretchy sign.
fn is_unit(nodes: &[Node]) -> bool {
    let first = nodes.first().and_then(sign_of);
    first.is_some_and(|sign| sign.is_stretchy())
}

/// Pushes the parts of a row, or of a part of a row between two commas or two
/// connectives. What binds the loosest is looked for first, after a pair that
/// encloses the whole.
fn push_row<'n>(nodes: &[&'n Node], out: &mut Vec<Part<'n>>) {
    if let Some((pair, inside)) = enclosed(nodes) {
        out.push(Part::Text(match pair {
            Pair::Brackets | Pair::AddedBrackets => "(",
            Pair::Bars => "abs(",
        }));
        out.push(Part::Row(inside.to_vec()));
        out.push(Part::Text(")"));
    } else if nodes.iter().any(|node| is_comma(node)) {
        push_arguments(nodes, out);
    } else if let Some(connective) = connective(nodes) {
        push_connective(connective, nodes, out);
    } else if let [first, operand @ ..] = nodes
        && is_sign(first, Symbol::Not, Form::Prefix)
    {
        out.push(Part::Text("not("));
        out.push(Part::Row(without_added_brackets(operand)));
        out.push(Part::Text(")"));
    } else if let Some(table) = piecewise(nodes) {
        push_piecewise(table, out);
    } else {
        for (k, node) in nodes.iter().enumerate() {
            let before = k.checked_sub(1).and_then(|k| nodes.get(k)).copied();
            let after = nodes.get(k + 1).copied();
            if let Some(operator) = sign_of(node) {
                push_operator(operator, before.is_some(), after.is_some(), out);
            } else if needs_brackets(node, before, after) {
                push_in_brackets(node, out);
            } else {
                out.push(Part::Node(node));
            }
        }
    }
}

/// Pushes what stands between the commas of a row, and the commas.
fn push_arguments<'n>(nodes: &[&'n Node], out: &mut Vec<Part<'n>>) {
    let mut written = 0;
    for argument in nodes.split(|node| is_comma(node)) {
        if written > 0 {
            let last = written == nodes.len();
            out.push(Part::Text(if last { "," } else { ", " }));
        }
        out.push(Part::Row(argument.to_vec()));
        // With the comma after it.
        written += argument.len() + 1;
    }
}

/// The connective that joins the parts of a row: `or` when both occur, which
/// binds the loosest.
fn connective(nodes: &[&Node]) -> Option<Symbol> {
    [Symbol::Or, Symbol::And]
        .into_iter()
        .find(|&symbol| nodes.iter().any(|node| is_sign(node, symbol, Form::Infix)))
}

fn push_connective<'n>(symbol: Symbol, nodes: &[&'n Node], out: &mut Vec<Part<'n>>) {
    let name = if symbol == Symbol::Or { "or(" } else { "and(" };
    out.push(Part::Text(name));
    let operands = nodes.split(|node| is_sign(node, symbol, Form::Infix));
    for (k, operand) in operands.enumerate() {
        if k > 0 {
            out.push(Part::Text(", "));
        }
        out.push(Part::Row(without_added_brackets(operand)));
    }
    out.push(Part::Text(")"));
}

/// `part` without a pair of brackets around it that was only added to set it
/// off from what stands beside it. Nothing does when it is written by itself or
/// as an argument of `and`, `or` or `not`, and the grammar of conditions has no
/// brackets.
fn without_added_brackets<'n>(part: &[&'n Node]) -> Vec<&'n Node> {
    if let [only] = part
        && let NodeKind::Row(nodes) = only.kind()
        && let Some((Pair::AddedBrackets, inside)) = enclosed(&along(nodes))
    {
        return inside.to_vec();
    }
    part.to_vec()
}

/// The table of a piecewise value: `{` and a table whose rows are a value
/// and its condition, the last one with the word `otherwise` in place of a
/// condition.
fn piecewise<'n>(nodes: &[&'n Node]) -> Option<&'n Table> {
    let [brace, table] = nodes else {
        return None;
    };
    let NodeKind::Table(table) = table.kind() else {
        return None;
    };
    let otherwise = table.cells().last().map(|cell| unmarked(cell).kind());
    let fits = is_sign(brace, Symbol::LeftBrace, Form::Prefix)
        && table.columns() == 2
        && table.rows() > 1
        && matches!(otherwise, Some(NodeKind::Text(word)) if word == "otherwise");
    fits.then_some(table)
}

/// Pushes `piecewise(condition, value, otherwise)`, with one more call in
/// the place of the last argument for each further row.
fn push_piecewise<'n>(table: &'n Table, out: &mut Vec<Part<'n>>) {
    let last = table.rows() - 1;
    for (row, cells) in table.cells().chunks(2).enumerate() {
        let [value, condition] = cells else {
            continue;
        };
        if row < last {
            out.push(Part::Text("piecewise("));
            out.extend([Part::Node(condition), Part::Text(", ")]);
            out.extend([Part::Node(value), Part::Text(", ")]);
        } else {
            out.push(Part::Node(value));
        }
    }
    out.extend((0..last).map(|_| Part::Text(")")));
}

fn push_table<'n>(table: &'n Table, out: &mut Vec<Part<'n>>) {
    out.push(Part::Text("["));
    for (k, cell) in table.cells().iter().enumerate() {
        if k > 0 {
            let new_row = k % table.columns() == 0;
            out.push(Part::Text(if new_row { "; " } else { ", " }));
        }
        out.push(Part::Node(cell));
    }
    out.push(Part::Text("]"));
}

fn write_ellipsis(ellipsis: Ellipsis, out: &mut String) {
    let (one, many) = match ellipsis.what() {
        Elided::Terms => ("term", "terms"),
        Elided::Factors => ("factor", "factors"),
        Elided::Digits => ("digit", "digits"),
        Elided::Levels => ("level", "levels"),
    };
    let what = if ellipsis.count() == 1 { one } else { many };
    // Writing into a `String` does not fail.
    let _ = write!(out, "... ({} {what})", ellipsis.count());
}

/// Pushes one condition as it is, several as the operands of `and`, and
/// several texts, such as assumptions, one after the other.
fn push_conditions<'n>(nodes: &'n [Node], out: &mut Vec<Part<'n>>) {
    let texts = nodes
        .iter()
        .all(|node| matches!(unmarked(node).kind(), NodeKind::Text(_)));
    let joined = nodes.len() > 1 && !texts;
    out.push(Part::Text(if joined { "and(" } else { "" }));
    for (k, node) in nodes.iter().enumerate() {
        if k > 0 {
            out.push(Part::Text(", "));
        }
        out.push(by_itself(node));
    }
    out.push(Part::Text(if joined { ")" } else { "" }));
}

/// `node`, or what it marks when it is an error mark: a mark changes nothing
/// about how a formula reads.
fn unmarked(mut node: &Node) -> &Node {
    while let NodeKind::ErrorMark(marked) = node.kind() {
        node = marked;
    }
    node
}

fn sign_of(node: &Node) -> Option<Operator> {
    match unmarked(node).kind() {
        NodeKind::Operator(operator) => Some(*operator),
        _ => None,
    }
}

fn is_comma(node: &Node) -> bool {
    is_sign(node, Symbol::Comma, Form::Infix)
}

fn is_sign(node: &Node, symbol: Symbol, form: Form) -> bool {
    sign_of(node).is_some_and(|operator| operator.symbol() == symbol && operator.form() == form)
}

/// Whether `node` between `before` and `after` in a row would be read as
/// something else without brackets. `2*1/3` is a product over 3, `1/2^x` has
/// the power in its denominator, and `x^2^3` raises the 2.
fn needs_brackets(node: &Node, before: Option<&Node>, after: Option<&Node>) -> bool {
    let raised = after.is_some_and(|node| is_sign(node, Symbol::Caret, Form::Infix));
    if !matches!(node.kind(), NodeKind::Fraction { .. }) {
        return raised && has_superscript(node);
    }
    raised
        || before.is_some_and(|node| match sign_of(node) {
            Some(operator) => match operator.form() {
                Form::Prefix => operator.symbol() == Symbol::Minus,
                Form::Infix => matches!(
                    operator.symbol(),
                    Symbol::Times
                        | Symbol::Cross
                        | Symbol::InvisibleTimes
                        | Symbol::Application
                        | Symbol::Slash
                        | Symbol::Caret
                ),
                Form::Postfix => true,
            },
            // The hole of a missing operator.
            None => true,
        })
}

/// `node` as it is read: without marks, and what a row of one node holds in
/// place of the row.
fn alone(node: &Node) -> &Node {
    let node = unmarked(node);
    match node.kind() {
        NodeKind::Row(nodes) => match along(nodes).as_slice() {
            [only] => only,
            _ => node,
        },
        _ => node,
    }
}

/// Whether `node` is written as one operand: a number, a name, a pair of
/// brackets or a call, with or without its superscript.
fn is_operand(node: &Node) -> bool {
    match alone(node).kind() {
        NodeKind::Operator(_) | NodeKind::Fraction { .. } | NodeKind::Ellipsis(_) => false,
        NodeKind::Row(nodes) => {
            let nodes = along(nodes);
            enclosed(&nodes).is_some() || is_call(&nodes)
        }
        _ => true,
    }
}

/// Whether `nodes` are written as one call: a function and its brackets, a
/// piecewise value, or conditions that a connective or ¬ stands before.
fn is_call(nodes: &[&Node]) -> bool {
    if nodes.iter().any(|node| is_comma(node)) {
        return false;
    }
    let is_negation = |first: &&Node| is_sign(first, Symbol::Not, Form::Prefix);
    piecewise(nodes).is_some()
        || connective(nodes).is_some()
        || nodes.first().is_some_and(is_negation)
        || is_function(nodes)
}

/// Whether `nodes` are the name of a function and its brackets.
fn is_function(nodes: &[&Node]) -> bool {
    let (name, brackets) = match nodes {
        [name, brackets] => (name, brackets),
        [name, sign, brackets] if is_sign(sign, Symbol::Application, Form::Infix) => {
            (name, brackets)
        }
        _ => return false,
    };
    let NodeKind::Row(row) = brackets.kind() else {
        return false;
    };
    let pair = enclosed(&along(row)).map(|(pair, _)| pair);
    matches!(name.kind(), NodeKind::Identifier(_))
        && matches!(pair, Some(Pair::Brackets | Pair::AddedBrackets))
}

/// The signs around a row that is one pair.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pair {
    Brackets,
    /// Brackets without a source, which a presentation adds.
    AddedBrackets,
    Bars,
}

/// The pair of brackets or bars that `nodes` are, and what it encloses.
/// Brackets that belong together are a row of their own, so the first and the
/// last node belong to each other when they stretch.
fn enclosed<'a, 'n>(nodes: &'a [&'n Node]) -> Option<(Pair, &'a [&'n Node])> {
    let [open, inside @ .., close] = nodes else {
        return None;
    };
    let (left, right) = (sign_of(open)?, sign_of(close)?);
    let pair = match (left.symbol(), right.symbol()) {
        (Symbol::LeftBracket, Symbol::RightBracket) if open.origin() == Origin::Frame => {
            Pair::AddedBrackets
        }
        (Symbol::LeftBracket, Symbol::RightBracket) => Pair::Brackets,
        (Symbol::Bar, Symbol::Bar) => Pair::Bars,
        _ => return None,
    };
    let stretches =
        left == Operator::opening(left.symbol()) && right == Operator::closing(right.symbol());
    stretches.then_some((pair, inside))
}

/// Whether `node` is written with a superscript at its end.
fn has_superscript(node: &Node) -> bool {
    matches!(
        alone(node).kind(),
        NodeKind::Superscript { .. } | NodeKind::SubSuperscript { .. }
    )
}
