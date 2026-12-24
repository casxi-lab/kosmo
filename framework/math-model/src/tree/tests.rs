use super::*;
use crate::parse;

/// The tree of `text` from `start`.
fn tree(text: &str, start: Start) -> OperationTree {
    let items: Vec<Item> = text.chars().map(Item::Char).collect();
    let content = Items {
        block: NodeId::ROOT,
        items: &items,
    };
    parse(&content, start)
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
