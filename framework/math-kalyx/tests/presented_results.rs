//! Results in two dimensions: the value that kalyx 0.2.0 computes for a
//! request, with its condition and its assumptions, becomes blocks of
//! characters and trees. Values of every kind are computed: seven kinds have a
//! structure, and the other 16 are one text and one row of characters. Every
//! number, name and text that is taken from the output line says where it
//! stands there. The line of a value of five of the seven kinds is typed again,
//! and kalyx takes it for the same value.

mod support;

use kalyx::coefficient::CoefficientRing;
use kalyx::command::{Answer, serialize};
use kalyx::syntax::{parse_field_element, parse_number_field};
use kalyx::{Evidence, Limits, Request, Settled, execute};
use kosmo_math_kalyx::{NotReusable, convert_from, read_back, read_back_as, read_output_line};
use kosmo_math_model::display::{Content, DisplayItem, Freshness, MAX_DISPLAY_BYTES, ValueKind};
use kosmo_math_model::presentation::{
    CharacterGrid, Charset, Elided, Node, NodeKind, Opened, ResultPart, ResultRole, shorten_value,
};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{MAX_INSERT_BYTES, Origin, Rejected};
use support::values::{Computed, VALUES, output_line, output_of, request};
use support::{Checked, TOO_LONG, answers, context, line, wide};

/// What an output line shows. Its request has the versions 0, and no error is
/// among these lines, so the snapshot does not matter.
fn shown(output: &[u8]) -> Checked<DisplayItem> {
    let snapshot = line("x")?.snapshot();
    Ok(read_output_line(output, Versions::default(), &snapshot))
}

/// What kalyx 0.2.0 answers to `request` under its default limits.
fn computed(request: &Request) -> Checked<DisplayItem> {
    let mut context = context(Limits::new());
    let outcome = execute(request, &mut context);
    shown(&serialize(&outcome, &mut context)?)
}

/// The characters of the block that `node` shows.
fn text_of<'a>(part: &'a ResultPart, node: &Node) -> Checked<&'a str> {
    match node.origin() {
        Origin::Fragment(items) => Ok(part.block().text_of(items).ok_or("items of the block")?),
        origin => Err(format!("no items: {origin:?}").into()),
    }
}

/// Checks that a number, a name and a text at `node` or below it are the
/// characters that their origins name, and gives how many there are.
fn written(part: &ResultPart, node: &Node) -> Checked<usize> {
    let written = match node.kind() {
        NodeKind::Number(digits) => digits,
        NodeKind::Identifier(name) => name.written(),
        NodeKind::Text(text) if node.origin() != Origin::Frame => text,
        _ => {
            return node
                .children()
                .try_fold(0, |sum, child| Ok(sum + self::written(part, child)?));
        }
    };
    assert_eq!(text_of(part, node)?, written);
    Ok(1)
}

/// The parts of `item`, after a check of each: its text is that of its line,
/// its root shows the whole text, and so do its leaves their characters.
fn parts(item: &DisplayItem) -> Checked<Vec<ResultPart>> {
    let parts = item.parts()?;
    let lines = item.lines(Freshness::Current);
    assert_eq!(parts.len(), lines.len());
    for (part, line) in parts.iter().zip(&lines) {
        let text = part.block().text();
        assert_eq!(part.cut_from(), None);
        assert!(line.ends_with(&format!("): {text}")), "{line}");
        assert_eq!(text_of(part, part.tree().root())?, text);
        assert!(written(part, part.tree().root())? > 0, "{text}");
    }
    Ok(parts)
}

#[test]
fn seven_kinds_have_a_structure_and_the_other_sixteen_are_a_text() -> Checked {
    let mut structured = Vec::new();
    let mut texts = Vec::new();
    for case in &VALUES {
        let (name, .., text) = *case;
        let kind = ValueKind::from_name(name).ok_or("a kind")?;
        let parts = parts(&shown(&output_line(case)?)?)?;
        let value = parts.first().ok_or("a value")?;
        assert_eq!(value.role(), ResultRole::Value(kind));
        assert_eq!(value.block().text(), text);
        if value.tree().root().kind() == &NodeKind::Text(text.into()) {
            texts.push(kind);
        } else {
            structured.push(kind);
        }
    }
    // The table has two values of each kind that is read back, one after the
    // other, and one of each other kind.
    assert_eq!((structured.len(), texts.len()), (14, 16));
    structured.dedup();
    assert_eq!((structured.len(), texts.len()), (7, 16));
    assert!(structured.iter().all(|kind| kind.start().is_some()));
    assert!(texts.iter().all(|kind| kind.start().is_none()));
    Ok(())
}

#[test]
fn a_kind_that_is_only_shown_is_one_row_and_is_not_read_back() -> Checked {
    let mut shown_only = 0;
    for case in &VALUES {
        let (name, .., text) = *case;
        let kind = ValueKind::from_name(name).ok_or("a kind")?;
        if kind.start().is_some() {
            continue;
        }
        let parts = parts(&shown(&output_line(case)?)?)?;
        let tree = parts.first().ok_or("a value")?.tree();
        for charset in [Charset::Ascii, Charset::Unicode] {
            let draw = |columns| CharacterGrid::draw(tree, charset, columns, 1);
            let grid = draw(text.len()).ok_or("one row")?;
            assert_eq!(grid.rows(), [text]);
            assert_eq!(draw(text.len() - 1), None);
        }
        assert_eq!(read_back_as(kind, text), Err(NotReusable::Kind(kind)));
        shown_only += 1;
    }
    assert_eq!(shown_only, 16);
    Ok(())
}

/// The text of the value of `case` as a person types it again: the line that
/// shows it without its beginning, read from the start symbol of the kind.
fn typed_again(case: &Computed, kind: ValueKind) -> Checked<String> {
    let lines = shown(&output_line(case)?)?.lines(Freshness::Current);
    let line = lines.first().ok_or("a line")?;
    assert!(line.bytes().all(|byte| matches!(byte, b' '..=b'~')));
    let (_, typed) = line.split_once("): ").ok_or("a beginning")?;
    let start = kind.start().ok_or("a kind that is read back")?;
    Ok(convert_from(&read_back_as(kind, typed)?, start)?)
}

/// Whether kalyx reads `typed` as the field, or as the element of a field, that
/// it computed for `case`.
fn is_the_same_in_a_field(case: &Computed, typed: &str) -> Checked<bool> {
    let mut context = context(wide());
    let outcome = execute(&request(case), &mut context);
    match outcome.result() {
        Ok(Settled::Value(Answer::NumberField(field))) => {
            let read = parse_number_field(typed, &mut context)?;
            Ok(field.same_parent(&read, &mut context)?)
        }
        Ok(Settled::Value(Answer::FieldElement(element))) => {
            let read = parse_field_element(typed, &mut context)?;
            Ok(element.equals(&read, &mut context)? == Evidence::Proved)
        }
        other => Err(format!("{typed}: {other:?}").into()),
    }
}

// The terminal takes no value of these five kinds, so they are given to kalyx
// here. The tests of the terminal type a term and a function value again.
#[test]
fn a_line_typed_again_is_the_same_value_with_the_same_text() -> Checked {
    let mut read = Vec::new();
    for case in &VALUES {
        let (name, .., text) = *case;
        let kind = ValueKind::from_name(name).ok_or("a kind")?;
        let operation = match kind {
            ValueKind::RealAlgebraic => "alg",
            ValueKind::ComplexAlgebraic => "complex",
            ValueKind::RealSet => "set",
            ValueKind::NumberField | ValueKind::FieldElement => "field-element",
            _ => continue,
        };
        let typed = typed_again(case, kind)?;
        assert_eq!(typed, text);
        // kalyx has no operation that takes a field or an element alone. It
        // writes a field as part of an element: `a` stands for its generator.
        let (request, expected) = match kind {
            ValueKind::NumberField => (
                Request::new(operation, "", "a").with_operand("field", &typed),
                format!("field_element({text}, a)"),
            ),
            ValueKind::FieldElement => {
                let (field, element) = typed
                    .strip_prefix("field_element(")
                    .and_then(|rest| rest.strip_suffix(')')?.rsplit_once(", "))
                    .ok_or("a field and an element")?;
                let request = Request::new(operation, "", element).with_operand("field", field);
                (request, text.to_string())
            }
            _ => (Request::new(operation, "", &typed), text.to_string()),
        };
        let again = parts(&shown(&output_of(&request)?)?)?;
        let value = again.first().ok_or("a value")?;
        assert_eq!(value.block().text(), expected);
        if operation == "field-element" {
            assert!(is_the_same_in_a_field(case, &typed)?, "{typed}");
        } else {
            // One of these values has one text only.
            assert_eq!(value.role(), ResultRole::Value(kind));
        }
        read.push(kind);
    }
    assert_eq!(read.len(), 10);
    read.dedup();
    assert_eq!(read.len(), 5);
    Ok(())
}

/// The first part of the value that kalyx computes for a row of the table.
fn value_of(operation: &str) -> Checked<ResultPart> {
    let mut cases = VALUES.iter().filter(|case| case.1 == operation);
    let parts = parts(&shown(&output_line(cases.next().ok_or("a row")?)?)?)?;
    Ok(parts.into_iter().next().ok_or("a value")?)
}

#[test]
fn a_value_is_drawn_as_it_is_written() -> Checked {
    // kalyx writes a negative fraction so, and the minus sign belongs to the
    // numerator.
    let fraction = value_of("simplify")?;
    let NodeKind::Fraction { numerator, .. } = fraction.tree().root().kind() else {
        return Err(format!("{fraction:?}").into());
    };
    assert_eq!(text_of(&fraction, numerator)?, "-2");

    // A power with a negative exponent stays one, without the brackets.
    let power = value_of("f-diff")?;
    let NodeKind::Superscript { base, exponent } = power.tree().root().kind() else {
        return Err(format!("{power:?}").into());
    };
    assert_eq!(text_of(&power, base)?, "cos(x)");
    assert_eq!(text_of(&power, exponent)?, "(-2)");
    assert_eq!(exponent.children().count(), 2);
    Ok(())
}

#[test]
fn a_set_is_read_as_a_set() -> Checked {
    // Only a set can be a call without an argument. Read as an input, each of
    // the two would miss one and be a text.
    for (input, text) in [("reals()", "union()"), ("union()", "reals()")] {
        let parts = parts(&computed(&Request::new("set-complement", "", input))?)?;
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].role(), ResultRole::Value(ValueKind::RealSet));
        assert_eq!(parts[0].block().text(), text);
        // The name and the pair of brackets.
        assert_eq!(parts[0].tree().root().children().count(), 2);
    }
    Ok(())
}

#[test]
fn a_value_with_semicolons_and_colons_is_one_text() -> Checked {
    for (operation, start) in [
        ("roots", "root(-2 + x^2, (-2, -1)); multiplicity: 1; 0; "),
        ("ineq", "completeness=partial; solutions=union(); "),
    ] {
        let value = value_of(operation)?;
        let text = value.block().text();
        assert!(text.starts_with(start), "{text}");
        assert_eq!(
            value.tree().root().kind(),
            &NodeKind::Text(text.to_string())
        );
    }
    Ok(())
}

#[test]
fn conditions_and_assumptions_stand_one_below_the_other() -> Checked {
    let request = Request::new("fexpr", "", "log(x) + log(y - 1)")
        .with_operand("scope", "x: real, y: integer, y: positive");
    let parts = parts(&computed(&request)?)?;
    let roles: Vec<ResultRole> = parts.iter().map(ResultPart::role).collect();
    assert_eq!(
        roles,
        [
            ResultRole::Value(ValueKind::FunctionValue),
            ResultRole::Condition,
            ResultRole::Assumptions
        ]
    );
    let rows = |part: &ResultPart| -> Checked<Vec<String>> {
        let NodeKind::ConditionList(rows) = part.tree().root().kind() else {
            return Err(format!("{part:?}").into());
        };
        rows.iter()
            .map(|row| Ok(text_of(part, row)?.to_string()))
            .collect()
    };
    let conditions = rows(&parts[1])?;
    assert_eq!(
        format!("and({})", conditions.join(", ")),
        parts[1].block().text()
    );
    assert_eq!(conditions, ["x != 0", "-1 + y != 0"]);
    assert_eq!(rows(&parts[2])?, ["x: real", "y: integer", "y: positive"]);
    Ok(())
}

#[test]
fn a_value_too_long_to_be_read_back_has_a_structure() -> Checked {
    let has_structure = |text: String| -> Checked<bool> {
        assert!(text.len() > MAX_INSERT_BYTES && text.len() <= MAX_DISPLAY_BYTES);
        assert_eq!(
            read_back(&text),
            Err(NotReusable::Rejected(Rejected::InsertTooLong))
        );
        let value = DisplayItem {
            versions: Versions::default(),
            content: Content::Value(text),
        };
        let parts = parts(&value)?;
        Ok(parts[0].tree().root().children().count() > 1)
    };
    // The first length that is too long, and what kalyx computes.
    assert!(has_structure(
        "1".to_string() + &"+1".repeat(MAX_INSERT_BYTES / 2)
    )?);
    let answers = answers()?;
    let mut long = 0;
    for answer in answers.iter().filter(|one| TOO_LONG.contains(&one.id)) {
        let request = Request::new(answer.operation, answer.variable, answer.input);
        let Content::Value(text) = computed(&request)?.content else {
            return Err(format!("{}: no value", answer.id).into());
        };
        assert!(has_structure(text)?, "{}", answer.id);
        long += 1;
    }
    assert_eq!(long, 2);
    Ok(())
}

#[test]
fn a_long_value_shows_its_ends_and_the_number_of_what_is_left_out() -> Checked {
    // How many parts there are and how many of them are shown.
    for (operation, variable, input, all, shown, what) in [
        ("expand", "x", "(x+1)^40", 41, 10, Elided::Terms),
        ("expand", "x", "(x/2+1/3)^64", 65, 10, Elided::Terms),
        ("eval", "", "3^100", 48, 20, Elided::Digits),
    ] {
        let parts = &parts(&computed(&Request::new(operation, variable, input))?)?;
        let part = parts.first().ok_or("a value")?;
        let count = |text: &str| match what {
            Elided::Digits => text.len(),
            _ => text.split(" + ").count(),
        };
        let text = part.block().text();
        assert_eq!(count(text), all);

        let mut opened = Opened::new();
        let short = shorten_value(parts, &opened).ok_or("a short value")?;
        assert_eq!(shorten_value(parts, &opened).as_ref(), Some(&short));
        let omission = short.omissions().first().ok_or("an omission")?;
        assert_eq!((omission.count(), omission.what()), (all - shown, what));
        // The origin names exactly the parts that are counted.
        let Origin::Fragment(items) = omission.origin() else {
            return Err("no items".into());
        };
        let hidden = part.block().text_of(items).ok_or("items of the block")?;
        assert_eq!(count(hidden), all - shown);
        // The mark is written with its number, between the two ends.
        let line = short.tree().linear_text();
        let mark = match what {
            Elided::Digits => format!("... ({} digits)", all - shown),
            _ => format!(" + ... ({} terms) + ", all - shown),
        };
        let (start, end) = line.split_once(&mark).ok_or("a mark")?;
        assert_eq!(count(start) + count(end), shown);

        // Opened step by step, it is the whole value again.
        while let Some(omission) = shorten_value(parts, &opened)
            .ok_or("a short value")?
            .omissions()
            .first()
        {
            opened.open(omission.id());
        }
        let whole = shorten_value(parts, &opened).ok_or("a short value")?;
        assert_eq!(whole.tree(), part.tree());
    }
    Ok(())
}
