//! The unit tests of the engine, over the font of [`font`]. At the size
//! 1000 a design unit of that font is 1/64 pixel, so the expected numbers
//! are sums of its values; the scripts are set at 700 and 550.

mod constants;
mod font;
mod limits;
mod rules;
mod sums;

use kosmo_math_model::Origin;
use kosmo_math_model::presentation::{Node, NodeKind, Operator, PresentationTree, Symbol};
use kosmo_types::Fx;

use crate::{MathBoxes, MathDraw, MathMetrics, MathSizes, TooLarge, layout};
use font::Font;

fn node(kind: NodeKind) -> Node {
    Node::new(kind, Origin::Frame).unwrap()
}

fn number(digits: &str) -> Node {
    node(NodeKind::Number(digits.into()))
}

fn name(text: &str) -> Node {
    node(NodeKind::Identifier(text.into()))
}

fn text(text: &str) -> Node {
    node(NodeKind::Text(text.into()))
}

fn sign(operator: Operator) -> Node {
    node(NodeKind::Operator(operator))
}

fn infix(symbol: Symbol) -> Node {
    sign(Operator::infix(symbol))
}

fn row(nodes: Vec<Node>) -> Node {
    node(NodeKind::Row(nodes))
}

fn fraction(numerator: Node, denominator: Node) -> Node {
    node(NodeKind::Fraction {
        numerator,
        denominator,
    })
}

fn power(base: Node, exponent: Node) -> Node {
    node(NodeKind::Superscript { base, exponent })
}

fn indexed(base: Node, subscript: Node) -> Node {
    node(NodeKind::Subscript { base, subscript })
}

fn both(base: Node, subscript: Node, exponent: Node) -> Node {
    node(NodeKind::SubSuperscript {
        base,
        subscript,
        exponent,
    })
}

/// The boxes of `root` at the size 1000 with its scripts at the percentages
/// of `font`.
fn set_in(root: Node, font: &mut Font) -> MathBoxes {
    let sizes = MathSizes::scaled(Fx::from_units(1000), font);
    lay_out(root, sizes, font).unwrap()
}

/// The boxes of `root` at the size 1000.
fn set(root: Node) -> MathBoxes {
    set_in(root, &mut Font::default())
}

fn lay_out(
    root: Node,
    sizes: MathSizes,
    metrics: &mut dyn MathMetrics,
) -> Result<MathBoxes, TooLarge> {
    layout(&PresentationTree::new(root), sizes, metrics)
}

/// Where a node is, as the text of the boxes has it, but with its baseline
/// above that of the formula.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: i32,
    rise: i32,
    width: i32,
    /// How far the ink reaches above and below the baseline.
    ink: [i32; 2],
}

/// The place of the node `index`, counted in reading order from the root.
fn place(boxes: &MathBoxes, index: usize) -> Place {
    let text = boxes.text();
    let line = text.lines().nth(index + 2).unwrap();
    let (start, end) = line.split_once(" at ").unwrap();
    assert!(start.starts_with(&format!("{index} parent ")), "{line}");
    let numbers: Vec<i32> = end
        .split(' ')
        .filter_map(|word| word.parse().ok())
        .collect();
    let [x, y, width, up, down] = numbers[..] else {
        panic!("{line}");
    };
    Place {
        x,
        rise: boxes.baseline().units() - y,
        width,
        ink: [up, down],
    }
}

/// The left ends of the glyphs in the order in which they are drawn.
fn lefts(boxes: &MathBoxes) -> Vec<i32> {
    glyphs(boxes).into_iter().map(|(_, x, _)| x).collect()
}

/// The number, the left end and the size of each glyph.
fn glyphs(boxes: &MathBoxes) -> Vec<(u16, i32, i32)> {
    let glyph = |draw: &MathDraw| match draw {
        MathDraw::Glyph {
            glyph,
            size,
            origin,
            ..
        } => Some((glyph.id, origin.x.units(), size.units())),
        _ => None,
    };
    boxes.draws().iter().filter_map(glyph).collect()
}

/// The rules: the left end, the top above the baseline of the formula, the
/// width and the height of each.
fn rules_of(boxes: &MathBoxes) -> Vec<[i32; 4]> {
    let rule = |draw: &MathDraw| match draw {
        MathDraw::Rule { rect, .. } => Some([
            rect.origin().x.units(),
            boxes.baseline().units() - rect.origin().y.units(),
            rect.size().width().units(),
            rect.size().height().units(),
        ]),
        _ => None,
    };
    boxes.draws().iter().filter_map(rule).collect()
}
