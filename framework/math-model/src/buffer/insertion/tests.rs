use super::*;
use crate::test_notation::{expand, read, write};
use crate::version::SourceVersion;
use crate::{Completeness, MAX_ITEMS};

/// A buffer with a formula, in which `@` is the cursor and `#` the other end
/// of the selection.
fn buffer(formula: &str) -> EditBuffer {
    let formula = read(&expand(formula));
    EditBuffer {
        structure: formula.structure,
        cursor: formula.cursor.unwrap(),
        anchor: formula.anchor.map(|anchor| anchor.index),
        version: SourceVersion::default(),
    }
}

/// What `insertion` makes of a formula, in one edit that can be taken back.
fn after(formula: &str, insertion: Insertion) -> String {
    let start = buffer(formula);
    let mut line = start.clone();
    line.insert(insertion).unwrap();
    assert_eq!(line.version().get(), 1, "{formula}: {insertion:?}");
    assert_eq!(line.selection(), None, "{formula}: {insertion:?}");
    let written = write(line.structure.content(), line.cursor, line.anchor);
    assert_eq!(line.restore(&start.state()), Ok(true));
    assert_eq!(line.state(), start.state(), "{formula}: {insertion:?}");
    written
}

#[test]
fn each_function_goes_in_with_its_arguments_empty() {
    for (name, expected) in [
        ("sin", "sin(@)"),
        ("cos", "cos(@)"),
        ("tan", "tan(@)"),
        ("asin", "asin(@)"),
        ("acos", "acos(@)"),
        ("atan", "atan(@)"),
        ("exp", "exp(@)"),
        ("log", "log(@)"),
        ("sqrt", "{sqrt:@}"),
        ("abs", "{abs:@}"),
        ("rootn", "{rootn:@|}"),
        ("root", "root(@, )"),
        ("croot", "croot(@, )"),
        ("piecewise", "{piecewise:@||}"),
        ("derivative", "derivative(@, , )"),
        ("substitute", "substitute(@, )"),
        // A name that the model does not know has one argument.
        ("f", "f(@)"),
    ] {
        assert_eq!(after("@", Insertion::Function(name)), expected, "{name}");
    }
}

#[test]
fn what_is_selected_becomes_the_first_argument() {
    for (before, name, expected) in [
        // The only argument is full, so the cursor is at its end.
        ("2*#x+1@", "sin", "2*sin(x+1@)"),
        // The next argument without content, whichever end is the cursor.
        ("#x^2-2@", "root", "root(x^2-2, @)"),
        ("@x^2-2#", "root", "root(x^2-2, @)"),
        ("#x@", "derivative", "derivative(x, @, )"),
        ("#x@", "rootn", "{rootn:x|@}"),
        // Spaces are no content, and the cursor goes behind them as in a slot.
        ("1+#  @", "root", "1+root(  @, )"),
        // Templates go along with their content.
        ("#{1|2}+x[2]@", "log", "log({1|2}+x[2]@)"),
        // Inside a slot.
        ("{1|#x@}", "cos", "{1|cos(x@)}"),
    ] {
        let name = Insertion::Function(name);
        assert_eq!(after(before, name), expected, "{before}");
    }
}

#[test]
fn a_selection_whose_brackets_do_not_pair_is_no_argument() {
    for before in ["(#x)@", "#(x@)", "#)(@"] {
        let start = buffer(before);
        for name in ["sin", "root"] {
            let mut line = start.clone();
            let result = line.insert(Insertion::Function(name));
            assert_eq!(result, Err(Rejected::UnpairedBracket), "{before}");
            assert_eq!(line, start, "{before}");
        }
    }
}

#[test]
fn a_name_does_not_run_into_what_stands_beside_it() {
    for (before, insertion, expected) in [
        ("x@", Insertion::Function("sin"), "x sin(@)"),
        ("2@", Insertion::Function("sin"), "2 sin(@)"),
        ("x_@", Insertion::Function("sin"), "x_ sin(@)"),
        ("x @", Insertion::Function("sin"), "x sin(@)"),
        ("2*@", Insertion::Function("sin"), "2*sin(@)"),
        // The right bracket keeps what follows apart.
        ("@x", Insertion::Function("sin"), "sin(@)x"),
        ("x#y@", Insertion::Function("sin"), "x sin(y@)"),
        ("{1|2}@", Insertion::Function("sin"), "{1|2}sin(@)"),
        ("x@", Insertion::Name("pi"), "x pi@"),
        ("@x", Insertion::Name("pi"), "pi@ x"),
        ("2@x", Insertion::Name("pi"), "2 pi@ x"),
        ("2*@*x", Insertion::Name("pi"), "2*pi@*x"),
        ("@[2]", Insertion::Name("i"), "i@[2]"),
    ] {
        assert_eq!(after(before, insertion), expected, "{before}");
    }
}

#[test]
fn a_name_takes_the_place_of_the_selection() {
    assert_eq!(after("2*#x+1@", Insertion::Name("pi")), "2*pi@");
    assert_eq!(after("@", Insertion::Name("i")), "i@");
}

#[test]
fn a_template_goes_in_as_its_own_method_puts_it() {
    for &kind in TemplateKind::ALL {
        for before in ["@", "#x+1@", "2*@"] {
            let mut line = buffer(before);
            line.insert_template(kind).unwrap();
            let expected = write(line.structure.content(), line.cursor, line.anchor);
            assert_eq!(after(before, Insertion::Template(kind)), expected);
        }
    }
}

#[test]
fn an_insertion_beyond_a_limit_changes_nothing() {
    // `sin()` has five characters.
    for (room, fits) in [(5, true), (4, false)] {
        let mut line = EditBuffer::new();
        line.insert_text(&" ".repeat(MAX_ITEMS - room)).unwrap();
        let start = line.clone();
        let result = line.insert(Insertion::Function("sin"));
        if fits {
            assert_eq!(result, Ok(()));
            assert!(matches!(line.completeness(), Completeness::Incomplete(_)));
        } else {
            assert_eq!((result, line), (Err(Rejected::TooManyItems), start));
        }
    }
    // The brackets of a call count as one level.
    for (levels, fits) in [(63, true), (64, false)] {
        let mut line = EditBuffer::new();
        line.insert_text(&"(".repeat(levels)).unwrap();
        let start = line.clone();
        let result = line.insert(Insertion::Function("sin"));
        if fits {
            assert_eq!(result, Ok(()));
        } else {
            assert_eq!((result, line), (Err(Rejected::TooDeep), start));
        }
    }
}
