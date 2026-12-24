//! Formulas with two-dimensional templates through the public interface: a
//! line of characters is read into templates, written as linear text and read
//! back, over every formula of a bounded size.

mod support;

use std::collections::BTreeSet;

use kosmo_math_model::{
    Completeness, Item, OperationTree, Snapshot, Start, TemplateKind, Writing, linear_text, parse,
};
use support::line;
use support::small_formulas::{FORMULAS, small_formulas};

/// The formulas that have a division or a power, and so a template.
const WITH_TEMPLATES: usize = 2120;

fn tree(snapshot: &Snapshot) -> OperationTree {
    parse(&snapshot.content(), Start::Input)
}

#[test]
fn small_formulas_keep_their_operations_in_templates_and_in_linear_text() {
    let formulas = small_formulas();
    assert_eq!(formulas.len(), FORMULAS);
    assert_eq!(formulas.iter().collect::<BTreeSet<_>>().len(), FORMULAS);
    let read = |text: &str| Snapshot::read_templates(text, Start::Input).unwrap();
    let mut with_templates = 0;
    for text in &formulas {
        let typed = line(text).unwrap().snapshot();
        assert_eq!(typed.completeness(), Completeness::Complete, "{text}");
        let formula = read(text).unwrap();
        // A template lies in the line itself or in a slot of one that does.
        let items = formula.items();
        let templates = items.iter().any(|item| matches!(item, Item::Template(..)));
        with_templates += usize::from(templates);
        assert_eq!(templates, text.contains(['/', '^']), "{text}");
        assert!(!items.contains(&Item::Char('/')), "{text}");
        assert!(!items.contains(&Item::Char('^')), "{text}");
        assert!(tree(&formula).same_operations(&tree(&typed)), "{text}");

        let write = |writing| linear_text(&formula.content(), Start::Input, writing).into_text();
        let converted = write(Writing::Converted);
        assert_eq!(read(&converted), Some(formula.clone()), "{text}");
        assert_eq!(write(Writing::Shown), converted, "{text}");
        assert_eq!(write(Writing::Copied), converted, "{text}");
    }
    assert_eq!(with_templates, WITH_TEMPLATES);
}

#[test]
fn a_part_of_a_formula_is_written_alone() {
    let formula = Snapshot::read_templates("x+(y+1)/2^z", Start::Input);
    let formula = formula.unwrap().unwrap();
    let [.., Item::Template(fraction, TemplateKind::Fraction)] = *formula.items() else {
        panic!("the line ends with a fraction");
    };
    let write = |items| linear_text(&items, Start::Input, Writing::Copied).into_text();
    let slots: Vec<String> = formula.content().slots(fraction).map(write).collect();
    assert_eq!(slots, ["y+1", "2^z"]);
    assert_eq!(write(formula.content()), "x+(y+1)/2^z");
}
