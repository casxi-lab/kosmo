use crate::structure::{Fragment, NodeId, Position};
use crate::version::{ContextVersion, SettingsVersion, SourceVersion};

use super::*;

fn versions(source: u64, context: u64, settings: u64) -> Versions {
    Versions {
        source: SourceVersion::at(source),
        context: ContextVersion::new(context),
        settings: SettingsVersion::new(settings),
    }
}

fn item(content: Content) -> DisplayItem {
    DisplayItem {
        versions: versions(1, 2, 3),
        content,
    }
}

fn error(kind: ErrorKind, place: Place) -> DisplayItem {
    item(Content::Error {
        kind,
        place,
        characters: None,
    })
}

fn limit(limit: LimitId, scope: Option<&str>, allowed: u64, amount: LimitAmount) -> ErrorKind {
    ErrorKind::ResourceLimit(LimitExceeded {
        limit,
        scope: scope.map(str::to_string),
        allowed,
        amount,
    })
}

fn items(range: Range<usize>) -> Place {
    Place::Fragment(Fragment::new(NodeId::ROOT, range).unwrap())
}

#[test]
fn each_content_has_its_head() {
    let rendered = [
        item(Content::Value("-2/3 + t^2".to_string())),
        item(Content::State("NotConverged".to_string())),
        error(ErrorKind::Syntax, Place::Line),
        item(Content::Unreadable(Unreadable::UnknownKind)),
    ]
    .map(|item| item.render(Freshness::Current));
    assert_eq!(
        rendered,
        [
            "value (source 1, settings 3): -2/3 + t^2",
            "state (source 1, settings 3): NotConverged",
            "error (source 1, settings 3): Syntax on the whole line",
            "internal error (source 1, settings 3): the output line is of an unknown kind",
        ]
    );
}

#[test]
fn the_context_version_is_not_written() {
    let content = Content::Value("1/2".to_string());
    let one = DisplayItem {
        versions: versions(4, 0, 5),
        content: content.clone(),
    };
    let other = DisplayItem {
        versions: versions(4, 9, 5),
        content,
    };
    assert_ne!(one, other);
    assert_eq!(
        one.render(Freshness::Current),
        other.render(Freshness::Current)
    );
    assert_eq!(
        one.render(Freshness::Current),
        "value (source 4, settings 5): 1/2"
    );
}

#[test]
fn a_stale_result_is_marked_after_the_versions() {
    let value = item(Content::Value("0".to_string()));
    assert_eq!(
        value.render(Freshness::Stale),
        "value (source 1, settings 3, stale): 0"
    );
    let state = item(Content::State("Undecided".to_string()));
    assert_eq!(
        state.render(Freshness::Stale),
        "state (source 1, settings 3, stale): Undecided"
    );
}

#[test]
fn rendering_twice_gives_the_same_text() {
    let value = item(Content::Value("1 + 2*x".to_string()));
    for freshness in [Freshness::Current, Freshness::Stale] {
        assert_eq!(value.render(freshness), value.render(freshness));
    }
}

#[test]
fn an_error_names_the_characters_of_a_line_with_templates() {
    // The fraction of `1/0` is one item, and the line has three characters.
    let error = |place, characters| {
        item(Content::Error {
            kind: ErrorKind::DivisionByZero,
            place,
            characters,
        })
        .render(Freshness::Current)
    };
    let head = "error (source 1, settings 3): DivisionByZero";
    assert_eq!(
        error(items(0..1), Some(0..3)),
        format!("{head} at items 0..3")
    );
    let end = Place::Position(Position {
        block: NodeId::ROOT,
        index: 1,
    });
    assert_eq!(error(end, Some(3..3)), format!("{head} at position 3"));
    let operand = Content::ErrorAt {
        kind: ErrorKind::DivisionByZero,
        location: Location {
            operand: 2,
            frames: Vec::new(),
        },
        place: TextPlace::OperandLine(items(5..6)),
        characters: Some(5..8),
    };
    assert_eq!(
        item(operand).render(Freshness::Current),
        format!("{head} at items 5..8 of operand 2")
    );
}

#[test]
fn errors_name_their_kind_and_place() {
    let position = Place::Position(Position {
        block: NodeId::ROOT,
        index: 2,
    });
    let cases = [
        (ErrorKind::Cancelled, items(0..1), "Cancelled at items 0..1"),
        (ErrorKind::Syntax, position, "Syntax at position 2"),
        (
            ErrorKind::NotPolynomial,
            Place::Line,
            "NotPolynomial on the whole line",
        ),
        (
            ErrorKind::Other("Later".to_string()),
            Place::Line,
            "Later on the whole line",
        ),
    ];
    for (kind, place, text) in cases {
        assert_eq!(
            error(kind, place).render(Freshness::Current),
            format!("error (source 1, settings 3): {text}")
        );
    }
}

#[test]
fn every_kind_has_the_name_of_kalyx() {
    let kinds = [
        limit(
            LimitId::Field("max_work".to_string()),
            None,
            1,
            LimitAmount::Used(2),
        ),
        ErrorKind::Cancelled,
        ErrorKind::DeadlineExceeded,
        ErrorKind::Syntax,
        ErrorKind::UnknownSymbol,
        ErrorKind::DivisionByZero,
        ErrorKind::NonIntegerExponent,
        ErrorKind::NotPolynomial,
        ErrorKind::Unsupported,
        ErrorKind::Internal,
        ErrorKind::OutsideDomain,
        ErrorKind::VariableMismatch,
        ErrorKind::InvalidInterval,
        ErrorKind::ContradictoryAssumptions,
        ErrorKind::InvalidBinding,
        ErrorKind::Other("Later".to_string()),
    ];
    let names: Vec<&str> = kinds.iter().map(ErrorKind::name).collect();
    assert_eq!(
        names,
        [
            "ResourceLimit",
            "Cancelled",
            "DeadlineExceeded",
            "Syntax",
            "UnknownSymbol",
            "DivisionByZero",
            "NonIntegerExponent",
            "NotPolynomial",
            "Unsupported",
            "Internal",
            "OutsideDomain",
            "VariableMismatch",
            "InvalidInterval",
            "ContradictoryAssumptions",
            "InvalidBinding",
            "Later",
        ]
    );
}

#[test]
fn a_resource_limit_states_its_limit_scope_allowed_value_and_amount() {
    let field = |name: &str| LimitId::Field(name.to_string());
    let cases = [
        (
            limit(
                field("max_exponent"),
                None,
                4096,
                LimitAmount::Required(5000),
            ),
            "(max_exponent, allowed 4096, required 5000)",
        ),
        (
            limit(
                field("max_storage_bytes"),
                Some("Temporary"),
                u64::MAX,
                LimitAmount::Used(0),
            ),
            "(max_storage_bytes in Temporary, allowed 18446744073709551615, used 0)",
        ),
        (
            limit(field("max_exponent"), None, 4096, LimitAmount::Bound(7)),
            "(max_exponent, allowed 4096, required at most 7)",
        ),
        (
            limit(
                LimitId::Parameter("a\\tb".to_string()),
                None,
                3,
                LimitAmount::Required(4),
            ),
            "(parameter a\\tb, allowed 3, required 4)",
        ),
    ];
    for (kind, text) in cases {
        assert_eq!(
            error(kind, Place::Line).render(Freshness::Current),
            format!("error (source 1, settings 3): ResourceLimit {text} on the whole line")
        );
    }
}

#[test]
fn an_unreadable_line_says_why() {
    let cases = [
        (Unreadable::NotUtf8, "the output line is not UTF-8"),
        (
            Unreadable::Unterminated,
            "the output line does not end with a line feed",
        ),
        (
            Unreadable::ControlCharacter,
            "the output line holds a control character",
        ),
        (
            Unreadable::FieldCount {
                kind: LineKind::Value,
                found: 4,
                expected: 5,
            },
            "the output line has 4 fields; a value line has 5",
        ),
        (
            Unreadable::FieldCount {
                kind: LineKind::Error,
                found: 1,
                expected: 11,
            },
            "the output line has 1 field; an error line has 11",
        ),
        (
            Unreadable::FieldCount {
                kind: LineKind::Answer,
                found: 7,
                expected: 8,
            },
            "the output line has 7 fields; an answer line has 8",
        ),
        (
            Unreadable::UnknownValueKind,
            "the value of the output line is of an unknown kind",
        ),
        (
            Unreadable::Malformed,
            "a field of the output line is malformed",
        ),
        (
            Unreadable::SpanOutside { span: 2..9, len: 3 },
            "the span 2..9 does not lie in the 3 bytes of the text",
        ),
        (
            Unreadable::OtherVersions,
            "the output line echoes other versions than the request",
        ),
    ];
    for (reason, text) in cases {
        assert_eq!(
            item(Content::Unreadable(reason)).render(Freshness::Stale),
            format!("internal error (source 1, settings 3, stale): {text}")
        );
    }
}

#[test]
fn text_up_to_the_bound_is_shown_whole() {
    let text = "7".repeat(MAX_DISPLAY_BYTES);
    let rendered = item(Content::Value(text.clone())).render(Freshness::Current);
    assert_eq!(rendered, format!("value (source 1, settings 3): {text}"));
}

#[test]
fn longer_text_is_cut_and_states_its_length() {
    let text = "7".repeat(MAX_DISPLAY_BYTES + 1);
    let rendered = item(Content::Value(text)).render(Freshness::Current);
    let expected = format!(
        "value (source 1, settings 3): {} ... (65537 bytes)",
        "7".repeat(MAX_DISPLAY_BYTES)
    );
    assert_eq!(rendered, expected);
}

#[test]
fn text_is_cut_on_a_character_boundary() {
    // A two-byte character across the bound is left out whole, and so is a
    // four-byte character that ends one byte after it.
    for (tail, kept) in [("é", 1), ("\u{1f600}", 3)] {
        let before = MAX_DISPLAY_BYTES - kept;
        let text = format!("{}{tail}{}", "a".repeat(before), "z".repeat(10));
        let len = text.len();
        let rendered = item(Content::State(text)).render(Freshness::Current);
        assert_eq!(
            rendered,
            format!(
                "state (source 1, settings 3): {} ... ({len} bytes)",
                "a".repeat(before)
            )
        );
    }
}

#[test]
fn an_error_text_is_bounded_too() {
    let name = "p".repeat(MAX_DISPLAY_BYTES);
    let kind = limit(LimitId::Parameter(name), None, 1, LimitAmount::Required(2));
    let rendered = error(kind, Place::Line).render(Freshness::Current);
    let text = rendered
        .strip_prefix("error (source 1, settings 3): ")
        .unwrap();
    let length = "ResourceLimit (parameter , allowed 1, required 2) on the whole line".len()
        + MAX_DISPLAY_BYTES;
    assert_eq!(
        text,
        format!(
            "ResourceLimit (parameter {} ... ({length} bytes)",
            "p".repeat(MAX_DISPLAY_BYTES - "ResourceLimit (parameter ".len())
        )
    );
}

#[test]
fn a_rendering_within_a_bound_shows_text_up_to_it_whole() {
    let text = "7".repeat(4_096);
    let rendered = item(Content::Value(text.clone())).render_within(Freshness::Current, 4_096);
    assert_eq!(rendered, format!("value (source 1, settings 3): {text}"));
}

#[test]
fn a_rendering_within_a_bound_cuts_longer_text_and_states_its_length() {
    let text = "7".repeat(MAX_DISPLAY_BYTES + 1);
    for freshness in [Freshness::Current, Freshness::Stale] {
        let stale = match freshness {
            Freshness::Current => "",
            Freshness::Stale => ", stale",
        };
        let rendered = item(Content::Value(text.clone())).render_within(freshness, 4_096);
        assert_eq!(
            rendered,
            format!(
                "value (source 1, settings 3{stale}): {} ... (65537 bytes)",
                "7".repeat(4_096)
            )
        );
    }
}

#[test]
fn a_rendering_within_a_bound_cuts_on_a_character_boundary() {
    // As at the bound of the model: a two-byte character across the bound
    // is left out whole, and so is a four-byte character that ends one
    // byte after it.
    for (tail, kept) in [("é", 1), ("\u{1f600}", 3)] {
        let before = 4_096 - kept;
        let text = format!("{}{tail}{}", "a".repeat(before), "z".repeat(10));
        let len = text.len();
        let rendered = item(Content::State(text)).render_within(Freshness::Current, 4_096);
        assert_eq!(
            rendered,
            format!(
                "state (source 1, settings 3): {} ... ({len} bytes)",
                "a".repeat(before)
            )
        );
    }
}

#[test]
fn a_rendering_within_a_bound_cuts_text_one_byte_longer_than_it() {
    let text = "7".repeat(4_097);
    let rendered = item(Content::Value(text)).render_within(Freshness::Current, 4_096);
    assert_eq!(
        rendered,
        format!(
            "value (source 1, settings 3): {} ... (4097 bytes)",
            "7".repeat(4_096)
        )
    );
}

#[test]
fn the_rendering_is_the_rendering_within_the_bound_of_the_model() {
    for text in [
        "1/2".to_string(),
        "7".repeat(MAX_DISPLAY_BYTES),
        "7".repeat(MAX_DISPLAY_BYTES + 1),
    ] {
        let item = item(Content::Value(text));
        for freshness in [Freshness::Current, Freshness::Stale] {
            assert_eq!(
                item.render(freshness),
                item.render_within(freshness, MAX_DISPLAY_BYTES)
            );
        }
    }
}

/// An answer of the kind `function-value` with the texts `text`,
/// `condition` and `assumptions`.
fn answer(text: &str, condition: Option<&str>, assumptions: Option<&str>) -> DisplayItem {
    item(Content::Answer(Answer {
        kind: ValueKind::FunctionValue,
        text: text.to_string(),
        condition: condition.map(str::to_string),
        assumptions: assumptions.map(str::to_string),
    }))
}

#[test]
fn a_condition_and_assumptions_follow_on_lines_of_their_own() {
    let both = answer("log(x)", Some("x != 0"), Some("x: positive"));
    assert_eq!(
        both.lines(Freshness::Stale),
        [
            "function-value (source 1, settings 3, stale): log(x)",
            "condition (source 1, settings 3, stale): x != 0",
            "assumptions (source 1, settings 3, stale): x: positive",
        ]
    );
    let assumptions = answer("log(x)", None, Some("x: positive"));
    let lines = assumptions.lines(Freshness::Current);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1], "assumptions (source 1, settings 3): x: positive");
    // Any other item is the line that `render` gives.
    for one in [
        answer("log(x)", None, None),
        item(Content::Value("1/2".to_string())),
        item(Content::State("Undecided".to_string())),
        error(ErrorKind::Syntax, Place::Line),
        item(Content::Unreadable(Unreadable::NotUtf8)),
    ] {
        assert_eq!(
            one.lines(Freshness::Current),
            [one.render(Freshness::Current)]
        );
        assert!(one.details_within(Freshness::Current, 100).is_empty());
    }
}

#[test]
fn the_lines_of_an_item_share_their_bound() {
    // The texts of 6, 10 and 30 bytes within the bound, and how many bytes
    // of each are shown.
    let texts = ["a".repeat(6), "b".repeat(10), "c".repeat(30)];
    let item = answer(&texts[0], Some(&texts[1]), Some(&texts[2]));
    for (bound, shown) in [
        (0, [0, 0, 0]),
        (1, [0, 0, 1]),
        (15, [5, 5, 5]),
        (20, [6, 7, 7]),
        (30, [6, 10, 14]),
        (45, [6, 10, 29]),
        (46, [6, 10, 30]),
        (usize::MAX, [6, 10, 30]),
    ] {
        let lines = item.lines_within(Freshness::Current, bound);
        for ((line, text), shown) in lines.iter().zip(&texts).zip(shown) {
            let (_, after) = line.split_once("): ").unwrap();
            let cut = if shown == text.len() {
                String::new()
            } else {
                format!(" ... ({} bytes)", text.len())
            };
            assert_eq!(after, format!("{}{cut}", &text[..shown]), "within {bound}");
        }
        let first = shown[0];
        assert_eq!(
            lines[1..],
            item.details_within(Freshness::Current, bound - first)
        );
    }
}

#[test]
fn a_long_value_does_not_push_out_its_condition() {
    let long = "1".repeat(MAX_DISPLAY_BYTES);
    let item = answer(&long, Some("x != 0"), None);
    let lines = item.lines(Freshness::Current);
    assert!(lines[0].ends_with(" ... (65536 bytes)"));
    assert_eq!(lines[1], "condition (source 1, settings 3): x != 0");
}

#[test]
fn an_error_in_an_operand_ends_with_its_location() {
    let location = Location {
        operand: 0,
        frames: vec![Frame {
            name: "ineq".to_string(),
            operand: 0,
        }],
    };
    assert!(location.is_input());
    let inside = |location: &Location, place| {
        item(Content::ErrorAt {
            kind: ErrorKind::OutsideDomain,
            location: location.clone(),
            place,
            characters: None,
        })
        .render(Freshness::Current)
    };
    assert_eq!(
        inside(&location, TextPlace::Input(items(2..5))),
        "error (source 1, settings 3): OutsideDomain at items 2..5 (location 0>ineq#0)"
    );
    let operand = Location {
        operand: 2,
        frames: Vec::new(),
    };
    assert!(!operand.is_input());
    assert_eq!(
        inside(&operand, TextPlace::Operand(Some(0..4))),
        "error (source 1, settings 3): OutsideDomain at bytes 0..4 (location 2)"
    );
    assert_eq!(
        inside(&operand, TextPlace::Operand(None)),
        "error (source 1, settings 3): OutsideDomain (location 2)"
    );
}

#[test]
fn an_error_in_the_line_of_an_operand_names_the_operand() {
    let shown = |frames: Vec<Frame>, place| {
        item(Content::ErrorAt {
            kind: ErrorKind::DivisionByZero,
            location: Location { operand: 2, frames },
            place: TextPlace::OperandLine(place),
            characters: None,
        })
        .render(Freshness::Current)
    };
    assert_eq!(
        shown(Vec::new(), items(5..8)),
        "error (source 1, settings 3): DivisionByZero at items 5..8 of operand 2"
    );
    assert_eq!(
        shown(Vec::new(), Place::Line),
        "error (source 1, settings 3): DivisionByZero on the whole line of operand 2"
    );
    // Inside another calculation the location says which one.
    let frame = Frame {
        name: "ineq".to_string(),
        operand: 0,
    };
    assert_eq!(
        shown(vec![frame], items(5..8)),
        "error (source 1, settings 3): DivisionByZero at items 5..8 of operand 2 \
         (location 2>ineq#0)"
    );
}

#[test]
fn a_copy_of_a_value_takes_its_condition_along_and_an_input_does_not() {
    let content = |item: DisplayItem| item.content;
    let whole = content(answer("log(x)", Some("x != 0"), Some("x: real")));
    assert_eq!(
        whole.copied_text().as_deref(),
        Some("log(x)\ncondition: x != 0\nassumptions: x: real")
    );
    assert_eq!(whole.input_text(), Some("log(x)"));
    let plain = content(answer("sin(x)", None, None));
    assert_eq!(plain.copied_text().as_deref(), Some("sin(x)"));
    let value = Content::Value("1/2".to_string());
    assert_eq!(value.copied_text().as_deref(), Some("1/2"));
    assert_eq!(value.input_text(), Some("1/2"));

    // A factorization is copied, but it is no input although its text is an
    // expression.
    let factors = Content::Answer(Answer {
        kind: ValueKind::Factorization,
        text: "(-1 + x)*(1 + x)".to_string(),
        condition: None,
        assumptions: None,
    });
    assert_eq!(factors.copied_text().as_deref(), Some("(-1 + x)*(1 + x)"));
    assert_eq!(factors.input_text(), None);
    for none in [
        Content::State("Undecided".to_string()),
        content(error(ErrorKind::Syntax, Place::Line)),
        Content::Unreadable(Unreadable::NotUtf8),
    ] {
        assert_eq!((none.copied_text(), none.input_text()), (None, None));
    }
}

#[test]
fn seven_kinds_of_values_can_be_read_back() {
    let readable: Vec<(&str, &str)> = ValueKind::ALL
        .into_iter()
        .filter_map(|kind| Some((kind.name(), kind.start_symbol()?)))
        .collect();
    assert_eq!(
        readable,
        [
            ("term", "input"),
            ("function-value", "input"),
            ("real-algebraic", "input"),
            ("complex-algebraic", "input"),
            ("real-set", "set_input"),
            ("number-field", "field_input"),
            ("field-element", "element_input"),
        ]
    );
    let inputs = ValueKind::ALL.into_iter().filter(|kind| kind.is_input());
    assert_eq!(inputs.count(), 4);
    for kind in ValueKind::ALL {
        assert_eq!(ValueKind::from_name(kind.name()), Some(kind));
    }
    assert_eq!(ValueKind::from_name("Roots"), None);
}
