use super::*;
use crate::parse;
use crate::test_notation::read;

/// The tree of `text` from `start`.
fn tree(text: &str, start: Start) -> OperationTree {
    let items: Vec<Item> = text.chars().map(Item::Char).collect();
    parse(&Items::of_characters(NodeId::ROOT, &items), start)
}

fn range(tree: &OperationTree, node: OpId) -> std::ops::Range<usize> {
    match tree.origin(node) {
        Origin::Fragment(fragment) => {
            assert_eq!(fragment.block(), NodeId::ROOT);
            fragment.range()
        }
        other => panic!("{other:?}"),
    }
}

fn ranges(tree: &OperationTree, nodes: &[OpId]) -> Vec<std::ops::Range<usize>> {
    nodes.iter().map(|&node| range(tree, node)).collect()
}

#[test]
fn a_call_has_its_name_and_the_range_of_each_argument() {
    let tree = tree(" rootn ( x + 1 , 3 ) ", Start::Input);
    let call = tree.root();
    assert_eq!(tree.kind(call), OpKind::Call);
    assert_eq!(tree.name(call), Some("rootn"));
    assert_eq!(range(&tree, call), 1..20);
    assert_eq!(ranges(&tree, tree.children(call)), [9..14, 17..18]);
    let [comma] = tree.commas(call) else {
        panic!("one comma lies between two arguments");
    };
    assert_eq!(comma.range(), 15..16);
    let brackets = tree.brackets(call).unwrap();
    assert_eq!(brackets.left.range(), 7..8);
    assert_eq!(brackets.right.map(Fragment::range), Some(19..20));
}

#[test]
fn an_operation_has_its_sign_and_the_ranges_of_its_operands() {
    let tree = tree("-x^2 * (3)", Start::Input);
    let product = tree.root();
    assert_eq!(tree.kind(product), OpKind::Binary(BinaryOp::Multiply));
    assert_eq!(tree.sign(product).map(Fragment::range), Some(5..6));
    let &[minus, group] = tree.children(product) else {
        panic!("a product has two children");
    };
    assert_eq!(ranges(&tree, &[minus, group]), [0..4, 7..10]);
    assert_eq!(tree.kind(minus), OpKind::Negate);
    assert_eq!(tree.sign(minus).map(Fragment::range), Some(0..1));
    let power = tree.children(minus)[0];
    assert_eq!(tree.kind(power), OpKind::Binary(BinaryOp::Power));
    assert_eq!(tree.kind(group), OpKind::Group);
    assert_eq!(tree.name(group), None);
    assert_eq!(tree.sign(group), None);
}

#[test]
fn a_binding_has_a_name_a_sign_and_its_value() {
    let whole = tree("x = 2", Start::Binding);
    let binding = whole.root();
    assert_eq!(whole.kind(binding), OpKind::Binding);
    assert_eq!(whole.name(binding), Some("x"));
    assert_eq!(whole.sign(binding).map(Fragment::range), Some(2..3));
    assert_eq!(range(&whole, binding), 0..5);
    let &[value] = whole.children(binding) else {
        panic!("a binding has one child, its value");
    };
    assert_eq!(range(&whole, value), 4..5);

    // Without a name, and without the sign and the value.
    let nameless = tree("= 2", Start::Binding);
    assert_eq!(nameless.kind(nameless.root()), OpKind::Binding);
    assert_eq!(nameless.name(nameless.root()), None);
    let bare = tree("x ", Start::Binding);
    assert_eq!(bare.name(bare.root()), Some("x"));
    assert_eq!(bare.sign(bare.root()), None);
    assert_eq!(bare.kind(bare.children(bare.root())[0]), OpKind::Missing);
}

#[test]
fn an_open_bracket_says_so_and_ends_with_its_last_part() {
    // The last item is a bracket, but the outer one is open.
    let tree = tree("((1)  ", Start::Input);
    let outer = tree.root();
    assert_eq!(tree.brackets(outer).unwrap().right, None);
    assert_eq!(range(&tree, outer), 0..4);
    let inner = tree.children(outer)[0];
    assert!(tree.brackets(inner).unwrap().right.is_some());
    assert_eq!(range(&tree, inner), 1..4);
}

#[test]
fn a_missing_operand_covers_no_item_and_stands_at_its_hole() {
    let tree = tree("2*(x+ ", Start::Input);
    assert_eq!(tree.kind(tree.root()), OpKind::Binary(BinaryOp::Multiply));
    let group = tree.children(tree.root())[1];
    let sum = tree.children(group)[0];
    let missing = tree.children(sum)[1];
    assert_eq!(tree.kind(missing), OpKind::Missing);
    assert_eq!(range(&tree, missing), 6..6);
    assert_eq!(tree.holes()[0].position.index, 6);
}

#[test]
fn a_character_that_cannot_be_read_stays_out_of_the_tree() {
    for (text, children) in [("1 ! +2", [0..1, 5..6]), ("1)+2", [0..1, 3..4])] {
        let tree = tree(text, Start::Input);
        assert_eq!(tree.kind(tree.root()), OpKind::Binary(BinaryOp::Add));
        assert_eq!(
            ranges(&tree, tree.children(tree.root())),
            children,
            "{text}"
        );
        let &[leaf] = tree.unread() else {
            panic!("{text} has one such character");
        };
        assert_eq!(tree.kind(leaf), OpKind::Invalid);
        assert_eq!(range(&tree, leaf).len(), 1);
    }
}

#[test]
fn a_call_without_arguments_has_no_children() {
    let tree = tree("reals()", Start::RealSet);
    assert_eq!(tree.kind(tree.root()), OpKind::Call);
    assert_eq!(range(&tree, tree.root()), 0..7);
    assert!(tree.children(tree.root()).is_empty());
    assert_eq!(tree.completeness(), Completeness::Complete);
}

#[test]
fn a_node_of_another_tree_is_answered_for_without_a_panic() {
    let large = tree("1+2+3", Start::Input);
    let small = tree("1", Start::Input);
    let foreign = large.root();
    assert_eq!(small.kind(foreign), OpKind::Missing);
    assert_eq!(small.origin(foreign), Origin::Frame);
    assert_eq!(small.name(foreign), None);
    assert!(small.children(foreign).is_empty());
    assert!(small.commas(foreign).is_empty());
}

/// The tree of a formula with templates.
fn tree_of(formula: &str, start: Start) -> OperationTree {
    parse(&read(formula).items(), start)
}

#[test]
fn a_template_is_one_node_over_its_item_and_its_base() {
    // The fraction is 1 with the slots 2 and 3, the superscript 4 with 5.
    let tree = tree_of("2*{x|3}[y+1]", Start::Input);
    let raised = tree.children(tree.root())[1];
    assert_eq!(
        tree.kind(raised),
        OpKind::Template(TemplateKind::Superscript)
    );
    assert_eq!(tree.origin(raised), Origin::Template(NodeId::new(4)));
    assert_eq!(tree.range(raised).map(Fragment::range), Some(2..4));
    assert_eq!(tree.sign(raised).map(Fragment::range), Some(3..4));
    assert_eq!(tree.name(raised), None);
    let &[base, exponent] = tree.children(raised) else {
        panic!("a superscript has its base and its exponent");
    };
    assert_eq!(tree.kind(base), OpKind::Template(TemplateKind::Fraction));
    assert_eq!(tree.range(base).map(Fragment::range), Some(2..3));
    assert_eq!(tree.kind(exponent), OpKind::Binary(BinaryOp::Add));
    let place = tree.range(exponent).unwrap();
    assert_eq!((place.block(), place.range()), (NodeId::new(5), 0..3));
    let slots: Vec<NodeId> = tree
        .children(base)
        .iter()
        .map(|&slot| tree.range(slot).unwrap().block())
        .collect();
    assert_eq!(slots, [NodeId::new(2), NodeId::new(3)]);
}

#[test]
fn a_superscript_binds_tighter_than_a_power_and_groups_from_the_left() {
    let kinds = |formula: &str| {
        let tree = tree_of(formula, Start::Input);
        let children = tree.children(tree.root());
        let kinds: Vec<OpKind> = children.iter().map(|&child| tree.kind(child)).collect();
        (tree.kind(tree.root()), kinds)
    };
    let raised = OpKind::Template(TemplateKind::Superscript);
    assert_eq!(kinds("x[2][3]"), (raised, vec![raised, OpKind::Number]));
    let power = OpKind::Binary(BinaryOp::Power);
    assert_eq!(kinds("2^x[3]"), (power, vec![OpKind::Number, raised]));
    assert_eq!(kinds("-x[2]"), (OpKind::Negate, vec![raised]));
    assert_eq!(
        kinds("[2]"),
        (raised, vec![OpKind::Missing, OpKind::Number])
    );
}

#[test]
fn the_holes_and_the_first_invalid_part_come_from_every_block() {
    let holes = |formula: &str| -> Vec<(HoleKind, u64, usize)> {
        tree_of(formula, Start::Input)
            .holes()
            .iter()
            .map(|hole| (hole.kind, hole.position.block.get(), hole.position.index))
            .collect()
    };
    use HoleKind::{MissingOperand, MissingOperator, MissingRelation, MissingRightBracket};
    assert_eq!(
        holes("{|  }"),
        [(MissingOperand, 2, 0), (MissingOperand, 3, 2)]
    );
    assert_eq!(
        holes("[]"),
        [(MissingOperand, 0, 0), (MissingOperand, 2, 0)]
    );
    assert_eq!(
        holes("+2{(1|x}"),
        [
            (MissingOperand, 0, 0),
            (MissingOperator, 0, 2),
            (MissingRightBracket, 2, 2)
        ]
    );
    // The degree is read before the radicand, and the first value before its
    // condition, which misses its comparison when it holds a value only.
    assert_eq!(
        holes("{rootn:|}"),
        [(MissingOperand, 3, 0), (MissingOperand, 2, 0)]
    );
    assert_eq!(
        holes("{piecewise:||}"),
        [3, 2, 4].map(|slot| (MissingOperand, slot, 0))
    );
    assert_eq!(holes("{piecewise:x|1|2}"), [(MissingRelation, 2, 1)]);
    let invalid = |formula: &str| match tree_of(formula, Start::Input).completeness() {
        Completeness::Invalid(Invalid { kind, fragment }) => {
            (kind, fragment.block().get(), fragment.range())
        }
        other => panic!("{formula} is not invalid: {other:?}"),
    };
    let surplus = InvalidKind::SurplusRightBracket;
    assert_eq!(invalid("{1|2)}+3)"), (surplus, 3, 1..2));
    assert_eq!(invalid("1)+{1|2)}"), (surplus, 0, 1..2));
    // A bracket pairs only in its block.
    assert_eq!(invalid("({1|2)})"), (surplus, 3, 1..2));
    // A slot holds a value, not a condition.
    let condition = InvalidKind::MisplacedCondition;
    assert_eq!(invalid("{x>0|2}"), (condition, 2, 1..2));
    for formula in ["{sqrt:x>0}", "{rootn:x>0|2}", "{abs:x>0}"] {
        assert_eq!(invalid(formula), (condition, 2, 1..2), "{formula}");
    }
    assert_eq!(invalid("{piecewise:x>0|1|x>0}"), (condition, 4, 1..2));
    // The value comes first, although the condition is kept before it.
    assert_eq!(invalid("{piecewise:x>0)|1)|2)}"), (surplus, 3, 1..2));
}

#[test]
fn a_condition_can_start_with_a_template() {
    let state = |formula| tree_of(formula, Start::Condition).completeness();
    assert_eq!(state("{true|2} == x"), Completeness::Complete);
    assert_eq!(state("x[2] > {1|2}"), Completeness::Complete);
    // The word is the whole condition when it is the first token itself.
    for formula in ["true[2] == x", "true/2 == x"] {
        assert!(
            matches!(state(formula), Completeness::Invalid(_)),
            "{formula}"
        );
    }
    let tree = tree_of("{1|2} == {1|2}", Start::Condition);
    let &[left, right] = tree.children(tree.root()) else {
        panic!("a comparison has two sides");
    };
    assert!(tree.starts_condition(left) && !tree.starts_condition(right));
}

#[test]
fn slots_brackets_and_minus_signs_add_up_to_the_depth() {
    let depth = |formula: &str| tree_of(formula, Start::Input).depth();
    assert_eq!(depth("{1|2}"), 1);
    assert_eq!(depth("x[2][3]"), 1);
    assert_eq!(depth("{1|{2|3}}"), 2);
    assert_eq!(depth("(1+{-2|3})"), 3);
    assert_eq!(depth("-{1|2}+{1|{(2)|3}}"), 3);
    assert_eq!(depth("({1|2}"), 2);
    assert_eq!(depth("(1){1|2}"), 1);
    for one in ["{sqrt:1}", "{rootn:1|2}", "{abs:1}", "{piecewise:x>0|1|2}"] {
        assert_eq!(depth(one), 1, "{one}");
    }
    assert_eq!(depth("{piecewise:{abs:x}>0|{rootn:8|-3}|1}"), 3);
}

#[test]
fn trees_are_compared_without_places_and_brackets() {
    let same = |one: &str, other: &str| {
        tree_of(one, Start::Input).same_operations(&tree_of(other, Start::Input))
    };
    for (one, other) in [
        ("{x+1|2}", "(x+1)/2"),
        ("{x|(2)}", "((x))/2"),
        ("{sqrt:x+1}", "sqrt((x+1))"),
        ("{rootn:x|3}", "rootn(x, 3)"),
        ("{abs:-x}", "abs(-x)"),
        ("{piecewise:x>0|{1|x}|2}", "piecewise(x > 0, 1/x, 2)"),
        ("x[2]", "x^2"),
        ("x[2][3]", "(x^2)^3"),
        ("{|2}", "/2"),
        ("{.5|1.}", "0.5/1"),
        ("2{1|3}", "2(1/3)"),
        ("x )", "x)"),
    ] {
        assert!(same(one, other), "{one} and {other}");
    }
    for (one, other) in [
        ("{x|2}", "2/x"),
        ("{sqrt:x}", "abs(x)"),
        ("{sqrt:x}", "x"),
        ("{rootn:x|3}", "rootn(3, x)"),
        ("{rootn:x|2}", "sqrt(x)"),
        ("{piecewise:x>0|1|2}", "piecewise(x > 0, 2, 1)"),
        ("{x|2}", "x^2"),
        ("x[2][3]", "x^2^3"),
        ("x", "y"),
        ("1", "x"),
        ("1.0", "1"),
        ("f(x)", "f(x, x)"),
        ("x)", "x"),
        ("-x", "x"),
    ] {
        assert!(!same(one, other), "{one} and {other}");
    }
}
