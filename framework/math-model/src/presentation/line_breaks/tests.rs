use super::*;
use crate::presentation::Identifier;
use crate::{EditBuffer, Origin, Start};

/// The tree of `line`, read as a condition when it has a relation.
fn read(line: &str) -> PresentationTree {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(line).unwrap();
    let start = if line.contains(['=', '<', '>']) && !line.contains(',') {
        Start::Condition
    } else {
        Start::Input
    };
    let tree = PresentationTree::of_line(&buffer.snapshot().content(), start);
    let is_text = matches!(tree.root().kind(), NodeKind::Text(_));
    assert!(!is_text, "{line} is no formula");
    tree
}

/// The nodes of a tree in reading order.
fn nodes(tree: &PresentationTree) -> Vec<&Node> {
    let mut nodes = Vec::new();
    let mut waiting = vec![tree.root()];
    while let Some(node) = waiting.pop() {
        nodes.push(node);
        let children: Vec<&Node> = node.children().collect();
        waiting.extend(children.into_iter().rev());
    }
    nodes
}

/// The linear text of `tree` with a `|` before each sign that can start a line.
fn marked(tree: &PresentationTree) -> String {
    let nodes = nodes(tree);
    let places: Vec<usize> = tree
        .line_breaks()
        .into_iter()
        .map(|number| match nodes[number].origin() {
            Origin::Fragment(items) => items.start(),
            other => panic!("{other:?}"),
        })
        .collect();
    let text = tree.linear_text();
    text.chars()
        .enumerate()
        .flat_map(|(place, c)| {
            places
                .contains(&place)
                .then_some('|')
                .into_iter()
                .chain([c])
        })
        .collect()
}

#[test]
fn a_line_ends_before_the_signs_of_the_outermost_row() {
    // The lines are written as the linear text has them, so that the places
    // are the same in both.
    for (line, expected) in [
        ("x", "x"),
        ("a + b - c", "a |+ b |- c"),
        ("2*x*y + 3*z", "2|*x|*y |+ 3|*z"),
        ("-x + 1", "-x |+ 1"),
        ("a*(b + c)*d", "a|*(b + c)|*d"),
        ("f(x + 1) + g(2*y)", "f(x + 1) |+ g(2*y)"),
        ("(a + b)/(c + d) - 1", "(a + b)/(c + d) |- 1"),
        ("sqrt(a + b)*x^(y + z)", "sqrt(a + b)|*x^(y + z)"),
        ("abs(x - 1) + 1", "abs(x - 1) |+ 1"),
        ("a + b <= 2*c", "a |+ b |<= 2|*c"),
        ("x == 1", "x |== 1"),
        ("x != 1", "x |!= 1"),
        (
            "piecewise(x > 0, x + 1, y) + z",
            "piecewise(x > 0, x + 1, y) |+ z",
        ),
    ] {
        assert_eq!(marked(&read(line)), expected);
    }
}

#[test]
fn each_condition_of_a_list_has_lines_of_its_own() {
    let conditions = ["a + b > 0", "x != 2*y"].map(|line| read(line).root().clone());
    let list = Node::new(NodeKind::ConditionList(conditions.to_vec()), Origin::Frame).unwrap();
    let tree = PresentationTree::new(list);
    let nodes = nodes(&tree);
    let signs: Vec<String> = tree
        .line_breaks()
        .into_iter()
        .map(|number| nodes[number].linear_text())
        .collect();
    assert_eq!(signs, ["+", ">", "!=", "*"]);
    let formulas: Vec<usize> = tree.formulas().map(|(number, _)| number).collect();
    let first = conditions[0].count();
    assert_eq!(formulas, [1, 1 + first]);
}

#[test]
fn every_infix_sign_starts_a_line_or_none() {
    let name = || Node::new(NodeKind::Identifier(Identifier::from("x")), Origin::Frame).unwrap();
    let mut starting = Vec::new();
    for symbol in Symbol::ALL.iter().copied() {
        let sign = Node::new(NodeKind::Operator(Operator::infix(symbol)), Origin::Frame).unwrap();
        let row = |nodes| Node::new(NodeKind::Row(nodes), Origin::Frame).unwrap();
        let tree = PresentationTree::new(row(vec![name(), sign.clone(), name()]));
        if !tree.line_breaks().is_empty() {
            assert_eq!(tree.line_breaks(), [2]);
            starting.push(symbol);
        }
        // Nothing would stand on the line before it.
        let tree = PresentationTree::new(row(vec![sign, name()]));
        assert_eq!(tree.line_breaks(), []);
    }
    let expected = [
        Symbol::Plus,
        Symbol::Minus,
        Symbol::Times,
        Symbol::Cross,
        Symbol::Equal,
        Symbol::NotEqual,
        Symbol::Less,
        Symbol::LessOrEqual,
        Symbol::Greater,
        Symbol::GreaterOrEqual,
        Symbol::Binding,
        Symbol::PlusMinus,
        Symbol::AlmostEqual,
    ];
    assert_eq!(starting, expected);
}
