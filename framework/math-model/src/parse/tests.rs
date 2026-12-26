use super::*;
use crate::test_notation;
use crate::{Completeness, Position};

fn items(text: &str) -> Vec<Item> {
    text.chars().map(Item::Char).collect()
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

fn read(text: &str, start: Start) -> OperationTree {
    parse(&Items::of_characters(NodeId::ROOT, &items(text)), start)
}

fn kinds(text: &str) -> Vec<Kind> {
    tokens(&items(text), &chars(text))
        .iter()
        .map(|token| token.kind)
        .collect()
}

/// Whether the characters of `text` need brackets where a value is missing.
fn groups(text: &str) -> bool {
    needs_grouping(&Items::of_characters(NodeId::ROOT, &items(text)))
}

/// Whether a value is missing at `index` of the characters of `text`.
fn needs(text: &str, index: usize) -> bool {
    let block = NodeId::ROOT;
    read(text, Start::Input).needs_operand_at(Position { block, index })
}

fn completeness(text: &str) -> Completeness {
    read(text, Start::Input).completeness()
}

fn depth(text: &str) -> usize {
    read(text, Start::Input).depth()
}

/// The holes of an incomplete line as (kind, index) pairs.
fn holes(text: &str) -> Vec<(HoleKind, usize)> {
    holes_from(text, Start::Input)
}

fn holes_from(text: &str, start: Start) -> Vec<(HoleKind, usize)> {
    match read(text, start).completeness() {
        Completeness::Incomplete(holes) => holes
            .iter()
            .map(|hole| {
                assert_eq!(hole.position.block, NodeId::ROOT);
                (hole.kind, hole.position.index)
            })
            .collect(),
        other => panic!("{text:?} is not incomplete: {other:?}"),
    }
}

/// The kind and item range of the first invalid part of a line.
fn invalid(text: &str) -> (InvalidKind, std::ops::Range<usize>) {
    invalid_from(text, Start::Input)
}

fn invalid_from(text: &str, start: Start) -> (InvalidKind, std::ops::Range<usize>) {
    match read(text, start).completeness() {
        Completeness::Invalid(invalid) => (invalid.kind, invalid.fragment.range()),
        other => panic!("{text:?} is not invalid: {other:?}"),
    }
}

use HoleKind::{
    EmptyLine, MissingArgument, MissingOperand, MissingOperator, MissingRelation,
    MissingRightBracket,
};

const NUMBER: Kind = Kind::Number { valid: true };
const NOT_A_NUMBER: Kind = Kind::Number { valid: false };

#[test]
fn a_number_ends_where_a_letter_or_underscore_starts() {
    assert_eq!(kinds("2x"), [NUMBER, Kind::Name]);
    assert_eq!(kinds("1_000"), [NUMBER, Kind::Name]);
    assert_eq!(kinds("1.x"), [NUMBER, Kind::Name]);
    assert_eq!(kinds("x1_y"), [Kind::Name]);
    assert_eq!(kinds("x.5"), [Kind::Name, NUMBER]);
    assert_eq!(kinds("_"), [Kind::Name]);
}

#[test]
fn a_number_has_at_most_one_point_and_a_digit() {
    for valid in ["1", "12", "1.5", ".5", "1.", "0.25"] {
        assert_eq!(kinds(valid), [NUMBER], "{valid}");
    }
    for not_a_number in [".", "..", "1.2.3", "1..", "..5"] {
        assert_eq!(kinds(not_a_number), [NOT_A_NUMBER], "{not_a_number}");
    }
}

#[test]
fn spaces_only_separate_tokens() {
    let spaced = tokens(&items(" 1 +  x "), &chars(" 1 +  x "));
    let ranges: Vec<_> = spaced.iter().map(|token| token.start..token.end).collect();
    assert_eq!(ranges, [1..2, 3..4, 6..7]);
    assert_eq!(kinds("1 2"), [NUMBER, NUMBER]);
    assert_eq!(kinds("   "), []);
}

#[test]
fn the_holes_of_the_documented_shapes() {
    assert_eq!(holes("1/"), [(MissingOperand, 2)]);
    assert_eq!(holes("+"), [(MissingOperand, 0), (MissingOperand, 1)]);
    assert_eq!(holes("x^"), [(MissingOperand, 2)]);
    assert_eq!(holes("("), [(MissingOperand, 1), (MissingRightBracket, 1)]);
    assert_eq!(holes(""), [(EmptyLine, 0)]);
    assert_eq!(invalid("1)"), (InvalidKind::SurplusRightBracket, 1..2));
}

#[test]
fn a_hole_sits_at_the_token_after_it_or_at_the_line_end() {
    assert_eq!(holes("1 + "), [(MissingOperand, 4)]);
    assert_eq!(holes(" +"), [(MissingOperand, 1), (MissingOperand, 2)]);
    assert_eq!(holes("( )"), [(MissingOperand, 2)]);
    assert_eq!(holes("2 x"), [(MissingOperator, 2)]);
    assert_eq!(holes("( 1 "), [(MissingRightBracket, 4)]);
    assert_eq!(
        holes("((x"),
        [(MissingRightBracket, 3), (MissingRightBracket, 3)]
    );
    assert_eq!(holes("1 ^ "), [(MissingOperand, 4)]);
}

#[test]
fn a_line_of_spaces_is_an_empty_line() {
    assert_eq!(holes("   "), [(EmptyLine, 3)]);
}

#[test]
fn juxtaposition_is_a_missing_operator() {
    assert_eq!(holes("2x"), [(MissingOperator, 1)]);
    assert_eq!(holes("2(x+1)"), [(MissingOperator, 1)]);
    assert_eq!(holes("(x)(y)"), [(MissingOperator, 3)]);
    assert_eq!(holes("1 .5"), [(MissingOperator, 2)]);
    assert_eq!(holes("2^3 4"), [(MissingOperator, 4)]);
}

#[test]
fn calls_and_reserved_names_are_complete_operands() {
    for complete in [
        "f(x)",
        "f (x)",
        "pi",
        "i",
        "undefined",
        "pi(x)",
        "2*sin(x+1)^2",
    ] {
        assert_eq!(completeness(complete), Completeness::Complete, "{complete}");
    }
    assert_eq!(holes("f()"), [(MissingOperand, 2)]);
    assert_eq!(holes("f("), [(MissingOperand, 2), (MissingRightBracket, 2)]);
    assert_eq!(holes("2f(x)"), [(MissingOperator, 1)]);
    assert_eq!(holes("f(x)(y)"), [(MissingOperator, 4)]);
}

#[test]
fn the_forms_of_the_grammar_are_complete() {
    for complete in [
        "1", "x", "1+2*3", "-2^2", "2^-2", "2^3^2", "--2", "1--1", "2*-3+4", "(1+2)*3", " 1 + 2 ",
        ".5", "1.", "1.+.5", "x_1/y",
    ] {
        assert_eq!(completeness(complete), Completeness::Complete, "{complete}");
    }
}

#[test]
fn unary_plus_and_repeated_operators_miss_an_operand() {
    assert_eq!(holes("+1"), [(MissingOperand, 0)]);
    assert_eq!(holes("1++2"), [(MissingOperand, 2)]);
    assert_eq!(holes("^2"), [(MissingOperand, 0)]);
    assert_eq!(holes("1*/2"), [(MissingOperand, 2)]);
}

#[test]
fn malformed_numbers_and_surplus_brackets_are_invalid() {
    assert_eq!(invalid("1.2.3"), (InvalidKind::MalformedNumber, 0..5));
    assert_eq!(invalid("."), (InvalidKind::MalformedNumber, 0..1));
    assert_eq!(invalid("x+.."), (InvalidKind::MalformedNumber, 2..4));
    assert_eq!(invalid(")("), (InvalidKind::SurplusRightBracket, 0..1));
    assert_eq!(invalid("(1))"), (InvalidKind::SurplusRightBracket, 3..4));
}

#[test]
fn an_invalid_part_outweighs_holes_and_the_first_one_is_reported() {
    assert_eq!(invalid("1)+"), (InvalidKind::SurplusRightBracket, 1..2));
    assert_eq!(invalid("(1.2.3"), (InvalidKind::MalformedNumber, 1..6));
    assert_eq!(
        invalid("1)+1.2.3"),
        (InvalidKind::SurplusRightBracket, 1..2)
    );
    assert_eq!(invalid("1.2.3)"), (InvalidKind::MalformedNumber, 0..5));
}

#[test]
fn the_parse_depth_counts_brackets_and_unary_minus_signs() {
    assert_eq!(depth(""), 0);
    assert_eq!(depth("1+2*3"), 0);
    assert_eq!(depth("(1)"), 1);
    assert_eq!(depth("((1)"), 2);
    assert_eq!(depth("(1)(2)"), 1);
    assert_eq!(depth("f(x)"), 1);
    assert_eq!(depth("-1"), 1);
    assert_eq!(depth("--1"), 2);
    assert_eq!(depth("-1-1"), 1);
    assert_eq!(depth("1------1"), 5);
    assert_eq!(depth("-(-(1))"), 4);
    assert_eq!(depth("f(-x)"), 2);
    assert_eq!(depth("-2*-3"), 1);
    assert_eq!(depth("-2x-3"), 1);
    // A missing operator, like `*`, ends the unary minus before it.
    assert_eq!(depth("-2(1)"), 1);
    assert_eq!(depth("-2(-3)"), 2);
    // A right bracket ends the unary minus signs inside it.
    assert_eq!(depth("(-1)+(-1)"), 2);
    assert_eq!(depth("(--1+-1+(((1))))"), 4);
    // The deepest nesting counts, wherever it stands.
    assert_eq!(depth("((1))+(1)"), 2);
}

#[test]
fn exponents_and_operator_chains_add_no_depth() {
    assert_eq!(depth("2^2^2^2^2"), 0);
    assert_eq!(depth("1+1+1+1"), 0);
    // An exponent lies inside the operand of a unary minus before its base.
    assert_eq!(depth("-2^-2^-2"), 3);
    assert_eq!(depth("-(1)^-2"), 2);
}

#[test]
fn surplus_brackets_do_not_lower_the_depth_below_zero() {
    assert_eq!(depth(")))(("), 2);
    assert_eq!(depth("-)-"), 1);
}

#[test]
fn single_operands_need_no_brackets() {
    for single in [
        "x", "12", "1.2.3", "(x+1)", "f(x)", "f()", "f (x+1)", " x ", "((x))", "", "  ",
    ] {
        assert!(!groups(single), "{single:?}");
    }
    for compound in [
        "x+1", "-x", "x^2", "(1)+(2)", "((x)", ")", "+", "f x", "2x", "f(x)(y)", "(x)y", "f)",
        "-(x)", "x-(1)", "2(x)",
    ] {
        assert!(groups(compound), "{compound:?}");
    }
}

#[test]
fn an_operand_is_needed_between_the_tokens_around_a_missing_one() {
    assert!(needs("2*", 2));
    assert!(!needs("2*", 1));
    assert!(needs("2* ", 2) && needs("2* ", 3));
    assert!(needs("*2", 0));
    assert!(!needs("*2", 1));
    assert!(needs("-", 1));
    assert!(needs("x^", 2));
    assert!(needs("( )", 1) && needs("( )", 2));
    assert!(needs("sin( )", 4) && needs("sin( )", 5));
    assert!(!needs("sin( )", 3));
    assert!(!needs("()", 2));
    assert!(!needs("2*x", 2));
    assert!(!needs("", 0));
    assert!(!needs("2x", 1));
    assert!(!needs("rootn(8)", 7));
    // The gap starts at the end of the token before it.
    assert!(!needs("1++2", 1));
    assert!(needs("1++2", 2));
}

#[test]
fn a_comparison_takes_the_equals_sign_after_it() {
    use RelationOp::{Equal, Greater, GreaterOrEqual, Less, LessOrEqual, NotEqual};
    for (text, op) in [
        ("==", Equal),
        ("!=", NotEqual),
        ("<", Less),
        ("<=", LessOrEqual),
        (">", Greater),
        (">=", GreaterOrEqual),
    ] {
        assert_eq!(kinds(text), [Kind::Relation(op)], "{text}");
    }
    assert_eq!(kinds("< ="), [Kind::Relation(Less), Kind::Equals]);
    assert_eq!(kinds("=<"), [Kind::Equals, Kind::Relation(Less)]);
    assert_eq!(kinds("==="), [Kind::Relation(Equal), Kind::Equals]);
    assert_eq!(kinds("! ="), [Kind::Unreadable, Kind::Equals]);
    assert_eq!(kinds("\u{e9};"), [Kind::Unreadable, Kind::Unreadable]);
}

#[test]
fn a_call_that_lacks_arguments_has_a_hole_for_each() {
    assert_eq!(holes("rootn(8)"), [(MissingArgument, 7)]);
    assert_eq!(
        holes("piecewise(x > 0 )"),
        [(MissingArgument, 16), (MissingArgument, 16)]
    );
    assert_eq!(
        holes("rootn()"),
        [(MissingOperand, 6), (MissingArgument, 6)]
    );
    assert_eq!(holes("rootn(,3)"), [(MissingOperand, 6)]);
    assert_eq!(holes("rootn(8,)"), [(MissingOperand, 8)]);
    // Inner brackets end first.
    assert_eq!(
        holes("rootn(sin("),
        [
            (MissingOperand, 10),
            (MissingRightBracket, 10),
            (MissingArgument, 10),
            (MissingRightBracket, 10)
        ]
    );
}

#[test]
fn a_surplus_argument_is_invalid_at_its_comma() {
    assert_eq!(invalid("sin(x, y)"), (InvalidKind::SurplusComma, 5..6));
    assert_eq!(invalid("rootn(x,3,1)"), (InvalidKind::SurplusComma, 9..10));
    assert_eq!(invalid("1, 2"), (InvalidKind::SurplusComma, 1..2));
    assert_eq!(invalid("(x, y)"), (InvalidKind::SurplusComma, 2..3));
    // The number of arguments of an unknown name is not judged.
    for complete in ["f(x, y)", "pi(x, y, 2)", "Icc(0, 1)", "field(x, 1)"] {
        assert_eq!(completeness(complete), Completeness::Complete, "{complete}");
    }
}

#[test]
fn a_condition_stands_only_where_one_is_read() {
    for complete in [
        "piecewise(x > 0, 1, 2)",
        "piecewise(true, 1, 2)",
        "piecewise(not(is_real(x)), 1, 2)",
        "piecewise(and(x > 0, or(y == 1, false), defined(x)), 1, 2)",
        "piecewise(sin(x) > true, 1, 2)",
        "true + 1",
    ] {
        assert_eq!(completeness(complete), Completeness::Complete, "{complete}");
    }
    let misplaced = |range| (InvalidKind::MisplacedCondition, range);
    assert_eq!(invalid("x > 0"), misplaced(2..3));
    assert_eq!(invalid("1 < x < 2"), misplaced(2..3));
    assert_eq!(invalid("not(x > 0)"), misplaced(0..3));
    assert_eq!(invalid("sin(x >= 0)"), misplaced(6..8));
    assert_eq!(invalid("piecewise(1 < x < 2, 1, 2)"), misplaced(16..17));
    assert_eq!(invalid("piecewise((x > 0), 1, 2)"), misplaced(13..14));
    assert_eq!(invalid("piecewise(true + 1 > 0, 1, 2)"), misplaced(15..16));
    assert_eq!(invalid("piecewise(true = 1, 1, 2)"), misplaced(15..16));
    assert_eq!(invalid("piecewise(is_real(x) y, 1, 2)"), misplaced(21..22));
    assert_eq!(
        invalid("piecewise(x == not(y > 0), 1, 2)"),
        misplaced(15..18)
    );
}

#[test]
fn a_condition_without_a_comparison_misses_it() {
    assert_eq!(holes("piecewise(x, 1, 2)"), [(MissingRelation, 11)]);
    assert_eq!(holes("piecewise((true), 1, 2)"), [(MissingRelation, 16)]);
    assert_eq!(
        holes_from("x + ", Start::Condition),
        [(MissingOperand, 4), (MissingRelation, 4)]
    );
    assert_eq!(holes("piecewise(, 1, 2)"), [(MissingOperand, 10)]);
    assert_eq!(holes_from("x >", Start::Condition), [(MissingOperand, 3)]);
    // The line's own hole comes after that of its open bracket.
    assert_eq!(
        holes_from("(x", Start::Condition),
        [(MissingRightBracket, 2), (MissingRelation, 2)]
    );
}

#[test]
fn a_call_of_an_unknown_name_can_be_a_condition() {
    for complete in [
        "piecewise(is_postive(x), 1, 2)",
        "piecewise(f(x, y) > 0, 1, 2)",
        "piecewise(and(f(x), true(y)), 1, 2)",
    ] {
        assert_eq!(completeness(complete), Completeness::Complete, "{complete}");
    }
    // With an operation it is a value, as the call of a function always is.
    assert_eq!(
        holes_from("f(x)+1", Start::Condition),
        [(MissingRelation, 6)]
    );
    assert_eq!(
        holes_from("sin(x)", Start::Condition),
        [(MissingRelation, 6)]
    );
    assert_eq!(holes("piecewise(f(), 1, 2)"), [(MissingOperand, 12)]);
    // Neither a set nor a name can be such a call.
    let from = |start| invalid_from("f(x)", start);
    assert_eq!(from(Start::RealSet), (InvalidKind::UnexpectedToken, 0..1));
    assert_eq!(from(Start::Binding), (InvalidKind::NotAName, 1..2));
}

#[test]
fn a_token_that_is_wrong_in_two_ways_has_the_kind_that_comes_first() {
    use InvalidKind::{
        MalformedNumber, MisplacedCondition, MisplacedEquals, SurplusComma, SurplusRightBracket,
    };
    for (line, start, kind, range) in [
        (
            "derivative(x, y = 1, 1)",
            Start::Input,
            MisplacedEquals,
            16..17,
        ),
        (
            "derivative(x, y > 1, 1)",
            Start::Input,
            MisplacedCondition,
            16..17,
        ),
        (
            "derivative(x, 1.2.3, 1)",
            Start::Input,
            MalformedNumber,
            14..19,
        ),
        ("x , y = 1", Start::Binding, SurplusComma, 2..3),
        ("true 1.2.3", Start::Condition, MalformedNumber, 5..10),
        ("Icc(0, 1))", Start::RealSet, SurplusRightBracket, 9..10),
        ("Icc(0, 1), 2", Start::RealSet, SurplusComma, 9..10),
        ("Icc(0, 1) = 1", Start::RealSet, MisplacedEquals, 10..11),
        ("Icc(0, 1) > 1", Start::RealSet, MisplacedCondition, 10..11),
        ("reals(,)", Start::RealSet, SurplusComma, 6..7),
    ] {
        assert_eq!(invalid_from(line, start), (kind, range), "{line}");
    }
}

#[test]
fn the_start_symbol_decides_whether_a_condition_can_stand() {
    let line = "(x-1)*(x-2) > 0";
    assert_eq!(
        read(line, Start::Condition).completeness(),
        Completeness::Complete
    );
    assert_eq!(invalid(line), (InvalidKind::MisplacedCondition, 12..13));
}

#[test]
fn a_binding_is_a_name_an_equals_sign_and_a_value() {
    for complete in ["x = 2", "x=-y^2", "true = 1", "pi = sin(1)"] {
        assert_eq!(
            read(complete, Start::Binding).completeness(),
            Completeness::Complete,
            "{complete}"
        );
    }
    assert_eq!(
        completeness("substitute(x + y, x = 1, y = 2)"),
        Completeness::Complete
    );
    assert_eq!(holes_from("x", Start::Binding), [(MissingRelation, 1)]);
    assert_eq!(holes_from("x =", Start::Binding), [(MissingOperand, 3)]);
    assert_eq!(holes_from(" = 1", Start::Binding), [(MissingOperand, 1)]);
    let from = |text| invalid_from(text, Start::Binding);
    assert_eq!(from("2 = 1"), (InvalidKind::NotAName, 0..1));
    assert_eq!(from("x+1 = 2"), (InvalidKind::NotAName, 1..2));
    assert_eq!(from("(x) = 2"), (InvalidKind::NotAName, 0..1));
    assert_eq!(from("f(x) = 2"), (InvalidKind::NotAName, 1..2));
    assert_eq!(from("x == 2"), (InvalidKind::MisplacedCondition, 2..4));
    assert_eq!(from("x = 1 = 2"), (InvalidKind::MisplacedEquals, 6..7));
    assert_eq!(from("x = 1 > 2"), (InvalidKind::MisplacedCondition, 6..7));
    assert_eq!(invalid("x = 2"), (InvalidKind::MisplacedEquals, 2..3));
}

#[test]
fn a_name_is_bound_once_in_a_call() {
    assert_eq!(
        invalid("substitute(x, x = 1, y = 2, x = 3)"),
        (InvalidKind::RepeatedName, 28..29)
    );
    assert_eq!(
        completeness("substitute(substitute(x, x = 1), x = 2)"),
        Completeness::Complete
    );
    // An inner call binds names of its own, also those of the outer one.
    assert_eq!(
        completeness("substitute(x, x = substitute(y, x = 1))"),
        Completeness::Complete
    );
    assert_eq!(
        invalid("substitute(x, x = substitute(y, y = 1), x = 2)"),
        (InvalidKind::RepeatedName, 40..41)
    );
}

#[test]
fn the_variable_of_a_derivative_is_a_bare_name() {
    assert_eq!(
        completeness("derivative(x^2, x, 1)"),
        Completeness::Complete
    );
    assert_eq!(
        invalid("derivative(x, x+1, 1)"),
        (InvalidKind::NotAName, 15..16)
    );
    assert_eq!(
        invalid("derivative(x, 2, 1)"),
        (InvalidKind::NotAName, 14..15)
    );
    assert_eq!(
        invalid("derivative(x, f(x), 1)"),
        (InvalidKind::NotAName, 15..16)
    );
}

#[test]
fn the_results_with_a_grammar_of_their_own_have_a_start_symbol() {
    let state = |text, start| read(text, start).completeness();
    for (start, complete) in [
        (Start::RealSet, "reals()"),
        (Start::RealSet, "union()"),
        (Start::RealSet, "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))"),
        (Start::RealSet, "Icc(-1/2, 2)"),
        (Start::NumberField, "field(1 + x^2, 1)"),
        (
            Start::FieldElement,
            "field_element(field(-2 + x^2, 1), -1 + a)",
        ),
    ] {
        assert_eq!(state(complete, start), Completeness::Complete, "{complete}");
    }
    let unexpected = |range| (InvalidKind::UnexpectedToken, range);
    let set = |text| invalid_from(text, Start::RealSet);
    assert_eq!(set("1"), unexpected(0..1));
    assert_eq!(set("Icc"), unexpected(0..3));
    assert_eq!(set("reals(1)"), unexpected(6..7));
    assert_eq!(set("union(reals())"), unexpected(6..11));
    assert_eq!(set("Icc(0, 1) + 1"), unexpected(10..11));
    assert_eq!(
        invalid_from("field_element(x, a)", Start::FieldElement),
        unexpected(14..15)
    );
    assert_eq!(holes_from("Icc(0)", Start::RealSet), [(MissingArgument, 5)]);
}

#[test]
fn a_character_that_no_formula_holds_is_invalid() {
    assert_eq!(invalid("x!"), (InvalidKind::UnreadableCharacter, 1..2));
    assert_eq!(invalid("x ; 1"), (InvalidKind::UnreadableCharacter, 2..3));
    assert_eq!(invalid("!"), (InvalidKind::UnreadableCharacter, 0..1));
}

#[test]
fn a_line_of_many_open_brackets_is_read_without_recursion() {
    let deep = "(-sin(".repeat(20_000);
    assert_eq!(depth(&deep), 60_000);
    let sum = "x+".repeat(30_000);
    assert_eq!(depth(&sum), 0);
}

#[test]
fn single_operands_may_hold_arguments_and_conditions() {
    for single in [
        "rootn(8, 3)",
        "piecewise(x > 0, 1, 2)",
        "rootn(8)",
        "(x > 0)",
        "(1 ! 2)",
    ] {
        assert!(!groups(single), "{single:?}");
    }
    for compound in ["f(x, y)+1", "x!", "rootn(8, 3", "!"] {
        assert!(groups(compound), "{compound:?}");
    }
    // No brackets hold these.
    for more in ["1, 2", "x > 0", "x+1 == 0", "x = 2", "f(x), y"] {
        assert!(!groups(more), "{more:?}");
    }
}

#[test]
fn a_whole_condition_or_binding_needs_no_brackets() {
    assert!(needs("rootn(8, )", 9));
    assert!(needs("piecewise(x > , 1, 2)", 14));
    assert!(!needs("piecewise(, 1, 2)", 10));
    assert!(!needs("substitute(x, )", 14));
    assert!(needs("substitute(x, y = )", 18));
}

#[test]
fn a_template_is_a_token_and_one_operand() {
    let formula = test_notation::read("2x[3]+{1|2}");
    let kinds: Vec<TokenKind> = tokens_of(NodeId::ROOT, formula.items().items())
        .iter()
        .map(|token| token.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            TokenKind::Number,
            TokenKind::Name,
            TokenKind::Template,
            TokenKind::Operator,
            TokenKind::Template
        ]
    );
    for (formula, grouped) in [
        ("{1|2}", false),
        (" {1|} ", false),
        ("x[2]", false),
        ("x[2][3]", false),
        ("{sqrt:x+1}", false),
        ("{rootn:x|3}[2]", false),
        ("{abs:}", false),
        ("{piecewise:x>0|1|2}", false),
        ("x{sqrt:3}", true),
        ("-{abs:x}", true),
        ("-x[2]", true),
        ("2{1|2}", true),
        ("{1|2}+1", true),
        ("{1|2})", true),
    ] {
        let formula = test_notation::read(formula);
        assert_eq!(needs_grouping(&formula.items()), grouped);
    }
}

#[test]
fn a_value_is_needed_in_a_slot_only_beside_something_else() {
    let formula = test_notation::read("{|2*}");
    let tree = parse(&formula.items(), Start::Input);
    let at = |block, index| {
        let block = NodeId::new(block);
        tree.needs_operand_at(Position { block, index })
    };
    assert!(!at(2, 0));
    assert!(at(3, 2) && !at(3, 1));
    assert!(!at(0, 0) && !at(0, 1));
}

#[test]
fn the_condition_of_a_piecewise_value_is_read_as_one() {
    let state = |formula: &str| {
        let formula = test_notation::read(formula);
        parse(&formula.items(), Start::Input).completeness()
    };
    for condition in ["x>0", "true", "and(x>0, y>0)", "is_real(x)", "{1|x} != 2"] {
        let formula = format!("{{piecewise:{condition}|1|2}}");
        assert_eq!(state(&formula), Completeness::Complete, "{formula}");
    }
    for value in ["x+1", "{1|x}", "sin(x)", "{piecewise:x>0|1|2}"] {
        let formula = format!("{{piecewise:{value}|1|2}}");
        let Completeness::Incomplete(holes) = state(&formula) else {
            panic!("{formula} is not incomplete");
        };
        let [hole] = holes[..] else {
            panic!("{formula} has other holes: {holes:?}");
        };
        assert_eq!(hole.kind, HoleKind::MissingRelation, "{formula}");
        assert_eq!(hole.position.block, NodeId::new(2), "{formula}");
    }
    // `true` is a name in the place of a value.
    assert_eq!(
        state("{piecewise:true|true|{sqrt:true}}"),
        Completeness::Complete
    );
}
