use super::*;
use crate::{presentation::Form, test_notation};

/// The subtree in one line: what a leaf draws or what a node is, its source and
/// its children in reading order. A bracket that grows has a `⟂`, and another
/// sign that belongs to what comes after it a `›` and to what comes before it a
/// `‹`. A source is a block with a range of its items, or a template.
fn dump(node: &Node) -> String {
    let what = match node.kind() {
        NodeKind::Number(digits) => digits.clone(),
        NodeKind::Identifier(name) => name.drawn().to_owned(),
        NodeKind::Operator(sign) if sign.is_stretchy() => format!("{}⟂", sign.drawn()),
        NodeKind::Operator(sign) => {
            let belongs = match sign.form() {
                Form::Prefix => "›",
                Form::Infix => "",
                Form::Postfix => "‹",
            };
            format!("{}{belongs}", sign.drawn())
        }
        NodeKind::Text(text) => format!("{text:?}"),
        NodeKind::Fraction { .. } => "frac".to_owned(),
        NodeKind::Superscript { .. } => "sup".to_owned(),
        NodeKind::Hole(kind) => match kind {
            HoleKind::EmptyLine => "□line",
            HoleKind::MissingOperand => "□",
            HoleKind::MissingOperator => "□op",
            HoleKind::MissingRelation => "□rel",
            HoleKind::MissingArgument => "□arg",
            HoleKind::MissingRightBracket => "□)",
        }
        .to_owned(),
        other => other.name().to_lowercase(),
    };
    let source = match node.origin() {
        Origin::Fragment(part) if part.is_empty() => {
            format!("@{}:{}", part.block().get(), part.start())
        }
        Origin::Fragment(part) => {
            format!("@{}:{}..{}", part.block().get(), part.start(), part.end())
        }
        Origin::Template(id) => format!("@t{}", id.get()),
        Origin::Frame => String::new(),
    };
    let children: Vec<String> = node.children().map(dump).collect();
    let children = match children.as_slice() {
        [] => String::new(),
        children => format!("[{}]", children.join(" ")),
    };
    what + &source + &children
}

fn drawn(line: &str, start: Start) -> String {
    let written = test_notation::read(line);
    let tree = PresentationTree::of_structure(&written.items(), start);
    tree.map_or_else(|| "too deep".to_owned(), |tree| dump(tree.root()))
}

/// Checks lines, in the notation of `test_notation`, with what they are drawn
/// as when they are read from `start`.
fn check(start: Start, lines: &[(&str, &str)]) {
    for (line, expected) in lines {
        assert_eq!(drawn(line, start), *expected, "{line}");
    }
}

#[test]
fn a_slot_is_a_block_of_its_own() {
    check(
        Start::Input,
        &[
            ("{1|2}", "row@0:0..1[frac@t1[1@2:0..1 2@3:0..1]]"),
            ("{|}", "row@0:0..1[frac@t1[□@2:0 □@3:0]]"),
            (
                "2{1|}",
                "row@0:0..2[2@0:0..1 □op@0:1 frac@t1[1@2:0..1 □@3:0]]",
            ),
            (
                "{ |x }",
                "row@0:0..1[frac@t1[row@2:0..1[\" \"@2:0..1 □@2:1] \
                 row@3:0..2[x@3:0..1 \" \"@3:1..2]]]",
            ),
            (
                "{(1|2}",
                "row@0:0..1[frac@t1[row@2:0..2[(›@2:0..1 1@2:1..2 □)@2:2] 2@3:0..1]]",
            ),
        ],
    );
}

#[test]
fn a_function_with_a_template_is_drawn_as_its_shape() {
    check(
        Start::Input,
        &[
            ("{sqrt:2}", "row@0:0..1[squareroot@t1[2@2:0..1]]"),
            ("{sqrt:}", "row@0:0..1[squareroot@t1[□@2:0]]"),
            // The degree is read before the radicand.
            ("{rootn:8|3}", "row@0:0..1[nthroot@t1[3@3:0..1 8@2:0..1]]"),
            ("{rootn:|}", "row@0:0..1[nthroot@t1[□@3:0 □@2:0]]"),
            ("{abs:x}", "row@0:0..1[row@t1[|⟂ x@2:0..1 |⟂]]"),
            (
                "{abs:-x}+1",
                "row@0:0..3[row@t1[|⟂ row@2:0..2[−›@2:0..1 x@2:1..2] |⟂] +@0:1..2 1@0:2..3]",
            ),
            // Each value stands before its condition.
            (
                "{piecewise:x>0|1|}",
                "row@0:0..1[row@t1[{⟂ table[1@3:0..1 row@2:0..3[x@2:0..1 >@2:1..2 0@2:2..3] \
                 □@4:0 \"otherwise\"]]]",
            ),
        ],
    );
}

#[test]
fn a_superscript_covers_its_base_and_what_stands_between() {
    check(
        Start::Input,
        &[
            ("x[2]", "row@0:0..2[sup@t1[x@0:0..1 2@2:0..1]]"),
            (
                "x [2]",
                "row@0:0..3[sup@t1[row@0:0..2[x@0:0..1 \" \"@0:1..2] 2@2:0..1]]",
            ),
            (
                "(x+1)[2]",
                "row@0:0..6[sup@t1[row@0:0..5[(⟂@0:0..1 x@0:1..2 +@0:2..3 1@0:3..4 )⟂@0:4..5] \
                 2@2:0..1]]",
            ),
            ("[2]", "row@0:0..1[sup@t1[□@0:0 2@2:0..1]]"),
            (
                "1+[2]",
                "row@0:0..3[1@0:0..1 +@0:1..2 sup@t1[□@0:2 2@2:0..1]]",
            ),
        ],
    );
}

#[test]
fn a_base_with_two_dimensions_gets_brackets_that_are_only_drawn() {
    check(
        Start::Input,
        &[
            (
                "{1|2}[x]",
                "row@0:0..2[sup@t4[row@0:0..1[(⟂ frac@t1[1@2:0..1 2@3:0..1] )⟂] x@5:0..1]]",
            ),
            (
                "x[a][b]",
                "row@0:0..3[sup@t3[row@0:0..2[(⟂ sup@t1[x@0:0..1 a@2:0..1] )⟂] b@4:0..1]]",
            ),
            (
                "{piecewise:x|1|2}[2]",
                "row@0:0..2[sup@t5[row@0:0..1[(⟂ row@t1[{⟂ table[1@3:0..1 \
                 row@2:0..1[x@2:0..1 □rel@2:1] 2@4:0..1 \"otherwise\"]] )⟂] 2@6:0..1]]",
            ),
            // A root and bars stand for themselves.
            (
                "{sqrt:x}[2]",
                "row@0:0..2[sup@t3[squareroot@t1[x@2:0..1] 2@4:0..1]]",
            ),
            (
                "{abs:x}[2]",
                "row@0:0..2[sup@t3[row@t1[|⟂ x@2:0..1 |⟂] 2@4:0..1]]",
            ),
            (
                "{1|2} [2]",
                "row@0:0..3[sup@t4[row@0:0..2[row@0:0..1[(⟂ frac@t1[1@2:0..1 2@3:0..1] )⟂] \
                 \" \"@0:1..2] 2@5:0..1]]",
            ),
        ],
    );
}

#[test]
fn operations_of_one_kind_stand_in_one_row() {
    check(
        Start::Input,
        &[
            ("x", "x@0:0..1"),
            (
                "a-b+c",
                "row@0:0..5[a@0:0..1 −@0:1..2 b@0:2..3 +@0:3..4 c@0:4..5]",
            ),
            (
                "a*b/c 2",
                "row@0:0..7[a@0:0..1 ⋅@0:1..2 b@0:2..3 /@0:3..4 c@0:4..5 \" \"@0:5..6 □op@0:6 \
                 2@0:6..7]",
            ),
            (
                "x^y^z",
                "row@0:0..5[x@0:0..1 ^@0:1..2 y@0:2..3 ^@0:3..4 z@0:4..5]",
            ),
            (
                "1<2<3",
                "row@0:0..5[1@0:0..1 <@0:1..2 2@0:2..3 <@0:3..4 3@0:4..5]",
            ),
            (
                "-x*2",
                "row@0:0..4[row@0:0..2[−›@0:0..1 x@0:1..2] ⋅@0:2..3 2@0:3..4]",
            ),
            (
                " x+1 ",
                "row@0:0..5[\" \"@0:0..1 row@0:1..4[x@0:1..2 +@0:2..3 1@0:3..4] \" \"@0:4..5]",
            ),
        ],
    );
}

#[test]
fn names_and_relations_are_drawn_as_they_were_typed() {
    check(
        Start::Input,
        &[
            ("pi<=1", "row@0:0..5[pi@0:0..2 <=@0:2..4 1@0:4..5]"),
            (
                "rootn( 8 , 3 )",
                "row@0:0..14[rootn@0:0..5 row@0:5..14[(⟂@0:5..6 \" \"@0:6..7 8@0:7..8 \
                 \" \"@0:8..9 ,@0:9..10 \" \"@0:10..11 3@0:11..12 \" \"@0:12..13 )⟂@0:13..14]]",
            ),
        ],
    );
}

#[test]
fn a_pair_of_brackets_is_a_row_of_what_it_holds() {
    check(
        Start::Input,
        &[
            (
                "((x))",
                "row@0:0..5[(⟂@0:0..1 row@0:1..4[(⟂@0:1..2 x@0:2..3 )⟂@0:3..4] )⟂@0:4..5]",
            ),
            (
                "sin((x))",
                "row@0:0..8[sin@0:0..3 row@0:3..8[(⟂@0:3..4 \
                 row@0:4..7[(⟂@0:4..5 x@0:5..6 )⟂@0:6..7] )⟂@0:7..8]]",
            ),
            (
                "reals()",
                "row@0:0..7[reals@0:0..5 row@0:5..7[(⟂@0:5..6 □@0:6 )⟂@0:6..7]]",
            ),
        ],
    );
}

#[test]
fn a_left_bracket_alone_does_not_grow_and_its_hole_ends_the_block() {
    check(
        Start::Input,
        &[
            ("(x", "row@0:0..2[(›@0:0..1 x@0:1..2 □)@0:2]"),
            (
                "1+(x  ",
                "row@0:0..6[row@0:0..4[1@0:0..1 +@0:1..2 row@0:2..4[(›@0:2..3 x@0:3..4]] \
                 \"  \"@0:4..6 □)@0:6]",
            ),
            (
                "((1)",
                "row@0:0..4[(›@0:0..1 row@0:1..4[(⟂@0:1..2 1@0:2..3 )⟂@0:3..4] □)@0:4]",
            ),
            (
                "sin(",
                "row@0:0..4[sin@0:0..3 row@0:3..4[(›@0:3..4 □@0:4] □)@0:4]",
            ),
            (
                "rootn(8",
                "row@0:0..7[rootn@0:0..5 row@0:5..7[(›@0:5..6 8@0:6..7 □arg@0:7] □)@0:7]",
            ),
            // The partner of the inner bracket comes before the argument.
            (
                "rootn((8 ",
                "row@0:0..9[rootn@0:0..5 row@0:5..9[(›@0:5..6 row@0:6..8[(›@0:6..7 8@0:7..8] \
                 \" \"@0:8..9 □)@0:9 □arg@0:9] □)@0:9]",
            ),
        ],
    );
    // A call without arguments, so that nothing is missing in its bracket.
    check(
        Start::RealSet,
        &[("reals(", "row@0:0..6[reals@0:0..5 (›@0:5..6 □)@0:6]")],
    );
}

#[test]
fn holes_stand_where_something_is_missing() {
    check(
        Start::Input,
        &[
            ("", "□line@0:0"),
            ("  ", "row@0:0..2[\"  \"@0:0..2 □line@0:2]"),
            ("-", "row@0:0..1[−›@0:0..1 □@0:1]"),
        ],
    );
    check(
        Start::Condition,
        &[
            ("true", "true@0:0..4"),
            ("x", "row@0:0..1[x@0:0..1 □rel@0:1]"),
            ("x>", "row@0:0..2[x@0:0..1 >@0:1..2 □@0:2]"),
            ("x=1", "row@0:0..3[x@0:0..1 =@0:1..2 1@0:2..3 □rel@0:3]"),
            // The bracket comes before the comparison, which stands outside of it.
            (
                " (x",
                "row@0:0..3[\" \"@0:0..1 row@0:1..3[(›@0:1..2 x@0:2..3] □)@0:3 □rel@0:3]",
            ),
            (
                "and((x",
                "row@0:0..6[and@0:0..3 row@0:3..6[(›@0:3..4 \
                 row@0:4..6[row@0:4..6[(›@0:4..5 x@0:5..6] □)@0:6 □rel@0:6] □arg@0:6] □)@0:6]",
            ),
            (
                "and(x>0,y",
                "row@0:0..9[and@0:0..3 row@0:3..9[(›@0:3..4 \
                 row@0:4..7[x@0:4..5 >@0:5..6 0@0:6..7] ,@0:7..8 \
                 row@0:8..9[y@0:8..9 □rel@0:9]] □)@0:9]",
            ),
        ],
    );
    check(
        Start::Binding,
        &[
            ("x", "row@0:0..1[x@0:0..1 □rel@0:1]"),
            ("=2", "row@0:0..2[□@0:0 =@0:0..1 2@0:1..2]"),
            ("x=1", "row@0:0..3[x@0:0..1 =@0:1..2 1@0:2..3]"),
        ],
    );
}

#[test]
fn what_cannot_be_read_is_drawn_where_it_stands() {
    check(
        Start::Input,
        &[
            ("1.2.3+x", "row@0:0..7[\"1.2.3\"@0:0..5 +@0:5..6 x@0:6..7]"),
            (
                "1,2,3",
                "row@0:0..5[1@0:0..1 ,@0:1..2 2@0:2..3 ,@0:3..4 3@0:4..5]",
            ),
            ("1)", "row@0:0..2[1@0:0..1 )‹@0:1..2]"),
            (")2", "row@0:0..2[□@0:0 )‹@0:0..1 □op@0:1 2@0:1..2]"),
            ("=", "row@0:0..1[□@0:0 =@0:0..1 □@0:1]"),
            (
                "1 ! 2",
                "row@0:0..5[1@0:0..1 \" \"@0:1..2 \"!\"@0:2..3 \" \"@0:3..4 □op@0:4 2@0:4..5]",
            ),
        ],
    );
}

#[test]
fn a_formula_with_too_many_superscripts_in_a_chain_has_no_tree() {
    let chain = |count: usize| format!("x{}", "[2]".repeat(count));
    let has_tree = |count| drawn(&chain(count), Start::Input) != "too deep";
    // Each one adds two levels: its own and the brackets of its base.
    assert!(has_tree(255));
    assert!(!has_tree(256));
}
