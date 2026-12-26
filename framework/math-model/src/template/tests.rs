use std::collections::BTreeSet;

use super::*;

/// A kind that [`TemplateKind::ALL`] lacks does not compile, and neither does
/// one without a row.
#[test]
fn every_kind_has_one_row() {
    let kinds: BTreeSet<String> = TemplateKind::ALL
        .iter()
        .map(|kind| format!("{kind:?}"))
        .collect();
    assert_eq!(kinds.len(), TemplateKind::ALL.len());
    let keys: Vec<char> = TemplateKind::ALL
        .iter()
        .filter_map(|kind| kind.key())
        .collect();
    let different: BTreeSet<char> = keys.iter().copied().collect();
    assert_eq!(different.len(), keys.len());
}

#[test]
fn the_columns_of_a_row_agree() {
    for &kind in TemplateKind::ALL {
        let slots = kind.slots().len();
        let mut order = kind.reading_order().to_vec();
        order.sort_unstable();
        assert_eq!(order, (0..slots).collect::<Vec<_>>(), "{kind:?}");
        assert_eq!(kind.roles().len(), slots, "{kind:?}");
        assert_eq!(kind.row().gives_back.len(), slots, "{kind:?}");
        assert!(!kind.gives_back(slots), "{kind:?} has no such slot");
        // A template has a key or a name, and its linear text has the same.
        let form = kind.linear_form();
        let signs = [form.first, form.next, form.end];
        match (kind.key(), kind.function()) {
            (Some('/'), None) => assert_eq!(signs, ["", "/", ""]),
            (Some('^'), None) => assert_eq!(signs, ["^", "", ""]),
            (None, Some(name)) => assert_eq!(signs, [&format!("{name}("), ", ", ")"]),
            other => panic!("{kind:?}: {other:?}"),
        }
        assert_eq!(
            kind.has_base(),
            kind == TemplateKind::Superscript,
            "{kind:?}"
        );
        let name = kind.function();
        let found = TemplateKind::of_operation(kind.operation(), name);
        assert_eq!(found, Some(kind));
        assert_eq!(TemplateKind::of_operation(OpKind::Name, name), None);
    }
    assert_eq!(TemplateKind::of_operation(OpKind::Call, Some("sin")), None);
    let sum = OpKind::Binary(BinaryOp::Add);
    assert_eq!(TemplateKind::of_operation(sum, None), None);
}

/// A space that is typed after a comma stays the only one.
#[test]
fn a_comma_has_one_space_after_it() {
    let form = TemplateKind::Piecewise.linear_form();
    let space = [Item::Char(' '), Item::Char('x')];
    assert_eq!(form.before(0, &space), "piecewise(");
    assert_eq!(form.before(1, &space), ",");
    assert_eq!(form.before(2, &space[1..]), ", ");
    assert_eq!(form.before(2, &[]), ", ");
}

#[test]
fn the_rows_are_those_of_the_public_table() {
    let rows: Vec<_> = TemplateKind::ALL
        .iter()
        .map(|kind| {
            let slots = kind.roles().iter().map(|role| role.name());
            let order = kind.reading_order().iter();
            (
                kind.key()
                    .map(String::from)
                    .or(kind.function().map(String::from)),
                slots.clone().collect::<Vec<_>>().join(" "),
                order
                    .map(|&slot| kind.roles()[slot].name())
                    .collect::<Vec<_>>()
                    .join(" "),
                kind.row().gives_back,
                kind.slots(),
            )
        })
        .collect();
    let row = |by: &str, slots: &str, order: &str, gives_back, starts| {
        let by = Some(by.to_owned());
        (by, slots.to_owned(), order.to_owned(), gives_back, starts)
    };
    let value = Start::Input;
    assert_eq!(
        rows,
        [
            row(
                "/",
                "numerator denominator",
                "numerator denominator",
                &[true, true][..],
                &[value, value][..]
            ),
            row("^", "exponent", "exponent", &[false], &[value]),
            row("sqrt", "radicand", "radicand", &[true], &[value]),
            row(
                "rootn",
                "radicand degree",
                "degree radicand",
                &[true, true],
                &[value, value]
            ),
            row("abs", "content", "content", &[true], &[value]),
            row(
                "piecewise",
                "condition value otherwise",
                "value condition otherwise",
                &[false, true, true],
                &[Start::Condition, value, value]
            ),
        ]
    );
}
