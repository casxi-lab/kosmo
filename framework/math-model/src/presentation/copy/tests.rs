use super::*;
use crate::display::{Answer, ValueKind};
use crate::version::Versions;
use crate::{NodeId, Origin};

/// A value of the kind `kind` with the display text `text`.
fn answer(
    kind: ValueKind,
    text: &str,
    condition: Option<&str>,
    assumptions: Option<&str>,
) -> DisplayItem {
    let content = Content::Answer(Answer {
        kind,
        text: text.to_string(),
        condition: condition.map(str::to_string),
        assumptions: assumptions.map(str::to_string),
    });
    DisplayItem {
        versions: Versions::default(),
        content,
    }
}

/// The copy of the first `part` in the part of `item` with the role `role`.
fn copied(item: &DisplayItem, role: ResultRole, part: &str) -> Option<CopiedText> {
    let parts = item.parts().unwrap();
    let whole = parts.iter().find(|own| own.role() == role).unwrap();
    let start = whole.block().text().find(part).unwrap();
    let fragment = Fragment::new(NodeId::ROOT, start..start + part.len()).unwrap();
    item.copied_part(ResultRange { role, fragment })
}

/// The start symbol from which the first `part` in the value `text` of the kind
/// `kind` is copied as a formula.
fn start(kind: ValueKind, text: &str, part: &str) -> Option<Start> {
    let copied = copied(
        &answer(kind, text, None, None),
        ResultRole::Value(kind),
        part,
    )
    .unwrap();
    assert_eq!(copied.text(), part);
    copied.start()
}

#[test]
fn an_operand_is_a_formula_with_and_without_its_brackets() {
    let line = "(x + 1)*f(x, y) - x^(-2)/3";
    let term = |part| start(ValueKind::Term, line, part);
    for part in [
        "(x + 1)", "x + 1", "x", "f(x, y)", "y", "x^(-2)", "(-2)", "-2", "x^(-2)/3",
    ] {
        assert_eq!(term(part), Some(Start::Input), "{part}");
    }
    // Signs, the name of a function, its arguments and terms without the rest of
    // their sum or product.
    for part in [
        "+",
        "x +",
        "f",
        "(x, y)",
        "x, y",
        "f(x, y) - x^(-2)",
        "- x^(-2)",
        "(x",
        "x + 1)",
    ] {
        assert_eq!(term(part), None, "{part}");
    }
    // The brackets of a call are not those of its argument.
    assert_eq!(start(ValueKind::Term, "log(x)", "(x)"), None);
    assert_eq!(start(ValueKind::Term, "1234567", "345"), None);
    // The sum of the first two terms is an operand of the longer sum, and that of the
    // last two is not. A product takes its factors first.
    assert_eq!(
        start(ValueKind::Term, "a - b + c", "a - b"),
        Some(Start::Input)
    );
    assert_eq!(start(ValueKind::Term, "a - b + c", "b + c"), None);
    assert_eq!(start(ValueKind::Term, "-2 + x^2", "-2 + x"), None);
}

#[test]
fn a_part_is_read_from_the_start_symbol_of_its_place() {
    let kind = ValueKind::RealSet;
    let line = "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))";
    assert_eq!(start(kind, line, "Iio(0)"), Some(Start::RealSet));
    assert_eq!(start(kind, line, "root(-5 + x^2, 1)"), Some(Start::Input));
    let kind = ValueKind::FieldElement;
    let line = "field_element(field(1 + x^2, 1), -a)";
    assert_eq!(
        start(kind, line, "field(1 + x^2, 1)"),
        Some(Start::NumberField)
    );
    assert_eq!(start(kind, line, "-a"), Some(Start::Input));
    let line = "derivative(y + sin(x), x, 2)";
    let at = line.find(", x").unwrap() + 2;
    let fragment = Fragment::new(NodeId::ROOT, at..at + 1).unwrap();
    let role = ResultRole::Value(ValueKind::Term);
    let item = answer(ValueKind::Term, line, None, None);
    let copy = item.copied_part(ResultRange { role, fragment }).unwrap();
    assert_eq!((copy.text(), copy.start()), ("x", Some(Start::Input)));
    // Without a kind that is read back nothing is a formula.
    assert_eq!(start(ValueKind::Relation, "x < 1", "1"), None);
}

#[test]
fn a_condition_and_a_binding_are_text() {
    let line = "piecewise(and(x > 0, true), x, 1)";
    for part in ["and(x > 0, true)", "x > 0", "true"] {
        assert_eq!(start(ValueKind::Term, line, part), None, "{part}");
    }
    assert_eq!(start(ValueKind::Term, line, "0"), Some(Start::Input));
    let line = "substitute(x + y, y = 2)";
    assert_eq!(start(ValueKind::Term, line, "y = 2"), None);
    assert_eq!(start(ValueKind::Term, line, "2"), Some(Start::Input));
}

#[test]
fn the_whole_value_is_the_whole_result() {
    let kind = ValueKind::FunctionValue;
    let role = ResultRole::Value(kind);
    let (condition, assumptions) = (Some("and(x != 0, y != 0)"), Some("x: real, y: real"));
    let item = answer(kind, "log(x) + y", condition, assumptions);
    let whole = "log(x) + y\ncondition: and(x != 0, y != 0)\nassumptions: x: real, y: real";
    let copy = item.copied().unwrap();
    assert_eq!((copy.text(), copy.start()), (whole, None));
    assert_eq!(copied(&item, role, "log(x) + y"), Some(copy));
    // A part of it stands for itself.
    let copy = copied(&item, role, "log(x)").unwrap();
    assert_eq!((copy.text(), copy.start()), ("log(x)", Some(Start::Input)));
    for (role, part) in [
        (ResultRole::Condition, "and(x != 0, y != 0)"),
        (ResultRole::Condition, "x != 0"),
        (ResultRole::Condition, "x"),
        (ResultRole::Assumptions, "x: real, y: real"),
        (ResultRole::Assumptions, "y: real"),
    ] {
        let copy = copied(&item, role, part).unwrap();
        assert_eq!((copy.text(), copy.start()), (part, None));
    }
    // Without a condition the value is a formula of its kind.
    let item = answer(ValueKind::RealSet, "Icc(0, 1)", None, None);
    assert_eq!(item.copied().unwrap().start(), Some(Start::RealSet));
}

#[test]
fn what_is_not_there_has_no_copy() {
    let item = answer(ValueKind::Term, "x + 1", None, None);
    let role = ResultRole::Value(ValueKind::Term);
    let part = |role, range| {
        let fragment = Fragment::new(NodeId::ROOT, range).unwrap();
        item.copied_part(ResultRange { role, fragment })
    };
    assert!(part(role, 0..5).is_some());
    assert_eq!(part(role, 0..6), None);
    assert_eq!(part(role, 2..2), None);
    assert_eq!(part(ResultRole::Condition, 0..1), None);
    let state = DisplayItem {
        versions: Versions::default(),
        content: Content::State("undefined".to_string()),
    };
    assert_eq!(state.copied(), None);
}

#[test]
fn a_text_that_is_cut_on_the_screen_is_copied_whole() {
    // The value takes one half of the bytes that a result shows, and the condition
    // the other.
    let long = "x + ".repeat(20_000) + "x";
    let condition = format!("{long} > 0");
    let item = answer(ValueKind::FunctionValue, &long, Some(&condition), None);
    let parts = item.parts().unwrap();
    for (part, text) in parts
        .iter()
        .zip([format!("{long}\ncondition: {condition}"), condition.clone()])
    {
        assert!(part.cut_from().is_some());
        let [Origin::Fragment(fragment)] = part.tree().outermost_parts()[..] else {
            panic!("one text");
        };
        let role = part.role();
        let copy = item.copied_part(ResultRange { role, fragment }).unwrap();
        assert_eq!((copy.text(), copy.start()), (&*text, None));
    }
    // The last number that is shown is not the one of the value.
    let long = "x + ".repeat(16_383) + "1234567";
    let role = ResultRole::Value(ValueKind::Term);
    let item = answer(ValueKind::Term, &long, None, None);
    let fragment = Fragment::new(NodeId::ROOT, 65_532..65_536).unwrap();
    let copy = item.copied_part(ResultRange { role, fragment }).unwrap();
    assert_eq!((copy.text(), copy.start()), ("1234", None));
}

#[test]
fn a_formula_that_no_line_can_hold_is_text() {
    // It nests deeper than a line may.
    let deep = "(".repeat(70) + "x" + &")".repeat(70);
    let item = answer(ValueKind::Term, &deep, None, None);
    let copy = item.copied().unwrap();
    assert_eq!((copy.text(), copy.start()), (&*deep, None));
    // Nor is one that is not finished.
    let item = answer(ValueKind::Term, "x+", None, None);
    assert_eq!(item.copied().unwrap().start(), None);
}
