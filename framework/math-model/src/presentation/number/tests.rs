use super::*;
use crate::display::{Answer, Content, DisplayItem, MAX_DISPLAY_BYTES, ValueKind};
use crate::number_format::{Digits, NumberFormat, NumberNotation};
use crate::presentation::{CharacterGrid, Charset, Elided, Opened, ResultPart, shorten_value};
use crate::version::Versions;
use crate::{Fragment, NodeId};

const ALL: [NumberNotation; 4] = [
    NumberNotation::Fraction,
    NumberNotation::Decimal,
    NumberNotation::Scientific,
    NumberNotation::Engineering,
];

fn six(notation: NumberNotation) -> NumberFormat {
    NumberFormat {
        notation,
        digits: Digits::new(6).unwrap(),
    }
}

fn answer(kind: ValueKind, text: &str) -> DisplayItem {
    item(Content::Answer(Answer {
        kind,
        text: text.to_owned(),
        condition: None,
        assumptions: None,
    }))
}

fn item(content: Content) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content,
    }
}

/// The value `text` in `notation` with six digits.
fn value(text: &str, notation: NumberNotation) -> ResultPart {
    let item = item(Content::Value(text.to_owned()));
    item.parts_in(six(notation)).unwrap().remove(0)
}

/// The nodes of `part` that have a source, with the text that each shows and what
/// it writes.
fn sources(part: &ResultPart) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut waiting = vec![part.tree().root()];
    while let Some(node) = waiting.pop() {
        if let Origin::Fragment(items) = node.origin() {
            let shown = part.block().text_of(items).unwrap();
            found.push((shown.to_owned(), node.linear_text()));
        }
        waiting.extend(node.children());
    }
    found
}

#[test]
fn one_node_has_the_origin_of_the_whole_number() {
    for (text, notation, shown) in [
        ("3/8", NumberNotation::Decimal, "0.375"),
        ("1/3", NumberNotation::Decimal, "0.333333"),
        ("-1/3", NumberNotation::Decimal, "-0.333333"),
        ("-3/8", NumberNotation::Scientific, "-3.75*10^(-1)"),
        ("-1/3", NumberNotation::Engineering, "-333.333*10^(-3)"),
        ("1234567", NumberNotation::Scientific, "1.23457*10^6"),
    ] {
        let part = value(text, notation);
        let expected = vec![(text.to_owned(), shown.to_owned())];
        assert_eq!(sources(&part), expected);
        assert_eq!(part.block().text(), text);
        let number = part.number().unwrap();
        assert_eq!(number.linear_text(), shown);
        let sign = if number.is_rounded() { "~ " } else { "" };
        assert_eq!(part.tree().linear_text(), format!("{sign}{shown}"));
    }
}

#[test]
fn a_rounded_number_stands_after_its_sign() {
    let part = value("-1/3", NumberNotation::Scientific);
    assert!(part.number().unwrap().is_rounded());
    let whole = Fragment::between(NodeId::new(0), 0, 4);
    let NodeKind::Row(nodes) = part.tree().root().kind() else {
        panic!("{part:?}");
    };
    let [about, number] = nodes.as_slice() else {
        panic!("{nodes:?}");
    };
    let is_about = NodeKind::Operator(Operator::infix(Symbol::AlmostEqual));
    assert_eq!((about.kind(), about.origin()), (&is_about, Origin::Frame));
    assert_eq!(number.origin(), Origin::Fragment(whole));
    let NodeKind::Row(nodes) = number.kind() else {
        panic!("{number:?}");
    };
    let names: Vec<&str> = nodes.iter().map(|node| node.kind().name()).collect();
    assert_eq!(names, ["Operator", "Number", "Operator", "Superscript"]);
    let operators = [
        Operator::prefix(Symbol::Minus),
        Operator::infix(Symbol::Cross),
    ];
    let [minus, times] = operators.map(NodeKind::Operator);
    assert_eq!((nodes[0].kind(), nodes[2].kind()), (&minus, &times));
    let NodeKind::Superscript { base, exponent } = nodes[3].kind() else {
        panic!("{nodes:?}");
    };
    assert_eq!(base.kind(), &NodeKind::Number("10".to_owned()));
    let NodeKind::Row(nodes) = exponent.kind() else {
        panic!("{exponent:?}");
    };
    assert_eq!(nodes[0].kind(), &minus);
    let grid = CharacterGrid::draw(part.tree(), Charset::Unicode, 80, 40).unwrap();
    let rows: Vec<&str> = grid.rows().iter().map(|row| row.trim_end()).collect();
    assert_eq!(rows, ["             −1", "≈ −3.33333×10"]);

    let exact = value("3/8", NumberNotation::Decimal);
    assert!(!exact.number().unwrap().is_rounded());
    assert_eq!(exact.tree().root().kind().name(), "Number");
}

#[test]
fn only_a_value_that_is_a_number_is_written_in_another_notation() {
    let kinds: Vec<ValueKind> = ValueKind::ALL
        .into_iter()
        .filter(|kind| kind.is_input())
        .collect();
    let input = [
        ValueKind::Term,
        ValueKind::FunctionValue,
        ValueKind::RealAlgebraic,
        ValueKind::ComplexAlgebraic,
    ];
    assert_eq!(kinds, input);
    for notation in ALL {
        for kind in ValueKind::ALL {
            let item = answer(kind, "1/3");
            let parts = item.parts_in(six(notation)).unwrap();
            let changes = kind.is_input() && notation != NumberNotation::Fraction;
            assert_eq!(
                parts != item.parts().unwrap(),
                changes,
                "{kind:?} {notation:?}"
            );
            assert_eq!(parts[0].number().is_some(), changes);
            assert_eq!(item.number_in(six(notation)).as_ref(), parts[0].number());
        }
        // A formula keeps its coefficients, and what is beside a value too.
        let formula = DisplayItem {
            content: Content::Answer(Answer {
                kind: ValueKind::FunctionValue,
                text: "1/3*x + 1234567".to_owned(),
                condition: Some("x != 1/3".to_owned()),
                assumptions: Some("x: real".to_owned()),
            }),
            ..item(Content::State(String::new()))
        };
        assert_eq!(formula.parts_in(six(notation)), formula.parts());
        assert_eq!(formula.number_in(six(notation)), None);
        for text in ["x/3", "i/3", "1/3 + i", "pi", "sqrt(1/3)", "undefined"] {
            let same = value(text, NumberNotation::Fraction);
            assert_eq!(value(text, notation), same, "{text}");
        }
        assert_eq!(
            item(Content::State("1/3".to_owned())).parts_in(six(notation)),
            Ok(Vec::new())
        );
        let state = item(Content::State("1/3".to_owned()));
        assert_eq!(state.number_in(six(notation)), None);
    }
}

#[test]
fn a_condition_stays_beside_a_number() {
    let item = item(Content::Answer(Answer {
        kind: ValueKind::FunctionValue,
        text: "1/3".to_owned(),
        condition: Some("x != 1/3".to_owned()),
        assumptions: None,
    }));
    let (exact, decimal) = (
        item.parts().unwrap(),
        item.parts_in(six(NumberNotation::Decimal)),
    );
    let decimal = decimal.unwrap();
    assert_eq!(decimal[0].tree().linear_text(), "~ 0.333333");
    assert_eq!(decimal[1..], exact[1..]);
    // Also one that is a number itself.
    let item = DisplayItem {
        content: Content::Answer(Answer {
            kind: ValueKind::Term,
            text: "1/3".to_owned(),
            condition: Some("1/3".to_owned()),
            assumptions: Some("1/3".to_owned()),
        }),
        ..item
    };
    let decimal = item.parts_in(six(NumberNotation::Decimal)).unwrap();
    assert_eq!(decimal.len(), 3);
    assert_eq!(decimal[1..], item.parts().unwrap()[1..]);
}

#[test]
fn the_beginning_of_a_number_is_none() {
    let text = "7".repeat(MAX_DISPLAY_BYTES + 1);
    let exact = value(&text, NumberNotation::Fraction);
    assert_eq!(exact.cut_from(), Some(text.len()));
    assert_eq!(value(&text, NumberNotation::Scientific), exact);
    // The longest number is written as text too, and one more digit is not.
    let is_written = |text: &str| {
        let item = item(Content::Value(text.to_owned()));
        item.number_in(six(NumberNotation::Scientific)).is_some()
    };
    assert_eq!([&text[1..], &text].map(is_written), [true, false]);
}

#[test]
fn an_exact_text_is_read_as_before() {
    let digits = [Digits::MIN, Digits::default(), Digits::MAX];
    for text in ["1/3", "-1/3", "12", "0", "x/3"] {
        let item = item(Content::Value(text.to_owned()));
        let parts = item.parts().unwrap();
        let block = parts[0].block();
        let read = PresentationTree::of_line(&block.items(), crate::Start::Input);
        assert_eq!(parts[0].tree(), &read);
        assert_eq!(parts[0].number(), None);
        for digits in digits {
            let format = NumberFormat {
                notation: NumberNotation::Fraction,
                digits,
            };
            assert_eq!(item.parts_in(format).unwrap(), parts);
        }
    }
}

#[test]
fn digits_are_left_out_of_a_long_number_after_it_is_written() {
    let shown = |text: &str, notation| {
        let part = value(text, notation);
        let shortened = shorten_value(&[part], &Opened::new()).unwrap();
        let what: Vec<_> = shortened
            .omissions()
            .iter()
            .map(|it| (it.what(), it.count()))
            .collect();
        (shortened.tree().linear_text(), what)
    };
    // All 45 digits before the point are written, and the last one is rounded.
    let long = format!("1{}1/3", "0".repeat(44));
    let (text, what) = shown(&long, NumberNotation::Decimal);
    assert_eq!(text, "~ 3333333333... (25 digits)3333333334");
    assert_eq!(what, [(Elided::Digits, 25)]);
    // Still one node has a source, and it is not the mark. What is left out is told
    // to be of the whole number, with its sign, so that a reader can select it.
    for sign in ["", "-"] {
        let part = value(&format!("{sign}{long}"), NumberNotation::Decimal);
        let shortened = shorten_value(&[part], &Opened::new()).unwrap();
        let mut waiting = vec![shortened.tree().root()];
        let mut sources = Vec::new();
        while let Some(node) = waiting.pop() {
            waiting.extend(node.children());
            if node.origin() != Origin::Frame {
                sources.push((node.origin(), node.linear_text()));
            }
        }
        let number = format!("{sign}3333333333... (25 digits)3333333334");
        let whole = shortened.omissions()[0].origin();
        assert_eq!(sources, [(whole, number)]);
        assert_eq!(shortened.tree().outermost_parts(), [whole]);
    }
    // With a power of ten it is short.
    let (text, what) = shown(&long, NumberNotation::Scientific);
    assert_eq!((text.as_str(), what.len()), ("~ 3.33333*10^44", 0));
    // An integer is the same as with a fraction.
    let integer = "7".repeat(45);
    let as_text = shown(&integer, NumberNotation::Fraction);
    assert_eq!(shown(&integer, NumberNotation::Decimal), as_text);
}
