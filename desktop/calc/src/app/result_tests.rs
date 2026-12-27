//! The parts of the result in the calculator, by keys: going there and away, and
//! copying a part or putting it into the line.

use kosmo_sdk::kosmo_jobs::controllable::Gate;
use kosmo_sdk::kosmo_jobs::{ErrorClass, OutcomeKind};
use kosmo_sdk::kosmo_math_model::version::{ContextVersion, SettingsVersion};
use kosmo_sdk::kosmo_platform::ClipboardPort as _;
use kosmo_sdk::kosmo_types::{KeyMeaning, NamedKey};
use kosmo_sdk::kosmo_ui::{FontTier, JobPort as _, MIME_TEXT_PLAIN};

use super::panel::tests::Window;
use super::tests::{Calc, calculator, deliver, submit, value};
use super::*;

const CTRL: u16 = 0x01;
const ALT: u16 = 0x04;

type Outcome<'a> = (OutcomeKind, ErrorClass, &'static str, &'a str);

/// An answer line with the fields `fields`: a kind of value, its text, its
/// condition and its assumptions.
const fn answer(fields: &str) -> Outcome<'_> {
    (OutcomeKind::Value, ErrorClass::NoError, "answer", fields)
}

#[test]
fn a_result_that_is_waited_for_says_so_while_no_older_one_is_there() {
    let result = |app: &Calc| {
        let view = app.result();
        (view.text().map(str::to_owned), view.color())
    };
    let waits = |source: u64| {
        let text = format!("pending (source {source}, settings 0)");
        (Some(text), Some(ColorToken::TextSecondary))
    };
    let gate = Some(Gate::Finished);
    let (mut app, mut jobs) = calculator();
    assert_eq!(result(&app), (None, None));
    submit(&mut app, &mut jobs, "1/2", value("1/2"), gate);
    let source = app.pad.versions().source.get();
    assert_eq!(result(&app), waits(source));
    assert!(
        app.record()
            .contains(&format!("result {}", waits(source).0.unwrap()))
    );
    // There is nothing in it to go to or to copy.
    assert!(!app.result_has_parts());
    assert_eq!(app.shown_result(), None);
    // An entry that was deleted gets its result all the same.
    app.delete_entry(app.pad.latest().unwrap());
    assert_eq!(result(&app), waits(source));
    // The result of a line that was changed goes only to its entry.
    app.edit(Edit::TypeChar('1'), MonoTime::ZERO);
    assert_eq!(result(&app), (None, None));

    // The last submission counts, and no older result is hidden.
    submit(&mut app, &mut jobs, "2+3", value("5"), gate);
    let source = app.pad.versions().source.get();
    assert_eq!(result(&app), waits(source));
    jobs.layer_mut().controllable().release(0, Gate::Finished);
    deliver(&mut app, &mut jobs);
    assert_eq!(result(&app), waits(source));
    jobs.layer_mut().controllable().release(1, Gate::Finished);
    deliver(&mut app, &mut jobs);
    let five = format!("value (source {source}, settings 0): 5");
    assert_eq!(result(&app).0, Some(five));
    submit(&mut app, &mut jobs, "4+5", value("9"), gate);
    let five = format!("value (source {source}, settings 0, stale): 5");
    assert_eq!(result(&app).0, Some(five));

    // A job that ends without a result leaves none.
    let (mut app, mut jobs) = calculator();
    let id = submit(&mut app, &mut jobs, "1", value("1"), Some(Gate::Between(0)));
    assert!(result(&app).0.is_some());
    jobs.cancel(&id);
    jobs.layer_mut().controllable().release(0, Gate::Between(0));
    deliver(&mut app, &mut jobs);
    assert_eq!(result(&app), (None, None));
}

/// The window after the calculation of `text` gave `outcome`, with `line` typed
/// into the empty line since.
fn window(text: &str, outcome: Outcome<'_>, line: Option<&str>) -> Window {
    let (mut app, mut jobs) = calculator();
    submit(&mut app, &mut jobs, text, outcome, None);
    deliver(&mut app, &mut jobs);
    if line.is_some() {
        app.pad.clear().unwrap();
    }
    let mut window = Window::over(app, jobs);
    window.typed(line.unwrap_or_default());
    window
}

impl Window {
    /// Goes to the result and there by the arrow keys `steps`.
    fn go(&mut self, steps: &[NamedKey]) {
        self.key(KeyMeaning::Char(']'), CTRL);
        assert_eq!(self.app().focused_place(), FocusPlace::Result);
        steps.iter().for_each(|step| self.named(*step));
    }

    /// The selected part of the result, as the record shows it.
    fn part(&self) -> Option<String> {
        let record = self.app().record();
        let part = record
            .last()
            .and_then(|line| line.strip_prefix("selected "));
        part.map(str::to_owned)
    }

    /// The lines of the record about the result and the history.
    fn kept(&self) -> Vec<String> {
        let record = self.app().record();
        let kept = record.into_iter().filter(|line| {
            ["result ", "history ", "entry "]
                .iter()
                .any(|start| line.starts_with(start))
        });
        kept.collect()
    }

    fn copied(&mut self) -> String {
        self.key(KeyMeaning::Char('c'), CTRL);
        let data = self.backend.get_clipboard(self.main, MIME_TEXT_PLAIN);
        String::from_utf8(data.unwrap().unwrap().bytes).unwrap()
    }

    /// The state of the command that puts a part into the line.
    fn reuse(&self) -> CommandState {
        let states = self.app().command_states(KeyMapProfile::Host);
        take_command_state(&states, REUSE_RESULT)
    }
}

const DOWN: NamedKey = NamedKey::DOWN;
const RIGHT: NamedKey = NamedKey::RIGHT;

#[test]
fn a_part_goes_to_the_cursor_in_brackets_where_it_needs_them() {
    let denominator = &[DOWN, RIGHT][..];
    for (steps, part, line, expected) in [
        (&[][..], "1/(x+1)", "", "1/(x+1) cursor 1"),
        (&[], "1/(x+1)", "2^", "2^(1/(x+1)) cursor 1.exponent.1"),
        (&[DOWN], "1", "2*", "2*1 cursor 3"),
        // The brackets that the fraction bar replaces go only where they are needed.
        (denominator, "(x+1)", "", "x+1 cursor 3"),
        (denominator, "(x+1)", "2*", "2*(x+1) cursor 7"),
        (denominator, "(x+1)", "2^", "2^(x+1) cursor 1.exponent.3"),
        (&[DOWN, RIGHT, DOWN], "x", "2*", "2*x cursor 3"),
    ] {
        let mut window = window("1/(x+1)", value("1/(x+1)"), Some(line));
        let (before, kept) = (window.line(), window.kept());
        window.go(steps);
        assert_eq!(window.part().unwrap(), format!("value {part}"));
        window.named(NamedKey::EXECUTE);
        assert_eq!(window.line(), expected, "{part} in {line:?}");
        assert_eq!(window.app().focused_place(), FocusPlace::Line);
        assert_eq!(window.app().result_reading().selected(), None);
        assert_eq!(window.below(), None);
        assert_eq!(window.kept(), kept);
        // It is one step.
        window.key(KeyMeaning::Char('z'), CTRL);
        assert_eq!((window.line(), window.kept()), (before, kept));
    }
}

#[test]
fn a_part_takes_the_place_of_what_is_selected_in_the_line() {
    let mut window = window("1/(x+1)", value("1/(x+1)"), None);
    window.key(KeyMeaning::Char('a'), CTRL);
    window.go(&[DOWN, RIGHT]);
    // What is selected in the result is copied, and not the line.
    assert_eq!(window.copied(), "(x+1)");
    window.key(KeyMeaning::Char('x'), CTRL);
    let error = window.app().last_copy_error();
    assert_eq!(error, Some(CopyError::ReadOnly));
    assert!(window.app().can_copy() && !window.app().can_cut());
    window.named(NamedKey::EXECUTE);
    assert_eq!(window.line(), "x+1 cursor 3");
}

#[test]
fn a_part_that_is_too_long_is_not_copied_and_the_line_below_the_input_says_so() {
    // The first factor has 4,096 bytes with its brackets, and then one more.
    let sum = |bytes: usize| format!("({}x)", "1+".repeat((bytes - 3) / 2));
    let most = sum(4_095).replacen("(1+", "(10+", 1);
    let more = sum(4_097);
    assert_eq!((most.len(), more.len()), (4_096, 4_097));
    for (locale, note) in [
        (
            Locale::En,
            "Not copied: the text has 4097 bytes, and the clipboard takes 4096",
        ),
        (
            Locale::De,
            "Nicht kopiert: Der Text hat 4097 Byte, und die Zwischenablage fasst 4096",
        ),
    ] {
        let whole = format!("{more}*{most}");
        let mut window = window("x", value(&whole), Some("7"));
        window.shell.app_mut().set_locale(locale);
        window.key(KeyMeaning::Char('a'), CTRL);
        assert_eq!(window.copied(), "7");
        window.go(&[DOWN]);
        assert_eq!(window.copied(), "7");
        assert_eq!(window.below().as_deref(), Some(note));
        let part = window.part().unwrap();
        assert_eq!(part.len(), "value ".len() + 4_097);
        // The other factor is just short enough.
        while window.part().unwrap().len() != "value ".len() + 4_096 {
            window.named(RIGHT);
        }
        assert_eq!(window.copied(), most);
        assert_ne!(window.below().as_deref(), Some(note));
    }
}

#[test]
fn a_part_of_a_stale_result_is_copied_and_goes_into_the_line() {
    let mut window = window("1/(x+1)", value("1/(x+1)"), Some("2*"));
    window.go(&[DOWN, RIGHT]);
    let stale = |window: &Window| window.kept()[0].contains(", stale)");
    assert!(stale(&window));
    assert_eq!(window.copied(), "(x+1)");
    window.named(NamedKey::EXECUTE);
    assert_eq!(window.line(), "2*(x+1) cursor 7");
    assert!(stale(&window));
}

#[test]
fn a_part_that_the_line_does_not_take_says_why_in_the_menu_and_to_the_key() {
    let kind = "The line cannot take this result";
    let part = "The line cannot take this part";
    let deep = "The formula is nested too deep";
    // The whole value is too deep to be read back, and so is its denominator.
    let deeper = format!("{}x{}", "(1+".repeat(300), ")".repeat(300));
    let unread = format!("y/{deeper}");
    let cases: [(Outcome<'_>, &str, &[NamedKey], &str); 7] = [
        (answer("real-set\tIoi(1)\t-\t-"), "", &[], kind),
        // Its end is no operand of the line either.
        (answer("real-set\tIoi(1)\t-\t-"), "", &[DOWN], kind),
        // A sign, and a condition.
        (value("x+1"), "", &[DOWN, RIGHT], part),
        (answer("function-value\tx\tx != 0\t-"), "", &[RIGHT], part),
        (value(&unread), "", &[], kind),
        (value(&unread), "", &[DOWN, RIGHT], part),
        // A line that has no room for it.
        (value("1/(1/(1/(x+1)))"), &"1^".repeat(70), &[], deep),
    ];
    for (outcome, line, steps, reason) in cases {
        let mut window = window("x", outcome, Some(line));
        window.go(steps);
        let state = window.reuse();
        assert_eq!(
            (state.enabled, state.reason.as_deref()),
            (false, Some(reason))
        );
        let (line, selected) = (window.line(), window.part());
        assert_eq!(window.below(), None);
        window.named(NamedKey::EXECUTE);
        assert_eq!(window.below().as_deref(), Some(reason), "{outcome:?}");
        let color = window.app().notice().map(|(_, color)| color);
        assert_eq!(color, Some(ColorToken::Error));
        assert_eq!((window.line(), window.part()), (line, selected));
        assert_eq!(window.app().focused_place(), FocusPlace::Result);
        if reason == part {
            window.shell.app_mut().set_locale(Locale::De);
            let german = "Die Zeile kann diesen Teil nicht aufnehmen";
            assert_eq!(window.below().as_deref(), Some(german));
            assert_eq!(window.reuse().reason.as_deref(), Some(german));
        }
        // The next key takes it away.
        window.named(NamedKey::LEFT);
        assert_eq!(window.below(), None);
    }
}

#[test]
fn the_conditions_that_do_not_go_into_the_line_are_named() {
    // Also when the whole value goes there.
    for (steps, part, line) in [
        (&[DOWN, RIGHT][..], "(x+1)", "x+1 cursor 3"),
        (&[], "1/(x+1)", "1/(x+1) cursor 1"),
    ] {
        let conditional = answer("function-value\t1/(x+1)\tx != -1\tx: real");
        let mut window = window("1/(x+1)", conditional, Some(""));
        window.go(steps);
        assert_eq!(window.part().unwrap(), format!("value {part}"));
        assert!(window.reuse().enabled);
        window.named(NamedKey::EXECUTE);
        assert_eq!(window.line(), line);
        let note = "Not in the line: if x != -1 assuming x: real";
        assert_eq!(window.below().as_deref(), Some(note));
        let color = window.app().notice().map(|(_, color)| color);
        assert_eq!(color, Some(ColorToken::Text));
        window.typed("2");
        assert_eq!(window.below(), None);
        // The record says of what a part is one.
        window.go(&[RIGHT]);
        assert_eq!(window.part().as_deref(), Some("condition x != -1"));
        window.named(RIGHT);
        assert_eq!(window.part().as_deref(), Some("assumptions x: real"));
    }
}

/// The display server takes the window with it, and the focus is in the line of the next
/// one.
#[test]
fn the_result_is_left_when_the_display_server_is_lost() {
    let mut window = window("5/6", value("5/6"), None);
    window.go(&[DOWN, RIGHT]);
    assert_eq!(window.part().as_deref(), Some("value 6"));
    window.shell.app_mut().clear_all_aux_on_main_lost();
    assert_eq!(window.app().focused_place(), FocusPlace::Line);
    assert_eq!(window.app().result_reading().selected(), None);
    window.shell.runtime_mut().mark_view_dirty();
    window.settle();
    window.go(&[]);
    assert_eq!(window.part().as_deref(), Some("value 5/6"));
}

/// In another notation the whole number is selected where a part of it was, and a part
/// of a formula stays selected, whose numbers are always the same. What is copied and
/// goes into the line is exact, also when digits are left out of what is shown.
#[test]
fn a_part_of_a_number_is_exact_in_every_notation() {
    let long = format!("{}/7", "1".repeat(46));
    for (text, steps, part, in_decimals, decimals) in [
        ("1/3", &[DOWN][..], "1", "1/3", "0.333"),
        ("1/3", &[DOWN, RIGHT], "3", "1/3", "0.333"),
        ("x+1/3", &[DOWN, RIGHT, RIGHT, DOWN], "1", "1", "x+1/3"),
        (&long, &[DOWN, RIGHT], "7", &long, "15873015873"),
    ] {
        let mut window = window(text, value(text), None);
        window.key(KeyMeaning::Char('a'), CTRL);
        window.go(steps);
        assert_eq!(window.copied(), part);
        // Through the four notations, and as a decimal once more.
        for _ in 0..5 {
            window.key(KeyMeaning::Char('e'), CTRL);
            assert_eq!(window.app().focused_place(), FocusPlace::Result);
            assert_eq!(window.part(), Some(format!("value {in_decimals}")));
            assert_eq!(window.copied(), in_decimals);
        }
        let record = window.app().record();
        let result = record.iter().find(|line| line.starts_with("result "));
        assert!(result.unwrap().contains(decimals), "{record:?}");
        window.named(NamedKey::EXECUTE);
        assert!(window.line().starts_with(in_decimals), "{}", window.line());
        assert_eq!(window.app().input().value(), in_decimals);
    }
}

#[test]
fn a_result_without_parts_is_passed_by() {
    let failed = (
        OutcomeKind::Fault,
        ErrorClass::Outcome,
        "error",
        "DivisionByZero\t0..3\t-\t-\t-\t-\tdivision by zero",
    );
    let mut window = window("1/0", failed, None);
    let entry = FocusPlace::Entry(window.app().pad.latest().unwrap());
    for (key, place) in [
        (']', entry),
        (']', FocusPlace::Line),
        ('[', entry),
        ('[', FocusPlace::Line),
    ] {
        window.key(KeyMeaning::Char(key), CTRL);
        assert_eq!(window.app().focused_place(), place);
    }
}

#[test]
fn the_keys_of_each_profile_go_to_the_result_and_away_from_it() {
    for (profile, mods) in [(KeyMapProfile::Host, CTRL), (KeyMapProfile::Device, ALT)] {
        let mut window = window("1/(x+1)", value("1/(x+1)"), None);
        window.shell.runtime_mut().set_keymap_profile(profile);
        let entry = FocusPlace::Entry(window.app().pad.latest().unwrap());
        let (next, previous) = (KeyMeaning::Char(']'), KeyMeaning::Char('['));
        let (down, up) = (KeyMeaning::Named(DOWN), KeyMeaning::Named(NamedKey::UP));
        let line = window.line();
        for (key, mods, place) in [
            (next, mods, FocusPlace::Result),
            (next, mods, entry),
            (next, mods, FocusPlace::Line),
            (previous, mods, entry),
            (previous, mods, FocusPlace::Result),
            (previous, mods, FocusPlace::Line),
            (down, ALT, FocusPlace::Result),
            (down, ALT, entry),
            (up, ALT, FocusPlace::Result),
            (up, ALT, FocusPlace::Line),
            // The arrow key alone goes past the result, both ways.
            (down, 0, entry),
            (up, 0, FocusPlace::Line),
        ] {
            window.key(key, mods);
            assert_eq!(window.app().focused_place(), place);
            let whole = (place == FocusPlace::Result).then_some("value 1/(x+1)");
            let part = window.part().filter(|_| place != entry);
            assert_eq!(part.as_deref(), whole);
        }
        // There the arrow keys stay in the result, also where nothing is that way.
        for (key, part) in [
            (up, "1/(x+1)"),
            (down, "1"),
            (down, "1"),
            (KeyMeaning::Named(NamedKey::LEFT), "1"),
            (KeyMeaning::Named(RIGHT), "(x+1)"),
            (KeyMeaning::Named(RIGHT), "(x+1)"),
            (up, "1/(x+1)"),
        ] {
            if window.app().focused_place() != FocusPlace::Result {
                window.key(KeyMeaning::Char(']'), mods);
            }
            window.key(key, 0);
            assert_eq!(window.part().unwrap(), format!("value {part}"));
        }
        assert_eq!(window.line(), line);
    }
}

#[test]
fn what_edits_the_line_leaves_the_result_and_a_list_of_commands_does_not() {
    for (profile, mods) in [(KeyMapProfile::Host, CTRL), (KeyMapProfile::Device, ALT)] {
        // The denominator is selected each time.
        let selected = Some("value (x+1)");
        for (key, line) in [
            (KeyMeaning::Char('2'), "x+12 cursor 4"),
            (KeyMeaning::Char('v'), "x+1\u{25a1}(x+1) cursor 8"),
            (KeyMeaning::Char('z'), "\u{25a1} cursor 0"),
            (KeyMeaning::Char('t'), "x+1 cursor 3"),
            (KeyMeaning::Char('f'), "x+1 cursor 3"),
        ] {
            let mut window = window("1/(x+1)", value("1/(x+1)"), Some("x+1"));
            window.shell.runtime_mut().set_keymap_profile(profile);
            window.key(KeyMeaning::Char(']'), mods);
            [DOWN, RIGHT].into_iter().for_each(|key| window.named(key));
            window.key(KeyMeaning::Char('c'), mods);
            assert_eq!(window.part().as_deref(), selected);
            let is_typed = key == KeyMeaning::Char('2');
            window.key(key, if is_typed { 0 } else { mods });
            assert_eq!(window.app().focused_place(), FocusPlace::Line, "{key:?}");
            assert_eq!(window.app().result_reading().selected(), None);
            assert_eq!(window.line(), line, "{key:?}");
        }
        for key in ['m', 'p'] {
            let mut window = window("1/(x+1)", value("1/(x+1)"), Some("2*"));
            window.shell.runtime_mut().set_keymap_profile(profile);
            window.key(KeyMeaning::Char(']'), mods);
            [DOWN, RIGHT].into_iter().for_each(|key| window.named(key));
            window.key(KeyMeaning::Char(key), mods);
            let app = window.app();
            assert!(app.active_menu().is_some() || app.active_palette().is_some());
            let menu = app.context_menu_model(profile);
            let commands = menu.items().iter().filter_map(|item| match item {
                MenuItem::Action(state) => Some(state.id),
                _ => None,
            });
            let marks = [SHOW_MORE, SHOW_LESS, NEXT_OMISSION, PREVIOUS_OMISSION];
            let all = [&[REUSE_RESULT][..], &marks, &[UNDO, REDO]].concat();
            assert!(commands.eq(all), "{menu:?}");
            assert_eq!(window.part().as_deref(), selected);
            window.named(NamedKey::CANCEL);
            assert_eq!(window.app().focused_place(), FocusPlace::Result);
            assert_eq!(window.part().as_deref(), selected);
            // The command puts the part into the line from there too. It is the first
            // one of the menu.
            window.key(KeyMeaning::Char(key), mods);
            if key == 'p' {
                window.typed("reuse result");
            }
            window.named(NamedKey::EXECUTE);
            assert_eq!(window.line(), "2*(x+1) cursor 7");
            assert_eq!(window.app().focused_place(), FocusPlace::Line);
        }
    }
}

#[test]
fn a_mark_opens_and_is_copied_in_the_result_and_does_not_go_into_the_line() {
    let sum = ["x"; 41].join(" + ");
    let mut window = window("x", value(&sum), Some(""));
    let alt = |key| (KeyMeaning::Named(key), ALT);
    let note = Some("Copied in full, with what is left out here");
    window.go(&[]);
    assert_eq!(
        (window.copied(), window.below().as_deref()),
        (sum.clone(), note)
    );
    // The first term has nothing left out in it.
    window.named(DOWN);
    assert_eq!((window.copied(), window.below()), ("x".to_owned(), None));
    // It stays selected while a place opens and closes.
    for mods in [ALT, ALT | 0x02] {
        window.key(KeyMeaning::Named(NamedKey::EXECUTE), mods);
        assert_eq!(window.part().as_deref(), Some("value x"));
    }
    window.key(KeyMeaning::Char('n'), ALT);
    let hidden = window.part().unwrap();
    let hidden = hidden.strip_prefix("value ").unwrap();
    assert_eq!(hidden.matches('x').count(), 31);
    assert!(window.app().result_reading().omission().is_some());
    assert_eq!(
        (window.copied(), window.below().as_deref()),
        (hidden.to_owned(), note)
    );
    let state = window.reuse();
    let reason = Some("The line cannot take this part");
    assert_eq!((state.enabled, state.reason.as_deref()), (false, reason));
    // More of it is shown, and then all of it. The focus stays.
    for left in [21, 0] {
        let (key, mods) = alt(NamedKey::EXECUTE);
        window.key(key, mods);
        assert_eq!(window.app().focused_place(), FocusPlace::Result);
        let item = window.app().shown_result().unwrap();
        let omissions = window.app().result_reading().omissions(item);
        let count = omissions.iter().map(|own| own.count()).sum::<usize>();
        assert_eq!(count, left);
        assert!(window.part().is_some());
    }
    // With the focus in the line a mark is selected and nothing else, and typing
    // leaves it.
    window.key(KeyMeaning::Char('['), CTRL);
    let (key, mods) = (KeyMeaning::Named(NamedKey::EXECUTE), ALT | 0x02);
    window.key(key, mods);
    window.key(key, mods);
    assert_eq!(window.app().focused_place(), FocusPlace::Line);
    let mark = window.app().result_reading().omission();
    assert!(mark.is_some());
    window.typed("1");
    assert_eq!(window.app().result_reading().omission(), mark);
}

#[test]
fn a_mark_of_many_levels_goes_into_the_line_as_what_it_leaves_out() {
    let roots = |count: usize| format!("{}x{}", "sqrt(".repeat(count), ")".repeat(count));
    let mut window = window("x", value(&roots(17)), Some("2*"));
    window.go(&[]);
    window.key(KeyMeaning::Char('n'), ALT);
    assert!(window.app().result_reading().omission().is_some());
    let hidden = window.part().unwrap();
    let hidden = hidden.strip_prefix("value ").unwrap().to_owned();
    assert_eq!(hidden, roots(hidden.matches("sqrt").count()));
    assert!(hidden.len() < roots(17).len());
    assert_eq!(window.copied(), hidden);
    assert!(window.reuse().enabled);
    window.named(NamedKey::EXECUTE);
    let line = window.line();
    assert_eq!(line.split(' ').next(), Some(format!("2*{hidden}").as_str()));
    assert_eq!(window.app().focused_place(), FocusPlace::Line);
}

#[test]
fn the_selected_part_stays_when_the_history_scrolls_and_the_text_grows() {
    let mut window = window("1/(x+1)", value("1/(x+1)"), None);
    window.go(&[DOWN, RIGHT]);
    let selected = window.part();
    window.named(NamedKey::PAGE_DOWN);
    assert_eq!(window.app().focused_place(), FocusPlace::Result);
    assert_eq!(window.part(), selected);
    let appearance = Appearance::new(ContrastMode::HighContrast, FontTier::ExtraLarge);
    window.shell.app_mut().set_appearance(appearance);
    window.settle();
    assert_eq!(window.app().focused_place(), FocusPlace::Result);
    assert_eq!(window.part(), selected);
    window.named(DOWN);
    assert_eq!(window.part().as_deref(), Some("value x"));
}

/// What is selected, copied and put into the line is what the slot shows. A result
/// that differs in one of its versions, or belongs to an earlier submission, changes
/// none of it, whether it comes before or after the one of the line.
#[test]
fn a_result_that_comes_too_late_changes_neither_the_part_nor_what_is_reused() {
    #[derive(Clone, Copy, Debug)]
    enum Older {
        Source,
        Context,
        Settings,
        Submission,
    }
    for older in [
        Older::Source,
        Older::Context,
        Older::Settings,
        Older::Submission,
    ] {
        for is_first in [true, false] {
            let (mut app, mut jobs) = calculator();
            app.pad = Scratchpad::with_versions(ContextVersion::new(1), SettingsVersion::new(1));
            let before = submit(&mut app, &mut jobs, "7", value("7"), None);
            deliver(&mut app, &mut jobs);
            app.slot = ResultSlot::new();
            let gate = Some(Gate::Finished);
            let latest = submit(&mut app, &mut jobs, "1/(x+1)", value("1/(x+1)"), gate);
            let mut late = Tagged {
                value: shown_item(app.pad.entry(before).unwrap()).unwrap(),
                versions: app.pad.versions(),
                submission: latest,
            };
            match older {
                Older::Source => {
                    late.versions.source = app.pad.entry(before).unwrap().versions().source
                }
                Older::Context => late.versions.context = ContextVersion::new(0),
                Older::Settings => late.versions.settings = SettingsVersion::new(0),
                Older::Submission => late.submission = before,
            }
            let judgement = match older {
                Older::Submission => Judgement::Superseded,
                _ => Judgement::Stale,
            };
            let come = |app: &mut Calc| {
                let shown = app.shown_result().map(|item| item.content.clone());
                let (versions, latest) = (app.pad.versions(), app.pad.latest());
                let late = late.clone();
                let delivered = app.slot.deliver(late, versions, latest.as_ref());
                assert_eq!(delivered.judgement, judgement, "{older:?}");
                app.keep_reading_of(shown.as_ref());
            };
            if is_first {
                come(&mut app);
                assert!(app.shown_result().is_none(), "{older:?}");
            }
            jobs.layer_mut().controllable().release(1, Gate::Finished);
            deliver(&mut app, &mut jobs);
            let mut window = Window::over(app, jobs);
            window.key(KeyMeaning::Char('a'), CTRL);
            window.go(&[DOWN, RIGHT]);
            if !is_first {
                come(window.shell.app_mut());
                window.settle();
            }
            assert_eq!(window.part().as_deref(), Some("value (x+1)"), "{older:?}");
            assert_eq!(window.copied(), "(x+1)");
            window.named(NamedKey::EXECUTE);
            assert_eq!(window.line(), "x+1 cursor 3");
        }
    }
}
