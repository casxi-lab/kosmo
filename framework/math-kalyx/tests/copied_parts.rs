//! What a copy of a result, or of a part of it, has. Each value is one that
//! kalyx 0.2.0 computes. What is offered as a formula is read by kalyx alone.
//! In a value that is read as a line of input is, it also goes back to where it
//! was, in brackets, which gives the value again.

mod support;

use kalyx::Request;
use kosmo_math_kalyx::read_output_line;
use kosmo_math_model::display::{DisplayItem, ValueKind};
use kosmo_math_model::presentation::{
    CopiedText, Opened, PresentationTree, ResultPart, ResultRange, ResultRole, shorten_value,
};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Fragment, Origin, Start};
use support::again::value_again;
use support::values::{VALUES, output_line, output_of};
use support::{Checked, equal_terms, line, wide};

/// What the output line `output` shows. No line here is an error, so the line of
/// input does not matter.
fn shown(output: &[u8]) -> Checked<DisplayItem> {
    let snapshot = line("x")?.snapshot();
    Ok(read_output_line(output, Versions::default(), &snapshot))
}

/// The value with the display text `text`, as kalyx computes it: one of the table
/// of values, or one of the three that the second replay corpus has too.
fn computed(text: &str) -> Checked<DisplayItem> {
    if let Some(case) = VALUES.iter().find(|case| case.5 == text) {
        return shown(&output_line(case)?);
    }
    let request = match text {
        "abs(y) + rootn(x, 3)" => Request::new("fexpr", "", "rootn(x, 3) + abs(y)"),
        "-x^(-2)" => Request::new("f-diff", "x", "1/x"),
        "sqrt(x)^(-1) - 1/4*abs(x)*sqrt(x)^(-3)" => Request::new("f-diff", "x", "abs(x)*sqrt(x)")
            .with_operand("scope", "x: positive")
            .with_operand("order", "2"),
        _ => return Err(format!("no request for {text}").into()),
    };
    shown(&output_of(&request)?)
}

/// The value among the parts of `item`.
fn value_of(item: &DisplayItem) -> Checked<ResultPart> {
    let parts = item.parts()?.into_iter();
    let mut values = parts.filter(|part| matches!(part.role(), ResultRole::Value(_)));
    Ok(values.next().ok_or("a value")?)
}

/// Every part of `tree` that a reader can select, in reading order.
fn walk(tree: &PresentationTree) -> Vec<Fragment> {
    let mut found = Vec::new();
    let mut waiting = tree.outermost_parts();
    waiting.reverse();
    while let Some(part) = waiting.pop() {
        if let Origin::Fragment(fragment) = part {
            found.push(fragment);
        }
        let first = waiting.len();
        waiting.extend(tree.parts_inside(part));
        waiting[first..].reverse();
    }
    found
}

/// The first part of `value` with the text `text`.
fn part(value: &ResultPart, text: &str) -> Checked<Fragment> {
    let mut parts = walk(value.tree()).into_iter();
    let found = parts.find(|part| value.block().text_of(*part) == Some(text));
    Ok(found.ok_or_else(|| format!("no part {text} of {}", value.block().text()))?)
}

/// The copy of `fragment` in `value`, a part of `item`.
fn copied(item: &DisplayItem, value: &ResultPart, fragment: Fragment) -> Checked<CopiedText> {
    let role = value.role();
    let copy = item.copied_part(ResultRange { role, fragment });
    Ok(copy.ok_or("a part of the value")?)
}

/// Whether kalyx reads the display text of `value` as the same term with `text` in
/// brackets where `fragment` is.
fn goes_back(value: &ResultPart, fragment: Fragment, text: &str) -> Checked<bool> {
    let whole = value.block().text();
    // Every character of a display text of kalyx is one byte.
    let before = whole.get(..fragment.start()).ok_or("a place")?;
    let after = whole.get(fragment.end()..).ok_or("a place")?;
    equal_terms(&format!("{before}({text}){after}"), whole, wide())
}

/// Whether kalyx reads `text`, which is a formula from `start`, as what `expected`
/// says.
fn is_read_as(text: &str, start: Start, expected: &str) -> Checked<bool> {
    let kind = match start {
        Start::Input => return equal_terms(text, expected, wide()),
        Start::RealSet => ValueKind::RealSet,
        Start::NumberField => ValueKind::NumberField,
        Start::FieldElement => ValueKind::FieldElement,
        _ => return Err(format!("no value: {start:?}").into()),
    };
    Ok(value_again(kind, text)?.as_deref() == Some(expected))
}

/// Two values of each kind that is read back.
const WHOLE: [(ValueKind, &str); 14] = [
    (ValueKind::Term, "-2/3"),
    (ValueKind::Term, "piecewise(x > 0, x + y, 1)"),
    (ValueKind::FunctionValue, "abs(y) + rootn(x, 3)"),
    (ValueKind::FunctionValue, "-x^(-2)"),
    (ValueKind::RealAlgebraic, "root(-2 + x^2, 0)"),
    (ValueKind::RealAlgebraic, "root(-4 + x^3, 0)"),
    (ValueKind::ComplexAlgebraic, "croot(5 - 2*x + x^2, 1)"),
    (ValueKind::ComplexAlgebraic, "croot(-2 + x^3, 0)"),
    (ValueKind::RealSet, "Ico(-1/2, root(-2 + x^2, 1))"),
    (
        ValueKind::RealSet,
        "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))",
    ),
    (ValueKind::NumberField, "field(1 + x^2, 1)"),
    (ValueKind::NumberField, "field(-2 + x^3, 2)"),
    (
        ValueKind::FieldElement,
        "field_element(field(1 + x^2, 1), -a)",
    ),
    (
        ValueKind::FieldElement,
        "field_element(field(-2 + x^3, 2), -1 + a)",
    ),
];

/// Parts of values, each the first one with its text, and the start symbol from
/// which it is read by itself.
const PARTS: [(&str, &str, Start); 26] = [
    ("-2/3", "-2", Start::Input),
    ("-2/3", "3", Start::Input),
    ("piecewise(x > 0, x + y, 1)", "x + y", Start::Input),
    ("piecewise(x > 0, x + y, 1)", "1", Start::Input),
    ("log(x) + tan(y)", "log(x)", Start::Input),
    ("log(x) + tan(y)", "tan(y)", Start::Input),
    ("cos(x)^(-2)", "cos(x)", Start::Input),
    ("cos(x)^(-2)", "(-2)", Start::Input),
    ("root(-2 + x^2, 0)", "-2 + x^2", Start::Input),
    ("root(-2 + x^2, 0)", "x^2", Start::Input),
    ("root(-4 + x^3, 0)", "-4", Start::Input),
    ("croot(5 - 2*x + x^2, 1)", "2*x", Start::Input),
    ("croot(5 - 2*x + x^2, 1)", "5 - 2*x + x^2", Start::Input),
    ("croot(-2 + x^3, 0)", "x^3", Start::Input),
    ("Ico(-1/2, root(-2 + x^2, 1))", "-1/2", Start::Input),
    (
        "Ico(-1/2, root(-2 + x^2, 1))",
        "root(-2 + x^2, 1)",
        Start::Input,
    ),
    (
        "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))",
        "Iio(0)",
        Start::RealSet,
    ),
    (
        "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))",
        "Ioc(1, root(-5 + x^2, 1))",
        Start::RealSet,
    ),
    (
        "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))",
        "root(-5 + x^2, 1)",
        Start::Input,
    ),
    ("field(1 + x^2, 1)", "1 + x^2", Start::Input),
    ("field(-2 + x^3, 2)", "-2 + x^3", Start::Input),
    (
        "field_element(field(1 + x^2, 1), -a)",
        "field(1 + x^2, 1)",
        Start::NumberField,
    ),
    (
        "field_element(field(-2 + x^3, 2), -1 + a)",
        "-1 + a",
        Start::Input,
    ),
    (
        "sqrt(x)^(-1) - 1/4*abs(x)*sqrt(x)^(-3)",
        "sqrt(x)",
        Start::Input,
    ),
    (
        "sqrt(x)^(-1) - 1/4*abs(x)*sqrt(x)^(-3)",
        "abs(x)",
        Start::Input,
    ),
    ("abs(y) + rootn(x, 3)", "rootn(x, 3)", Start::Input),
];

#[test]
fn a_value_of_a_kind_that_is_read_back_is_a_formula_of_its_kind() -> Checked {
    for (kind, text) in WHOLE {
        let item = computed(text)?;
        let value = value_of(&item)?;
        assert_eq!(value.role(), ResultRole::Value(kind), "{text}");
        let copy = item.copied().ok_or("a value")?;
        assert_eq!((copy.text(), copy.start()), (text, kind.start()));
        assert_eq!(value_again(kind, copy.text())?.as_deref(), Some(text));
        // Selecting all of it is the same.
        assert_eq!(copied(&item, &value, part(&value, text)?)?, copy);
    }
    Ok(())
}

#[test]
fn a_part_of_a_value_is_a_formula_that_goes_back_to_its_place() -> Checked {
    let mut put_back = 0;
    for (whole, text, start) in PARTS {
        let item = computed(whole)?;
        let value = value_of(&item)?;
        let fragment = part(&value, text)?;
        let copy = copied(&item, &value, fragment)?;
        assert_eq!((copy.text(), copy.start()), (text, Some(start)), "{whole}");
        assert!(is_read_as(copy.text(), start, text)?, "{text} of {whole}");
        let ResultRole::Value(kind) = value.role() else {
            return Err("a value".into());
        };
        // kalyx reads a set, a field and an element with other rules, in which a
        // part does not stand in brackets.
        if kind.is_input() {
            assert!(
                goes_back(&value, fragment, copy.text())?,
                "{text} of {whole}"
            );
            put_back += 1;
        }
    }
    assert_eq!(put_back, 17);
    Ok(())
}

#[test]
fn a_part_that_cuts_an_operand_is_found_out() -> Checked {
    // `-2 + x` stands in the text of `-2 + x^2`, and is no part of the sum.
    let item = computed("root(-2 + x^2, 0)")?;
    let value = value_of(&item)?;
    let sum = part(&value, "-2 + x^2")?;
    let cut = Fragment::new(sum.block(), sum.start()..sum.end() - 2).ok_or("a range")?;
    let copy = copied(&item, &value, cut)?;
    assert_eq!((copy.text(), copy.start()), ("-2 + x", None));
    assert!(!goes_back(&value, cut, copy.text())?);
    assert!(!is_read_as(copy.text(), Start::Input, "-2 + x^2")?);
    Ok(())
}

#[test]
fn every_part_that_is_a_formula_goes_back_to_its_place() -> Checked {
    let mut texts: Vec<&str> = VALUES.iter().map(|case| case.5).collect();
    texts.extend(WHOLE.iter().map(|(_, text)| *text));
    texts.extend(PARTS.iter().map(|(whole, ..)| *whole));
    texts.sort_unstable();
    texts.dedup();
    let (mut formulas, mut others) = (0, Vec::new());
    for text in texts {
        let item = computed(text)?;
        let value = value_of(&item)?;
        for fragment in walk(value.tree()) {
            let copy = copied(&item, &value, fragment)?;
            let ResultRole::Value(kind) = value.role() else {
                return Err("a value".into());
            };
            match copy.start() {
                Some(start) => {
                    assert!(is_read_as(copy.text(), start, copy.text())?, "{copy:?}");
                    assert!(
                        !kind.is_input() || goes_back(&value, fragment, copy.text())?,
                        "{copy:?} of {text}"
                    );
                    formulas += 1;
                }
                None if kind.start().is_some() && copy.text().len() < text.len() => {
                    others.push(copy.into_text());
                }
                None => {}
            }
        }
    }
    others.sort_unstable();
    others.dedup();
    // The arguments of a call with their brackets, signs, names of functions and
    // conditions.
    let (arguments, others): (Vec<&str>, Vec<&str>) = others
        .iter()
        .map(String::as_str)
        .partition(|text| text.len() > 1 && text.starts_with('('));
    assert_eq!(arguments.len(), 16);
    assert_eq!(
        others,
        [
            "(",
            ")",
            "*",
            "+",
            ",",
            "-",
            ">",
            "Ico",
            "Iio",
            "Ioc",
            "cos",
            "croot",
            "field",
            "field_element",
            "log",
            "root",
            "tan",
            "union",
            "x > 0"
        ]
    );
    assert_eq!(formulas, 144);
    Ok(())
}

#[test]
fn a_value_that_is_only_shown_is_text() -> Checked {
    let mut texts = 0;
    for case in &VALUES {
        let kind = ValueKind::from_name(case.0).ok_or("a kind")?;
        if kind.start().is_none() {
            let copy = shown(&output_line(case)?)?.copied().ok_or("a value")?;
            let value = copy.text().lines().next();
            assert_eq!((value, copy.start()), (Some(case.5), None));
            texts += 1;
        }
    }
    assert_eq!(texts, 16);
    Ok(())
}

#[test]
fn a_value_under_a_condition_is_copied_with_it_as_text() -> Checked {
    for (text, expected) in [
        (
            "log(x) + tan(y)",
            "log(x) + tan(y)\ncondition: and(x != 0, cos(y) != 0)",
        ),
        ("cos(x)^(-2)", "cos(x)^(-2)\ncondition: cos(x) != 0"),
        (
            "sqrt(x)^(-1) - 1/4*abs(x)*sqrt(x)^(-3)",
            "sqrt(x)^(-1) - 1/4*abs(x)*sqrt(x)^(-3)\nassumptions: x: positive",
        ),
    ] {
        let copy = computed(text)?.copied().ok_or("a value")?;
        assert_eq!((copy.text(), copy.start()), (expected, None));
    }
    Ok(())
}

#[test]
fn a_mark_and_the_digits_beside_one_are_text() -> Checked {
    // A sum of 41 terms and a number of 61 digits.
    for (input, sides) in [("(x + 1)^40", 0), ("10^60", 2)] {
        let item = shown(&output_of(&Request::new("expand", "x", input))?)?;
        let parts = item.parts()?;
        let value = value_of(&item)?;
        let short = shorten_value(&parts, &Opened::new()).ok_or("a formula")?;
        let [omission] = short.omissions() else {
            return Err("one place where something is left out".into());
        };
        let Origin::Fragment(mark) = omission.origin() else {
            return Err("a part of the text".into());
        };
        let all = walk(short.tree());
        assert!(all.contains(&mark));
        assert_eq!(copied(&item, &value, mark)?.start(), None);
        let number = value.block().text().len();
        let digits = all.iter().filter(|part| {
            let text = value.block().text_of(**part).unwrap_or_default();
            text.len() < number && text.bytes().all(|byte| byte.is_ascii_digit())
        });
        if sides > 0 {
            let copies = digits.map(|part| Ok(copied(&item, &value, *part)?.start()));
            let copies = copies.collect::<Checked<Vec<_>>>()?;
            // The mark names digits as well.
            assert_eq!(copies, vec![None; sides + 1]);
        }
        // The whole value has all that is left out.
        let whole = copied(&item, &value, all[0])?;
        assert_eq!(whole.text(), value.block().text());
        assert_eq!(whole.start(), Some(Start::Input));
    }
    Ok(())
}

#[test]
fn a_mark_of_many_levels_is_the_formula_that_it_leaves_out() -> Checked {
    // Of 17 sines the inner ones are left out, and they are one operand.
    let text = format!("{}x{}", "sin(".repeat(17), ")".repeat(17));
    let item = shown(&output_of(&Request::new("fexpr", "", &text))?)?;
    let value = value_of(&item)?;
    assert_eq!(value.block().text(), text);
    let short = shorten_value(&item.parts()?, &Opened::new()).ok_or("a formula")?;
    let [omission] = short.omissions() else {
        return Err("one place where something is left out".into());
    };
    let Origin::Fragment(mark) = omission.origin() else {
        return Err("a part of the text".into());
    };
    let copy = copied(&item, &value, mark)?;
    assert!(copy.text().starts_with("sin(") && copy.text().len() < text.len());
    assert_eq!(copy.start(), Some(Start::Input));
    assert!(goes_back(&value, mark, copy.text())?);
    Ok(())
}

/// The most bytes that the clipboard takes, `kosmo_platform::MAX_CLIPBOARD_BYTES`.
const CLIPBOARD: usize = 4_096;

#[test]
fn few_values_of_the_replay_corpora_are_too_long_to_copy() -> Checked {
    let count = |corpus: &str| {
        let (mut values, mut longer) = (0, 0);
        let mut rows = corpus.lines();
        let columns = rows.next().ok_or("a header")?.split('\t').count();
        for row in rows {
            let output = row.splitn(columns, '\t').last().ok_or("an output")?;
            if let Some(copy) = shown(format!("{output}\n").as_bytes())?.copied() {
                values += 1;
                longer += usize::from(copy.text().len() > CLIPBOARD);
            }
        }
        Ok::<_, Box<dyn std::error::Error>>((longer, values))
    };
    let first = count(include_str!("data/replay-0.1.0.tsv"))?;
    let second = count(include_str!("data/replay-0.2.0.tsv"))?;
    assert_eq!([first, second], [(7, 211), (1, 428)]);
    Ok(())
}
