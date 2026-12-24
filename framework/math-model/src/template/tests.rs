use std::collections::BTreeSet;

use super::*;

/// The number of a kind. A new variant does not compile until it is added
/// here, and then the test below misses it in [`TemplateKind::ALL`].
const fn number(kind: TemplateKind) -> usize {
    match kind {
        TemplateKind::Fraction => 0,
        TemplateKind::Superscript => 1,
    }
}

#[test]
fn every_kind_has_one_row() {
    let numbers: Vec<usize> = TemplateKind::ALL.into_iter().map(number).collect();
    assert_eq!(numbers, (0..TemplateKind::ALL.len()).collect::<Vec<_>>());
    let keys: BTreeSet<char> = TemplateKind::ALL.iter().map(|kind| kind.key()).collect();
    assert_eq!(keys.len(), TemplateKind::ALL.len());
}

#[test]
fn the_columns_of_a_row_agree() {
    for kind in TemplateKind::ALL {
        let slots = kind.slots().len();
        let mut order = kind.reading_order().to_vec();
        order.sort_unstable();
        assert_eq!(order, (0..slots).collect::<Vec<_>>(), "{kind:?}");
        assert_eq!(kind.row().gives_back.len(), slots, "{kind:?}");
        assert!(!kind.gives_back(slots), "{kind:?} has no such slot");
        let sign = match kind.linear_form() {
            LinearForm::Between(sign) => {
                assert_eq!(slots, 2, "{kind:?} has a sign between its slots");
                assert!(!kind.has_base());
                sign
            }
            LinearForm::AfterBase(sign) => {
                assert_eq!(slots, 1, "{kind:?} has one slot after its base");
                assert!(kind.has_base());
                sign
            }
        };
        assert_eq!(sign, kind.key(), "{kind:?}");
    }
}

#[test]
fn the_rows_are_those_of_the_public_table() {
    let rows = TemplateKind::ALL.map(|kind| {
        (
            kind.slots().len(),
            kind.reading_order(),
            kind.key(),
            kind.row().gives_back,
            kind.operation(),
        )
    });
    assert_eq!(
        rows,
        [
            (2, &[0, 1][..], '/', &[true, true][..], BinaryOp::Divide),
            (1, &[0][..], '^', &[false][..], BinaryOp::Power),
        ]
    );
}
