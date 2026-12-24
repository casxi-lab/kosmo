//! Results in two dimensions: the value that kalyx 0.2.0 computes for a
//! request, with its condition and its assumptions, becomes blocks of
//! characters and trees. Values of every kind are computed: seven kinds have a
//! structure, and the other 16 are one text. Every number, name and text that
//! is taken from the output line says where it stands there.

mod support;

use kalyx::command::serialize;
use kalyx::{Limits, Request, execute};
use kosmo_math_kalyx::{NotReusable, read_back, read_output_line};
use kosmo_math_model::display::{Content, DisplayItem, Freshness, MAX_DISPLAY_BYTES, ValueKind};
use kosmo_math_model::presentation::{Node, NodeKind, ResultPart, ResultRole};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{MAX_INSERT_BYTES, Origin, Rejected};
use support::values::{VALUES, output_line};
use support::{Checked, TOO_LONG, answers, context, line};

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
