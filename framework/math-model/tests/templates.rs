//! Formulas with two-dimensional templates through the public interface: a
//! line of characters is read into templates, written as linear text and read
//! back, over every formula of a bounded size.

mod support;

use std::collections::BTreeSet;

use kosmo_math_model::{
    Completeness, EditBuffer, Item, Items, OperationTree, Position, Snapshot, Start, TemplateKind,
    Writing, linear_text, parse,
};
use support::formulas::{
    FORMULAS_WITH_FUNCTIONS, LEVELS, formulas_with_functions, keys_of_formulas, typed,
};
use support::line;

/// The formulas that have a division, a power or a function, and so a template.
const WITH_TEMPLATES: usize = 8_396;

/// The positions of all blocks of all formulas together.
const POSITIONS: usize = 110_338;

fn tree(snapshot: &Snapshot) -> OperationTree {
    parse(&snapshot.content(), Start::Input)
}

#[test]
fn small_formulas_keep_their_operations_in_templates_and_in_linear_text() {
    let formulas = formulas_with_functions(LEVELS).into_iter();
    let formulas: BTreeSet<String> = formulas.map(|typed| typed.line).collect();
    assert_eq!(formulas.len(), FORMULAS_WITH_FUNCTIONS);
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
        let functions = ["sqrt(", "rootn(", "abs(", "piecewise("];
        let has_function = functions.iter().any(|name| text.contains(name));
        assert_eq!(
            templates,
            has_function || text.contains(['/', '^']),
            "{text}"
        );
        for sign in ['/', '^', ','] {
            assert!(!items.contains(&Item::Char(sign)), "{text}");
        }
        assert!(tree(&formula).same_operations(&tree(&typed)), "{text}");

        let write = |writing| linear_text(&formula.content(), Start::Input, writing).into_text();
        let converted = write(Writing::Converted);
        assert_eq!(read(&converted), Some(formula.clone()), "{text}");
        assert_eq!(write(Writing::Shown), converted, "{text}");
        assert_eq!(write(Writing::Copied), converted, "{text}");
    }
    assert_eq!(with_templates, WITH_TEMPLATES);
}

/// The items of a formula without their identities, each slot in brackets of
/// its own.
fn shape(formula: &Items<'_>) -> String {
    let items = formula.items().iter().map(|item| match *item {
        Item::Char(c) => c.to_string(),
        Item::Template(template, kind) => {
            let slots = formula.slots(template).map(|slot| shape(&slot));
            format!("{{{kind:?}:{}}}", slots.collect::<Vec<_>>().join("|"))
        }
        ref other => format!("{other:?}"),
    });
    items.collect()
}

#[test]
fn the_arrow_keys_pass_every_position_of_every_small_formula() {
    let mut passed = 0;
    let mut formulas = BTreeSet::new();
    for keys in keys_of_formulas(LEVELS).into_iter().map(|typed| typed.line) {
        let mut line = typed(&keys).unwrap();
        formulas.insert(shape(&line.snapshot().content()));
        let end = line.cursor();
        line.move_to_start();
        let mut positions: Vec<Position> = vec![line.cursor()];
        while line.cursor() != end {
            line.move_right();
            positions.push(line.cursor());
        }
        line.move_right();
        assert_eq!(line.cursor(), end, "{keys}");
        for &position in positions.iter().rev() {
            assert_eq!(line.cursor(), position, "{keys}");
            line.move_left();
        }
        assert_eq!(line.cursor(), positions[0], "{keys}");
        let unique: BTreeSet<_> = positions
            .iter()
            .map(|position| (position.block, position.index))
            .collect();
        assert_eq!(unique.len(), positions.len(), "{keys}");
        passed += positions.len();
    }
    let expected = (FORMULAS_WITH_FUNCTIONS, POSITIONS);
    assert_eq!((formulas.len(), passed), expected);
}

#[test]
fn a_selection_from_every_position_of_a_small_formula_can_be_copied_alone() {
    let mut copied = 0;
    for keys in keys_of_formulas(LEVELS).into_iter().map(|typed| typed.line) {
        let mut line = typed(&keys).unwrap();
        let end = line.cursor();
        line.move_to_start();
        loop {
            for extend in [EditBuffer::extend_left, EditBuffer::extend_right] {
                let mut line = line.clone();
                extend(&mut line);
                // There is nothing to the left of the start and to the right of
                // the end.
                let Some(selection) = line.selection() else {
                    continue;
                };
                let (snapshot, selected) = (line.snapshot(), selection.fragment());
                let mut alone = EditBuffer::new();
                alone.insert_fragment(&snapshot, selected).unwrap();
                let selected = snapshot.content_of(selected).unwrap();
                let alone = shape(&alone.snapshot().content());
                assert_eq!(alone, shape(&selected), "{keys}: {selection:?}");
                copied += 1;
            }
            if line.cursor() == end {
                break;
            }
            line.move_right();
        }
    }
    assert_eq!(copied, 2 * (POSITIONS - FORMULAS_WITH_FUNCTIONS));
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
