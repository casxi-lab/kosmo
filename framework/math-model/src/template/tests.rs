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
        assert_eq!(Some(sign), kind.key(), "{kind:?}");
    }
}

#[test]
fn the_rows_are_those_of_the_public_table() {
    let rows: Vec<_> = TemplateKind::ALL
        .iter()
        .map(|kind| {
            (
                kind.slots().len(),
                kind.reading_order(),
                kind.key(),
                kind.row().gives_back,
                kind.operation(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                2,
                &[0, 1][..],
                Some('/'),
                &[true, true][..],
                BinaryOp::Divide
            ),
            (1, &[0][..], Some('^'), &[false][..], BinaryOp::Power),
        ]
    );
}
