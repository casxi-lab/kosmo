//! The marks of errors on the input: where an error of kalyx is, the first
//! thing that is wrong with a line that is not submitted, and that a mark is
//! drawn only for the line, the versions and the submission that it is of.

use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate};
use kosmo_sdk::kosmo_jobs::{ErrorClass, OutcomeKind};
use kosmo_sdk::kosmo_math_model::InvalidKind;
use kosmo_sdk::kosmo_math_model::display::Location;
use kosmo_sdk::kosmo_math_model::presentation::{Node, NodeKind, PresentationTree};
use kosmo_sdk::kosmo_math_model::version::{ContextVersion, SettingsVersion, Versions};
use kosmo_sdk::kosmo_platform::accesskit;
use kosmo_sdk::kosmo_types::{KeyMeaning, NamedKey};
use kosmo_sdk::kosmo_ui::{FontTier, Runtime, UndoOutcome};

use super::tests::{
    Calc, calculator, deliver, first_round, largest_frame, press, submit_line, type_keys, value,
};
use super::*;
use crate::LARGEST_PARTS;

/// `sqrt(1/0)` typed, and what kalyx answers to it.
const LINE: &str = "sqrt(1/0";
const DIVISION: &str = "DivisionByZero\t5..8\t-\t-\t-\t-\tdivision by zero";

/// An error line with the fields `fields`.
fn error(fields: &str) -> (OutcomeKind, ErrorClass, &'static str, &str) {
    (OutcomeKind::Fault, ErrorClass::Outcome, "error", fields)
}

/// The text of the part of the formula that is marked, and what the error is.
fn marked(app: &Calc) -> Option<(String, String)> {
    fn find(node: &Node) -> Option<&Node> {
        match node.kind() {
            NodeKind::ErrorMark(inside) => Some(inside),
            _ => node.children().find_map(find),
        }
    }
    let (place, text) = app.error_in_line()?;
    let line = app.pad.line().snapshot();
    let tree = PresentationTree::of_structure(&line.content(), app.operation.start()).unwrap();
    let tree = tree.marked(place).unwrap();
    Some((find(tree.root()).unwrap().linear_text(), text))
}

/// The state of the input's node in the first frame, its description, and the
/// labels of the frame.
fn told(app: &mut Calc) -> (Option<accesskit::Invalid>, String, Vec<String>) {
    let (_, output) = first_round(app, FontTier::Standard);
    let nodes = output.accessibility.into_iter();
    let nodes: Vec<_> = nodes.flat_map(|(_, update)| update.nodes).collect();
    let mut inputs = nodes.iter().map(|(_, node)| node);
    let input = inputs.find(|node| node.role() == accesskit::Role::TextInput);
    let input = input.unwrap();
    let labels = nodes
        .iter()
        .filter(|(_, node)| node.role() == accesskit::Role::Label);
    let labels = labels.filter_map(|(_, node)| node.label().or(node.value()));
    let description = input.description().unwrap_or_default().to_owned();
    (
        input.invalid(),
        description,
        labels.map(str::to_owned).collect(),
    )
}

#[test]
fn an_error_of_kalyx_is_marked_on_its_part_of_the_formula() {
    for (keys, fields, part, what) in [
        (
            "x/1/0",
            "DivisionByZero\t3..6\t-\t-\t-\t-\tm",
            "1/0",
            "DivisionByZero",
        ),
        (LINE, DIVISION, "1/0", "DivisionByZero"),
        (
            "piecewise(1/0\u{2192} > 1,1,2",
            "DivisionByZero\t10..13\t-\t-\t-\t-\tm",
            "1/0",
            "DivisionByZero",
        ),
        (
            "rootn(8,1/0",
            "DivisionByZero\t9..12\t-\t-\t-\t-\tm",
            "1/0",
            "DivisionByZero",
        ),
        // Without a place it is about the whole line.
        (
            "sqrt(x",
            "UnknownSymbol\t-\t-\t-\t-\t-\tm",
            "sqrt(x)",
            "UnknownSymbol",
        ),
        // A kind that the result explains is explained here too.
        (
            "2+rootn(8,0",
            "OutsideDomain\t2..13\t-\t-\t-\t-\tm",
            "rootn(8, 0)",
            "OutsideDomain: A function or the operation is not defined for this input",
        ),
    ] {
        let (mut app, mut jobs) = calculator();
        type_keys(&mut app, keys);
        let (invalid, place, _) = told(&mut app);
        assert_eq!((marked(&app), invalid), (None, None), "{keys}");
        submit_line(&mut app, &mut jobs, error(fields), None);
        assert_eq!(marked(&app), None, "{keys}");
        deliver(&mut app, &mut jobs);
        let expected = (part.to_owned(), what.to_owned());
        assert_eq!(marked(&app), Some(expected), "{keys}");
        let (invalid, description, labels) = told(&mut app);
        assert_eq!(invalid, Some(accesskit::Invalid::True), "{keys}");
        assert_eq!(description, format!("{what}\n{place}"), "{keys}");
        // The result says it already.
        assert!(
            !labels.iter().any(|label| label == what),
            "{keys}: {labels:?}"
        );
    }
}

#[test]
fn a_line_that_is_wrong_is_not_submitted_and_shows_its_first_error() {
    let execute = KeyMeaning::Named(NamedKey::EXECUTE);
    for (keys, part, english, german) in [
        (
            "sqrt(4,1",
            ",",
            "This comma is one too many",
            "Dieses Komma ist zu viel",
        ),
        (
            "piecewise(true,x > 0,1",
            ">",
            "A condition cannot be used as a value",
            "Eine Bedingung ist kein Wert",
        ),
        // The comparison before the second sign is a condition.
        (
            "piecewise(0 < x < 1,1,2",
            "<",
            "A condition cannot be used as a value",
            "Eine Bedingung ist kein Wert",
        ),
        (
            "piecewise(x = 0,x,-x",
            "=",
            "An = cannot stand here; == compares two values",
            "Ein = passt hier nicht; == vergleicht zwei Werte",
        ),
        (
            "1+)",
            ")",
            "This bracket closes nothing",
            "Diese Klammer schließt nichts",
        ),
        (
            "1.2.3+x",
            "1.2.3",
            "This is not a number",
            "Das ist keine Zahl",
        ),
        (
            "1+!",
            "!",
            "This character cannot be read",
            "Dieses Zeichen ist nicht lesbar",
        ),
        (
            "derivative(x,2,1)",
            "2",
            "Only a name can stand here",
            "Hier kann nur ein Name stehen",
        ),
        (
            "substitute(x,x = 1,x = 2)",
            "x",
            "This name already has a value",
            "Dieser Name hat schon einen Wert",
        ),
        // The first of two.
        (
            "sin(1,2)+)",
            ",",
            "This comma is one too many",
            "Dieses Komma ist zu viel",
        ),
    ] {
        let (mut app, _jobs) = calculator();
        type_keys(&mut app, keys);
        let line = app.pad.line().clone();
        let (_, place, _) = told(&mut app);
        press(&mut app, execute);
        assert_eq!(app.pad.line(), &line, "{keys}");
        assert!(app.pad.history().is_empty(), "{keys}");
        assert_eq!(
            marked(&app),
            Some((part.to_owned(), english.to_owned())),
            "{keys}"
        );
        let (invalid, description, labels) = told(&mut app);
        assert_eq!(invalid, Some(accesskit::Invalid::True), "{keys}");
        assert_eq!(description, format!("{english}\n{place}"), "{keys}");
        assert!(
            labels.iter().any(|label| label == english),
            "{keys}: {labels:?}"
        );
        app.set_locale(Locale::De);
        let (_, description, labels) = told(&mut app);
        assert!(
            description.starts_with(&format!("{german}\n")),
            "{description}"
        );
        assert!(
            labels.iter().any(|label| label == german),
            "{keys}: {labels:?}"
        );
        // Moving the cursor leaves the line wrong; an edit changes it.
        app.edit(Edit::MoveToStart, MonoTime::ZERO);
        assert!(marked(&app).is_some(), "{keys}");
        app.edit(Edit::TypeChar('1'), MonoTime::ZERO);
        assert_eq!(marked(&app), None, "{keys}");
        assert_eq!(told(&mut app).0, None, "{keys}");
    }
}

#[test]
fn after_a_correction_the_next_thing_that_is_wrong_is_marked() {
    let (mut app, _jobs) = calculator();
    type_keys(&mut app, "sin(1,2)+)");
    let execute = KeyMeaning::Named(NamedKey::EXECUTE);
    let part = |app: &Calc| marked(app).map(|(part, _)| part);
    press(&mut app, execute);
    assert_eq!(part(&app).as_deref(), Some(","));
    // The cursor goes behind the 2, which goes with the comma.
    for key in [
        NamedKey::LEFT,
        NamedKey::LEFT,
        NamedKey::LEFT,
        NamedKey::DELETE,
        NamedKey::DELETE,
    ] {
        press(&mut app, KeyMeaning::Named(key));
    }
    assert_eq!(part(&app), None);
    press(&mut app, execute);
    assert_eq!(part(&app).as_deref(), Some(")"));
}

/// A calculation with a result comes back from the history. While one sign of it is
/// another one it is wrong, and with the right one it has its result again.
#[test]
fn a_line_with_a_result_is_marked_while_a_change_makes_it_wrong() {
    let (mut app, mut jobs) = calculator();
    type_keys(&mut app, "piecewise(x > 0,x,-x");
    let entry = submit_line(&mut app, &mut jobs, value("x"), None);
    deliver(&mut app, &mut jobs);
    app.pad.clear().unwrap();
    app.run_at_entry(REUSE_INPUT, entry, MonoTime::ZERO);
    let line = app.input().value().to_owned();
    // The cursor goes from behind the formula to behind the sign in the condition.
    let mut steps = 0..20;
    while app.pad.line().cursor_path() != "0.condition.3" {
        assert!(steps.next().is_some(), "{}", app.pad.line().cursor_path());
        app.edit(Edit::MoveLeft, MonoTime::ZERO);
    }
    app.edit(Edit::DeleteBackward, MonoTime::ZERO);
    type_keys(&mut app, "=");
    press(&mut app, KeyMeaning::Named(NamedKey::EXECUTE));
    let what = "An = cannot stand here; == compares two values";
    assert_eq!(marked(&app), Some(("=".to_owned(), what.to_owned())));
    assert_eq!(app.pad.history().len(), 1);

    app.edit(Edit::DeleteBackward, MonoTime::ZERO);
    type_keys(&mut app, ">");
    assert_eq!((marked(&app), told(&mut app).0), (None, None));
    assert_eq!(app.input().value(), line);
    submit_line(&mut app, &mut jobs, value("x"), None);
    deliver(&mut app, &mut jobs);
    assert_eq!(app.pad.history().len(), 2);
    assert_eq!((marked(&app), told(&mut app).0), (None, None));
    let shown = app.record();
    let result = shown.iter().find(|line| line.starts_with("result "));
    let result = result.unwrap();
    assert!(
        !result.contains("stale") && result.ends_with(": x"),
        "{result}"
    );
}

/// The error of kalyx is still that of the current line after a change of the
/// operation. What is wrong with the line for the new one is said first.
#[test]
fn what_is_wrong_with_the_line_is_marked_before_the_error_of_a_result() {
    let (mut app, mut jobs) = calculator();
    let mut runtime = Runtime::new();
    let mut select = |app: &mut Calc, operation: Operation| {
        let id = operation.command();
        let command = Command { id, text: None };
        let _ = runtime.dispatch_command(app, &command, MonoTime::from_nanos(1));
    };
    select(&mut app, Operation::IneqX);
    type_keys(&mut app, "x > 1/0");
    let place = "DivisionByZero\t4..7\t-\t-\t-\t-\tdivision by zero";
    submit_line(&mut app, &mut jobs, error(place), None);
    deliver(&mut app, &mut jobs);
    let part = |app: &Calc| marked(app).map(|(part, _)| part);
    let of_kalyx = part(&app);
    assert!(of_kalyx.is_some());
    select(&mut app, Operation::Eval);
    assert_eq!(part(&app), of_kalyx);
    press(&mut app, KeyMeaning::Named(NamedKey::EXECUTE));
    assert_eq!(part(&app).as_deref(), Some(">"));
}

#[test]
fn an_unfinished_line_moves_the_cursor_to_its_first_hole_and_marks_nothing() {
    for (keys, path) in [
        ("rootn(8", "0.degree.0"),
        ("piecewise(x,1,2", "0.condition.1"),
    ] {
        let (mut app, _jobs) = calculator();
        type_keys(&mut app, keys);
        press(&mut app, KeyMeaning::Named(NamedKey::EXECUTE));
        assert_eq!(app.pad.line().cursor_path(), path, "{keys}");
        assert_eq!(marked(&app), None, "{keys}");
        assert_eq!(told(&mut app).0, None, "{keys}");
    }
}

/// The calculator with [`LINE`] submitted, its error held back at a gate.
fn waiting() -> (Calc, Jobs<ControllableBackend>) {
    let (mut app, mut jobs) = calculator();
    type_keys(&mut app, LINE);
    submit_line(&mut app, &mut jobs, error(DIVISION), Some(Gate::Finished));
    (app, jobs)
}

#[test]
fn an_edit_removes_the_mark_and_undoing_it_does_not_bring_it_back() {
    let edits = |app: &mut Calc| {
        app.edit(Edit::TypeChar('1'), MonoTime::ZERO);
        assert_eq!(marked(app), None);
        assert_eq!(app.pad.undo(), Ok(UndoOutcome::Applied));
    };
    // The error arrives before the edit.
    let (mut app, mut jobs) = waiting();
    let line = app.pad.line().snapshot();
    jobs.layer_mut().controllable().release(0, Gate::Finished);
    deliver(&mut app, &mut jobs);
    assert!(marked(&app).is_some());
    edits(&mut app);
    // The same formula, but a later version of the line.
    assert_eq!(app.pad.line().snapshot().items(), line.items());
    assert_eq!(marked(&app), None);
    assert_eq!(told(&mut app).0, None);

    // It arrives after the edit, and after the edit was undone.
    for undone in [false, true] {
        let (mut app, mut jobs) = waiting();
        if undone {
            edits(&mut app);
        } else {
            app.edit(Edit::TypeChar('1'), MonoTime::ZERO);
        }
        jobs.layer_mut().controllable().release(0, Gate::Finished);
        deliver(&mut app, &mut jobs);
        assert_eq!(marked(&app), None, "undone: {undone}");
    }

    // What kosmo itself found wrong goes in the same way.
    let (mut app, _jobs) = calculator();
    type_keys(&mut app, "sqrt(4,1");
    press(&mut app, KeyMeaning::Named(NamedKey::EXECUTE));
    assert!(marked(&app).is_some());
    edits(&mut app);
    assert_eq!(marked(&app), None);
}

#[test]
fn an_error_is_marked_only_for_the_versions_and_the_submission_that_it_is_of() {
    // The versions of the result beside those of the calculator, 5 and 5.
    for (context, settings, shown) in [
        (5, 5, true),
        (5, 4, false),
        (5, 6, false),
        (4, 5, false),
        (6, 5, false),
    ] {
        let (mut app, mut jobs) = calculator();
        app.pad = Scratchpad::with_versions(ContextVersion::new(5), SettingsVersion::new(5));
        type_keys(&mut app, LINE);
        let submission = submit_line(&mut app, &mut jobs, error(DIVISION), None);
        let source = app.pad.versions().source;
        let content = Content::Error {
            kind: ErrorKind::DivisionByZero,
            place: Place::Line,
            characters: None,
        };
        let of_result = Versions {
            source,
            context: ContextVersion::new(context),
            settings: SettingsVersion::new(settings),
        };
        let result = Tagged {
            value: DisplayItem {
                versions: of_result,
                content,
            },
            versions: of_result,
            submission,
        };
        // It was current when it arrived.
        let _ = app.slot.deliver(result, of_result, Some(&submission));
        assert_eq!(marked(&app).is_some(), shown, "{context} {settings}");
    }

    // The same line submitted twice: the error of the first one arrives before
    // and after the second submission, and then that of the second.
    for late in [false, true] {
        let (mut app, mut jobs) = waiting();
        let first = |app: &mut Calc, jobs: &mut Jobs<ControllableBackend>| {
            jobs.layer_mut().controllable().release(0, Gate::Finished);
            deliver(app, jobs);
        };
        if !late {
            first(&mut app, &mut jobs);
            assert!(marked(&app).is_some());
        }
        submit_line(&mut app, &mut jobs, error(DIVISION), Some(Gate::Finished));
        assert_eq!(marked(&app), None, "late: {late}");
        if late {
            first(&mut app, &mut jobs);
            assert_eq!(marked(&app), None);
        }
        jobs.layer_mut().controllable().release(1, Gate::Finished);
        deliver(&mut app, &mut jobs);
        assert!(marked(&app).is_some(), "late: {late}");
    }
}

#[test]
fn another_operation_takes_away_what_was_wrong_for_the_one_before() {
    for (command, chosen) in [
        (Operation::IneqX.command(), Operation::IneqX),
        (SWITCH_OPERATION, Operation::DiffX),
    ] {
        let (mut app, _jobs) = calculator();
        type_keys(&mut app, "x > 0");
        press(&mut app, KeyMeaning::Named(NamedKey::EXECUTE));
        assert_eq!(marked(&app).map(|(part, _)| part).as_deref(), Some(">"));
        let mut runtime = Runtime::new();
        let mut select = |app: &mut Calc, id| {
            let command = Command { id, text: None };
            let _ = runtime.dispatch_command(app, &command, MonoTime::from_nanos(1));
        };
        // The current one again changes nothing.
        select(&mut app, Operation::Eval.command());
        assert!(marked(&app).is_some());
        select(&mut app, command);
        assert_eq!(app.operation(), chosen);
        assert_eq!(marked(&app), None);
        select(&mut app, Operation::Eval.command());
        assert_eq!(marked(&app), None);
    }
}

/// There is one line of text below the input at a time. The reason of a rejected
/// edit is the newer one, and when the next key removes it the line is as wrong
/// as before.
#[test]
fn the_reason_of_a_rejected_edit_stands_before_what_is_wrong_with_the_line() {
    let (mut app, _jobs) = calculator();
    type_keys(&mut app, "sqrt(4,1");
    press(&mut app, KeyMeaning::Named(NamedKey::EXECUTE));
    let wrong = "This comma is one too many";
    let refused = "This character cannot be typed here";
    let below = |app: &mut Calc| {
        let (invalid, _, labels) = told(app);
        assert!(invalid.is_some());
        let mut labels = labels.into_iter();
        let labels: Vec<_> = labels
            .by_ref()
            .filter(|label| label == wrong || label == refused)
            .collect();
        labels
    };
    assert_eq!(below(&mut app), [wrong]);
    press(&mut app, KeyMeaning::Char(';'));
    assert_eq!(below(&mut app), [refused]);
    press(&mut app, KeyMeaning::Named(NamedKey::LEFT));
    assert_eq!(below(&mut app), [wrong]);
}

#[test]
fn an_error_that_nothing_in_the_line_causes_is_not_marked() {
    let error = |kind, place| Content::Error {
        kind,
        place,
        characters: None,
    };
    let place = Place::Position(calculator().0.pad.line().cursor());
    for kind in [
        ErrorKind::Cancelled,
        ErrorKind::DeadlineExceeded,
        ErrorKind::Internal,
    ] {
        assert_eq!(place_of_error(&error(kind.clone(), Place::Line)), None);
        let at = error(kind.clone(), place);
        assert_eq!(place_of_error(&at), Some((&kind, place)));
    }
    for kind in [ErrorKind::Syntax, ErrorKind::NotPolynomial] {
        let whole = error(kind.clone(), Place::Line);
        assert_eq!(place_of_error(&whole), Some((&kind, Place::Line)));
    }
    // An error in a text that is not the line is about all of it.
    let at = |operand, place| Content::ErrorAt {
        kind: ErrorKind::DivisionByZero,
        location: Location {
            operand,
            frames: Vec::new(),
        },
        place,
        characters: None,
    };
    let kind = ErrorKind::DivisionByZero;
    for (content, expected) in [
        (at(0, TextPlace::Input(place)), place),
        (at(1, TextPlace::Operand(Some(0..1))), Place::Line),
        (at(1, TextPlace::OperandLine(place)), Place::Line),
    ] {
        assert_eq!(place_of_error(&content), Some((&kind, expected)));
    }
    assert_eq!(place_of_error(&Content::Value("1".to_owned())), None);
}

/// Every kind of what can be wrong with a line.
const KINDS: [InvalidKind; 9] = [
    InvalidKind::MalformedNumber,
    InvalidKind::SurplusRightBracket,
    InvalidKind::SurplusComma,
    InvalidKind::MisplacedCondition,
    InvalidKind::MisplacedEquals,
    InvalidKind::NotAName,
    InvalidKind::RepeatedName,
    InvalidKind::UnreadableCharacter,
    InvalidKind::UnexpectedToken,
];

/// The window has room for the text below the input at every font size, with a
/// formula that is higher than its place and a job that runs, and the text draws
/// no more than the share of the small parts in the largest frame.
#[test]
fn what_is_wrong_with_the_line_has_room_below_the_input() {
    let [.., [most_items, most_commands]] = LARGEST_PARTS;
    let mut messages: Vec<&str> = Vec::new();
    for kind in KINDS {
        messages.push(explanation_of_invalid(kind).key());
        for locale in [Locale::En, Locale::De] {
            let what = format!("{kind:?} in {locale:?}");
            let (mut app, mut jobs) = calculator();
            app.set_locale(locale);
            type_keys(&mut app, "y");
            submit_line(&mut app, &mut jobs, error(DIVISION), Some(Gate::Finished));
            app.set_progress_phase(Some(40));
            app.pad.clear().unwrap();
            let wrong = |app: &mut Calc| {
                let line = app.pad.line();
                let fragment = line.snapshot().line();
                app.wrong = Some((line.version(), Invalid { kind, fragment }));
            };
            wrong(&mut app);
            let (items, commands) = largest_frame(&mut app);
            assert!(items <= most_items, "{what}: {items} items");
            assert!(commands <= most_commands, "{what}: {commands} commands");

            type_keys(&mut app, "1/2/3/4/5/6/7/8/9/8/7/6");
            wrong(&mut app);
            for tier in FontTier::ALL {
                let (runtime, _) = first_round(&mut app, tier);
                let boxes = runtime.layout(SurfaceId::new(1)).unwrap().boxes();
                let mut children = boxes.iter().filter(|laid| laid.parent == Some(0));
                let below = children.find(|laid| laid.key == Key::new(4)).unwrap();
                let bottom = below.position.y.units() + below.size.height().units();
                let surface = crate::SURFACE_HEIGHT.cast_signed() * 64;
                assert!(bottom <= surface, "{what} at {tier:?}: {bottom}");
            }
        }
    }
    // Each has a text of its own.
    messages.sort_unstable();
    messages.dedup();
    assert_eq!(messages.len(), KINDS.len());
}
