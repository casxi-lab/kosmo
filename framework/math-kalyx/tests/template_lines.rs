//! Lines with two-dimensional templates: kalyx 0.2.0 reads their linear text,
//! the spans of its errors lead back into the slots, and the text of a value is
//! read back with templates.

mod support;

use std::ops::Range;

use kosmo_math_kalyx::{
    NotConverted, NotReusable, Place, convert, convert_from, map_span, map_span_from, read_back_as,
    read_back_in_templates, read_output_line,
};
use kosmo_math_model::display::{Freshness, ValueKind};
use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{
    Completeness, EditBuffer, Fragment, Item, Items, NodeId, OperationTree, Rejected, Snapshot,
    Start, TemplateKind, parse,
};
use support::random::SplitMix64;
use support::{Checked, eval_line, line, span_field};

#[path = "../../math-model/tests/support/formulas.rs"]
#[allow(dead_code, reason = "each test file uses some of the helpers")]
mod formulas;

/// A line that is typed in two dimensions, with the keys of
/// [`formulas::typed`].
fn typed(keys: &str) -> Checked<Snapshot> {
    Ok(formulas::typed(keys)?.snapshot())
}

/// The node in the subtree of `node` that has an error mark around it.
fn marked(node: &Node) -> Option<&Node> {
    match node.kind() {
        NodeKind::ErrorMark(inside) => Some(inside),
        _ => node.children().find_map(marked),
    }
}

#[test]
fn the_errors_of_kalyx_are_marked_on_the_smallest_part_around_them() -> Checked {
    // `^` that is pasted is a character, and the brackets behind it are around
    // the whole fraction.
    let mut character = EditBuffer::new();
    character.insert_text("2^")?;
    character.insert_template(TemplateKind::Fraction)?;
    character.insert_char('1')?;
    character.move_right();
    character.insert_char('2')?;
    // The line, the span of the error, and the name of the node that is marked
    // with its text.
    let cases = [
        // In a denominator, under a root, in a condition and in a second
        // argument.
        (typed("x/1/0")?, Some(3..6), "Fraction", "1/0"),
        (typed("S1/0")?, Some(5..8), "Fraction", "1/0"),
        (typed("P←1→1/0→>1→2")?, Some(10..13), "Fraction", "1/0"),
        (typed("N←1/0→→8")?, Some(9..12), "Fraction", "1/0"),
        // Without a place it is about the whole line.
        (typed("Sx")?, None, "Row", "sqrt(x)"),
        // Brackets that only the text has are those of the slot in them, or of
        // the template.
        (typed("2^1/2")?, Some(2..7), "Fraction", "1/2"),
        (character.snapshot(), Some(2..7), "Fraction", "1/2"),
        (typed("1/0→^2")?, Some(1..4), "Fraction", "1/0"),
        // The name and the brackets of a function are those of its template.
        (typed("2+N←0→8")?, Some(2..13), "NthRoot", "rootn(8, 0)"),
        (
            typed("1+Aundefined")?,
            Some(6..15),
            "Identifier",
            "undefined",
        ),
        // A power is marked with its base.
        (typed("0^-1→+1")?, Some(0..6), "Superscript", "0^(-1)"),
    ];
    for (line, span, name, text) in cases {
        let converted = convert(&line)?;
        let error = eval_line(&converted)?;
        assert_eq!(span_field(&error)?, span, "{converted}: {error}");
        let tree = PresentationTree::of_structure(&line.content(), Start::Input);
        let tree = tree.ok_or("a tree")?.marked(map_span(&line, span)?);
        let tree = tree.ok_or("a tree with a mark")?;
        let marked = marked(tree.root()).ok_or("a mark")?;
        assert_eq!(marked.kind().name(), name, "{converted}");
        assert_eq!(marked.linear_text(), text, "{converted}");
    }
    Ok(())
}

/// The kinds of the templates of a line, each with its slots in the order of
/// the arguments, between the characters.
fn structure(formula: &Items<'_>) -> String {
    let item = |item: &Item| match *item {
        Item::Char(c) => c.to_string(),
        Item::Template(template, kind) => {
            let slots = formula.slots(template);
            let slots: Vec<String> = slots.map(|slot| structure(&slot)).collect();
            format!("{{{kind:?}:{}}}", slots.join("|"))
        }
        other => format!("{other:?}"),
    };
    formula.items().iter().map(item).collect()
}

/// The block that `path` leads to from the line: the index of a template in
/// its block and the number of a slot, for each level.
fn block(line: &Snapshot, path: &[(usize, usize)]) -> Checked<NodeId> {
    let mut items = line.content();
    for &(index, slot) in path {
        let Some(&Item::Template(template, _)) = items.items().get(index) else {
            return Err(format!("no template at {index}").into());
        };
        items = items.slots(template).nth(slot).ok_or("no such slot")?;
    }
    Ok(items.block())
}

/// The tree of a text that is read as characters.
fn tree(text: &str, start: Start) -> Checked<OperationTree> {
    Ok(parse(&line(text)?.snapshot().content(), start))
}

#[test]
fn the_errors_of_kalyx_lead_into_the_slots() -> Checked {
    /// The keys, the text, the span of the error, the block that it leads to
    /// and the items there.
    type Case<'a> = (
        &'a str,
        &'a str,
        Range<usize>,
        &'a [(usize, usize)],
        Range<usize>,
        &'static str,
    );
    let cases: [Case; 15] = [
        // In a numerator, a denominator and an exponent.
        ("(1/0)→/2", "(1/0)/2", 1..4, &[(0, 0)], 0..1, "1/0"),
        ("1/2/0", "1/(2/0)", 3..6, &[(0, 1)], 0..1, "2/0"),
        ("2^1/0", "2^(1/0)", 3..6, &[(1, 0)], 0..1, "1/0"),
        // A division by zero in the denominator is about the whole fraction.
        (
            "3+(1+1)/x-x",
            "3+(1+1)/(x-x)",
            2..13,
            &[],
            2..3,
            "(1+1)/(x-x)",
        ),
        ("1/1-1→+2", "1/(1-1)+2", 0..7, &[], 0..1, "1/(1-1)"),
        // A power is about its base too, and the error can lie in the base.
        ("0^-1→+1", "0^(-1)+1", 0..6, &[], 0..2, "0^(-1)"),
        ("1/0→^2", "(1/0)^2", 1..4, &[], 0..1, "(1/0)"),
        // The brackets are around the inner power, not around its base alone.
        ("log(0)^2→^3", "(log(0)^2)^3", 1..7, &[], 0..6, "log(0)"),
        // In every slot of the templates of the functions, and about a whole
        // one.
        ("S1/0", "sqrt(1/0)", 5..8, &[(0, 0)], 0..1, "1/0"),
        ("N←1/0→→8", "rootn(8, 1/0)", 9..12, &[(0, 1)], 0..1, "1/0"),
        ("1+A1/0", "1+abs(1/0)", 6..9, &[(2, 0)], 0..1, "1/0"),
        (
            "P←1→1/0→>1→2",
            "piecewise(1/0>1, 1, 2)",
            10..13,
            &[(0, 0)],
            0..1,
            "1/0",
        ),
        (
            "P←1/0→→x>0→2",
            "piecewise(x>0, 1/0, 2)",
            15..18,
            &[(0, 1)],
            0..1,
            "1/0",
        ),
        (
            "P←1→x>0→1/0",
            "piecewise(x>0, 1, 1/0)",
            18..21,
            &[(0, 2)],
            0..1,
            "1/0",
        ),
        ("2+N←0→8", "2+rootn(8, 0)", 2..13, &[], 2..3, "rootn(8, 0)"),
    ];
    for (keys, text, span, path, items, shown) in cases {
        let snapshot = typed(keys)?;
        assert_eq!(convert(&snapshot)?, text, "{keys}");
        let error = eval_line(text)?;
        assert_eq!(span_field(&error)?, Some(span.clone()), "{keys}: {error}");
        let expected = Fragment::new(block(&snapshot, path)?, items).ok_or("a forward range")?;
        assert_eq!(
            map_span(&snapshot, Some(span))?,
            Place::Fragment(expected),
            "{keys}"
        );
        // What the error says counts the characters of the line, not its items.
        let start = text.find(shown).ok_or("a part of the text")?;
        let line = format!("{error}\n");
        let item = read_output_line(line.as_bytes(), Versions::default(), &snapshot);
        let said = item.render(Freshness::Current);
        let place = format!(" at items {start}..{}", start + shown.len());
        assert!(said.ends_with(&place), "{keys}: {said}");
    }
    Ok(())
}

#[test]
fn the_templates_of_the_functions_are_converted_and_read_back_the_same() -> Checked {
    // The keys, the text and what kalyx makes of it.
    for (keys, text, output) in [
        ("S4", "sqrt(4)", "value\t0\t0\t0\t2"),
        ("N←3→8", "rootn(8, 3)", "value\t0\t0\t0\t2"),
        ("A-3", "abs(-3)", "value\t0\t0\t0\t3"),
        (
            "P←2→1>0→3",
            "piecewise(1>0, 2, 3)",
            "value\t0\t0\t0\tpiecewise(1 > 0, 2, 3)",
        ),
        // Each in a fraction.
        ("S4→/2", "sqrt(4)/2", "value\t0\t0\t0\t1"),
        ("6/N←3→8", "6/rootn(8, 3)", "value\t0\t0\t0\t3"),
        ("A-3→/2", "abs(-3)/2", "value\t0\t0\t0\t3/2"),
        (
            "P←2→1>0→3→/2",
            "piecewise(1>0, 2, 3)/2",
            "value\t0\t0\t0\t1/2*piecewise(1 > 0, 2, 3)",
        ),
        // Each in a superscript, of which kalyx needs to know the value.
        ("2^S4", "2^sqrt(4)", "value\t0\t0\t0\t4"),
        ("2^N←3→8", "2^rootn(8, 3)", "value\t0\t0\t0\t4"),
        ("2^A-3", "2^abs(-3)", "value\t0\t0\t0\t8"),
        (
            "2^P←2→1>0→3",
            "2^piecewise(1>0, 2, 3)",
            "error\t0\t0\t0\tNonIntegerExponent\t2..22\t-\t-\t-\t-\tan exponent is an integer constant",
        ),
        // A fraction in every slot, and each as a base.
        ("S1/4", "sqrt(1/4)", "value\t0\t0\t0\t1/2"),
        ("N←6/2→→1/8", "rootn(1/8, 6/2)", "value\t0\t0\t0\t1/2"),
        ("A1/4", "abs(1/4)", "value\t0\t0\t0\t1/4"),
        (
            "P←1/2→→1/2→>0→1/3",
            "piecewise(1/2>0, 1/2, 1/3)",
            "value\t0\t0\t0\tpiecewise(1/2 > 0, 1/2, 1/3)",
        ),
        ("S4→^2", "sqrt(4)^2", "value\t0\t0\t0\t4"),
    ] {
        let snapshot = typed(keys)?;
        assert_eq!(convert(&snapshot)?, text, "{keys}");
        assert_eq!(eval_line(text)?, output, "{keys}");
        let back = read_back_in_templates(ValueKind::Term, text)?;
        let [typed, back] = [&snapshot, &back].map(|line| structure(&line.content()));
        assert_eq!(back, typed, "{keys}");
    }
    Ok(())
}

#[test]
fn a_span_is_one_of_the_text_from_the_same_start_symbol() -> Checked {
    // As a condition the line has a pair of brackets more.
    let condition = typed("true/2→ == y")?;
    let text = convert_from(&condition, Start::Condition)?;
    assert_eq!(text, "(true/2) == y");
    let root = condition.root();
    let denominator = block(&condition, &[(0, 1)])?;
    for (span, block, items) in [
        (12..13, root, 5..6),
        (6..7, denominator, 0..1),
        (0..8, root, 0..1),
    ] {
        let place = Fragment::new(block, items).ok_or("a forward range")?;
        assert_eq!(
            map_span_from(&condition, Start::Condition, Some(span))?,
            Place::Fragment(place)
        );
    }
    let outside = map_span(&condition, Some(12..13)).map_err(|outside| outside.len);
    assert_eq!(outside, Err(11));
    Ok(())
}

#[test]
fn a_value_is_read_back_with_templates() -> Checked {
    for (kind, text) in [
        (ValueKind::Term, "1/2"),
        (ValueKind::Term, "-1/2*x^2 + sin(x/2)"),
        // kalyx writes `1/pi` this way, and it is read as it is written.
        (ValueKind::Term, "pi^(-1)"),
        (ValueKind::Term, "x^(x)^(x)"),
        (ValueKind::Term, "(x)^((x))"),
        (ValueKind::Term, "sqrt(3/4)"),
        (ValueKind::Term, "rootn(1 + x, 3)*abs(x)"),
        (ValueKind::Term, "1/2*piecewise(and(x > 0, x/2 < 1), 2, 3)"),
        (ValueKind::RealSet, "Icc(-sqrt(2), rootn(2, 3))"),
        (ValueKind::RealSet, "union(Iio(1/2), Ioi(2^3))"),
        (ValueKind::NumberField, "field(x^2 - 2, 1)"),
    ] {
        let start = kind.start().ok_or("the kind is read back")?;
        let snapshot = read_back_in_templates(kind, text)?;
        let read = parse(&snapshot.content(), start);
        assert_eq!(read.completeness(), Completeness::Complete, "{text}");
        assert!(read.same_operations(&tree(text, start)?), "{text}");
        // What it converts to has the same operations again.
        let written = convert_from(&snapshot, start)?;
        assert!(read.same_operations(&tree(&written, start)?), "{written}");
        // No division and no power is left as a character.
        let characters = Fragment::new(snapshot.root(), 0..snapshot.items().len());
        let items = snapshot.items_of(characters.ok_or("a forward range")?);
        let items = items.ok_or("the whole line")?;
        assert!(!items.contains(&Item::Char('/')), "{text}");
        assert!(!items.contains(&Item::Char('^')), "{text}");
        // And no function that has a template as its name.
        let named = structure(&snapshot.content());
        for name in ["sqrt(", "rootn(", "abs(", "piecewise("] {
            assert!(!named.contains(name), "{text}");
        }
        // The other way of reading a value back stays as it was.
        let plain = read_back_as(kind, text)?;
        assert_eq!(convert_from(&plain, start)?, text);
    }
    Ok(())
}

#[test]
fn a_text_that_is_not_complete_is_not_reusable_with_templates() {
    let read = |kind, text| read_back_in_templates(kind, text).map(|_| ());
    let factors = ValueKind::Factorization;
    assert_eq!(read(factors, "1/2"), Err(NotReusable::Kind(factors)));
    assert_eq!(
        read(ValueKind::Term, "1;2"),
        Err(NotReusable::Rejected(Rejected::Character(';')))
    );
    assert!(matches!(
        read(ValueKind::Term, "1/"),
        Err(NotReusable::NotComplete(NotConverted::Incomplete(holes))) if holes.len() == 1
    ));
    assert!(matches!(
        read(ValueKind::Term, "1/2)"),
        Err(NotReusable::NotComplete(NotConverted::Invalid(_)))
    ));
    // The start symbol is that of the kind: a fraction is no set.
    assert!(matches!(
        read(ValueKind::RealSet, "1/2"),
        Err(NotReusable::NotComplete(NotConverted::Invalid(_)))
    ));
    // 65 fractions, one in the other, nest too deep, whatever is in brackets.
    let nested = format!("{}1{}", "1/(".repeat(65), ")".repeat(65));
    assert_eq!(
        read(ValueKind::Term, &nested),
        Err(NotReusable::Rejected(Rejected::TooDeep))
    );
}

/// Types a random complete value of at most `depth` levels at the cursor, with
/// divisions and powers both as templates and as characters.
fn type_value(line: &mut EditBuffer, random: &mut SplitMix64, depth: usize) -> Checked {
    const OPERATORS: [&str; 7] = ["+", "-", "*", "/", "^", " + ", "*-"];
    match if depth == 0 { 0 } else { random.below(8) } {
        0 | 1 => type_operand(line, random, 0)?,
        2 => {
            line.insert_char('-')?;
            type_value(line, random, depth - 1)?;
        }
        3 | 4 => {
            type_value(line, random, depth - 1)?;
            line.insert_text(OPERATORS[random.below(OPERATORS.len())])?;
            type_value(line, random, depth - 1)?;
        }
        _ => type_operand(line, random, depth)?,
    }
    Ok(())
}

/// Types a random single operand.
fn type_operand(line: &mut EditBuffer, random: &mut SplitMix64, depth: usize) -> Checked {
    const LEAVES: [&str; 8] = ["x", "y", "2", "10", ".5", "3.", "pi", "true"];
    match if depth == 0 { 0 } else { random.below(11) } {
        0 => line.insert_text(LEAVES[random.below(LEAVES.len())])?,
        1 => {
            line.insert_char('(')?;
            type_value(line, random, depth - 1)?;
            line.insert_char(')')?;
        }
        2 => {
            line.insert_text("sin(")?;
            type_value(line, random, depth - 1)?;
            line.insert_char(')')?;
        }
        3 => {
            line.insert_text("piecewise(")?;
            type_value(line, random, depth - 1)?;
            line.insert_text(" >= ")?;
            type_value(line, random, depth - 1)?;
            line.insert_text(", 1, ")?;
            type_value(line, random, depth - 1)?;
            line.insert_char(')')?;
        }
        4 | 5 => {
            line.insert_template(TemplateKind::Fraction)?;
            type_value(line, random, depth - 1)?;
            line.move_right();
            type_value(line, random, depth - 1)?;
            line.move_right();
        }
        what @ (6 | 7) => {
            let one = [TemplateKind::SquareRoot, TemplateKind::Absolute];
            line.insert_template(one[what - 6])?;
            type_value(line, random, depth - 1)?;
            line.move_right();
        }
        8 => {
            // The cursor starts in the radicand, which the degree is before.
            line.insert_template(TemplateKind::NthRoot)?;
            line.move_left();
            type_value(line, random, depth - 1)?;
            line.move_right();
            type_value(line, random, depth - 1)?;
            line.move_right();
        }
        9 => {
            // The cursor starts in the condition, which the value is before.
            line.insert_template(TemplateKind::Piecewise)?;
            line.move_left();
            type_value(line, random, depth - 1)?;
            line.move_right();
            type_value(line, random, depth - 1)?;
            line.insert_text(" >= ")?;
            type_value(line, random, depth - 1)?;
            line.move_right();
            type_value(line, random, depth - 1)?;
            line.move_right();
        }
        _ => {
            type_operand(line, random, depth - 1)?;
            line.insert_template(TemplateKind::Superscript)?;
            type_value(line, random, depth - 1)?;
            line.move_right();
        }
    }
    Ok(())
}

/// How many items all blocks of a formula have together.
fn count(formula: &Items<'_>) -> usize {
    let slots = formula.items().iter().map(|item| match *item {
        Item::Template(template, _) => {
            let slots = formula.slots(template);
            slots.map(|slot| count(&slot)).sum::<usize>()
        }
        _ => 0,
    });
    formula.items().len() + slots.sum::<usize>()
}

#[test]
fn random_formulas_keep_their_operations_in_the_converted_text() -> Checked {
    let mut random = SplitMix64::new(0x6b6f_736d_6f5f_3034);
    let (mut lines, mut with_templates) = (0, 0);
    while lines < 10_000 {
        let mut line = EditBuffer::new();
        type_value(&mut line, &mut random, 4)?;
        let snapshot = line.snapshot();
        let read = parse(&snapshot.content(), Start::Input);
        let text = match convert(&snapshot) {
            Ok(text) => text,
            // `true` or `false` at the start of a condition is all of it.
            Err(NotConverted::Invalid(_)) => continue,
            Err(other) => return Err(other.into()),
        };
        lines += 1;
        assert!(text.len() <= 7 * count(&snapshot.content()), "{text}");
        let back = tree(&text, Start::Input)?;
        assert_eq!(back.completeness(), Completeness::Complete, "{text}");
        assert!(read.same_operations(&back), "{text}");
        let again = read_back_in_templates(ValueKind::Term, &text)?;
        let again = parse(&again.content(), Start::Input);
        assert!(read.same_operations(&again), "{text}");
        let is_template = |item: &Item| matches!(item, Item::Template(..));
        with_templates += usize::from(line.items().iter().any(is_template));
    }
    assert!(with_templates > 3_000, "{with_templates}");
    Ok(())
}
