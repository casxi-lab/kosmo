//! How a result that is a number is shown in another notation: the sign ≈ and the
//! word for it exactly where the number is rounded, what is selected and opened of a
//! long number and what becomes of it in the next notation, and the line that says
//! the settings.

mod support;

use kosmo_math_controls::{DisplaySettings, OmissionStep, ResultReading};
use kosmo_math_model::display::{Answer, Content, DisplayItem, ValueKind};
use kosmo_math_model::number_format::{Digits, NumberFormat, NumberNotation};
use kosmo_math_model::version::{SettingsVersion, Versions};
use kosmo_platform::accesskit::{NodeId, Role};
use kosmo_render::Command;
use kosmo_text::{FontSet, MATH, SANS, TextStyle};
use kosmo_types::{Fx, KeyMeaning, NamedKey, Rect};
use kosmo_ui::{
    Appearance, Catalog, ContrastMode, Event, FontSize, FontTier, Locale, Output, TOKENS, Tokens,
};
use support::{Calc, Checked, Ran, SURFACE, Shows, failed, font_set, grounds, press};

/// The value `text`, under `condition` if there is one.
fn value(text: &str, condition: Option<&str>) -> DisplayItem {
    let text = text.to_string();
    let content = match condition {
        None => Content::Value(text),
        Some(condition) => Content::Answer(Answer {
            kind: ValueKind::Term,
            text,
            condition: Some(condition.to_string()),
            assumptions: None,
        }),
    };
    DisplayItem {
        versions: Versions::default(),
        content,
    }
}

/// `notation` with `count` digits.
fn format(notation: NumberNotation, count: u8) -> Checked<NumberFormat> {
    let digits = Digits::new(count).ok_or("a number of digits")?;
    Ok(NumberFormat { notation, digits })
}

/// A window that shows a result, with the focus in it.
struct Window {
    ran: Ran,
    output: Output,
    fonts: FontSet,
    item: DisplayItem,
}

impl Window {
    /// The window of `width` × `height` pixels that shows `item` in `format`, with
    /// nothing selected, in the language `locale`.
    fn new(
        item: DisplayItem,
        format: NumberFormat,
        locale: Locale,
        [width, height]: [u32; 2],
    ) -> Checked<Window> {
        let mut app = Calc::with_result(item.clone(), Versions::default(), Shows::ResultInScrolls)?;
        app.reads = true;
        app.locale = locale;
        app.reading.set_format(Some(&item), format);
        let mut fonts = font_set()?;
        let (ran, output) = Ran::first_on(app, width, height, &mut fonts)?;
        Ok(Window {
            ran,
            output,
            fonts,
            item,
        })
    }

    fn reading(&mut self) -> &mut ResultReading {
        &mut self.ran.app.reading
    }

    /// Draws the window again after the application changed.
    fn draw(&mut self) -> Checked {
        self.ran.runtime.mark_view_dirty();
        self.round(Vec::new())
    }

    /// Selects the whole value.
    fn select(&mut self) -> Checked {
        let item = self.item.clone();
        assert!(self.reading().select_value(&item));
        self.draw()
    }

    /// Runs a round with `events`, and keeps what it drew if anything changed.
    fn round(&mut self, events: Vec<Event>) -> Checked {
        let output = self.ran.round(events, &mut self.fonts)?;
        if !output.frames.is_empty() {
            self.output.frames = output.frames;
        }
        if !output.accessibility.is_empty() {
            self.output.accessibility = output.accessibility;
        }
        Ok(())
    }

    fn press(&mut self, key: NamedKey) -> Checked {
        self.round(vec![press(KeyMeaning::Named(key))])
    }

    fn step(&mut self, step: OmissionStep) -> Checked<bool> {
        let item = self.item.clone();
        let done = self.reading().step(&item, step);
        self.draw()?;
        Ok(done)
    }

    fn set(&mut self, format: NumberFormat) -> Checked {
        let item = self.item.clone();
        self.reading().set_format(Some(&item), format);
        self.draw()
    }

    /// How many glyphs of the font of formulas are drawn.
    fn signs(&self) -> usize {
        let commands = self.output.frames.iter();
        let commands = commands.flat_map(|(_, list, _)| list.commands());
        let glyphs = commands.map(|command| match command {
            Command::Glyphs { font, glyphs, .. } if *font == MATH => glyphs.len(),
            _ => 0,
        });
        glyphs.sum()
    }

    /// The value of the accessibility node of the result.
    fn said(&self) -> Checked<String> {
        let id = self.ran.result()?;
        let nodes = self.output.accessibility.iter();
        let mut nodes = nodes.flat_map(|(_, update)| &update.nodes);
        let node = nodes.find(|(own, _)| *own == NodeId(id.to_bits()));
        let (_, node) = node.ok_or("no node")?;
        Ok(node.value().ok_or("no value")?.to_string())
    }

    /// The text of what is selected, and whether it is a mark.
    fn selected(&self) -> Checked<Option<(String, bool)>> {
        let reading = &self.ran.app.reading;
        let Some(range) = reading.selected() else {
            return Ok(None);
        };
        let parts = self.item.parts().map_err(failed)?;
        let part = parts.iter().find(|part| part.role() == range.role);
        let text = part.and_then(|part| part.block().text_of(range.fragment));
        let text = text.ok_or("no text")?.to_string();
        Ok(Some((text, reading.omission().is_some())))
    }

    /// The one rectangle behind what is selected.
    fn ground(&self) -> Checked<Rect> {
        match grounds(&self.output, &self.ran.tokens)?.as_slice() {
            [one] => Ok(*one),
            other => Err(format!("{other:?}")),
        }
    }

    /// How many digits are left out.
    fn left_out(&self) -> Vec<usize> {
        let omissions = self.ran.app.reading.omissions(&self.item);
        omissions.iter().map(|omission| omission.count()).collect()
    }
}

#[test]
fn a_number_has_the_sign_and_the_word_exactly_when_it_is_rounded() -> Checked {
    use NumberNotation::{Decimal, Engineering, Fraction, Scientific};
    // The text of the value, and the glyphs that are drawn of it: one for ≈.
    for (text, notation, shown, glyphs) in [
        ("1/3", Decimal, "approximately 0.333333", 9),
        ("-1000000/7", Scientific, "approximately -1.42857*10^5", 13),
        ("2000/3", Engineering, "approximately 666.667", 8),
        ("3/8", Decimal, "0.375", 5),
        ("12", Scientific, "1.2*10^1", 7),
        ("-1500", Engineering, "-1.5*10^3", 8),
        ("12", Decimal, "12", 2),
        ("1/3", Fraction, "1/3", 2),
        // The numbers of the documentation.
        ("2/3", Fraction, "2/3", 2),
        ("2/3", Decimal, "approximately 0.666667", 9),
        ("2/3", Scientific, "approximately 6.66667*10^(-1)", 13),
        ("2/3", Engineering, "approximately 666.667*10^(-3)", 13),
        ("5/4", Fraction, "5/4", 2),
        ("5/4", Decimal, "1.25", 4),
        ("5/4", Scientific, "1.25", 4),
        ("5/4", Engineering, "1.25", 4),
    ] {
        let item = value(text, None);
        let window = Window::new(item, format(notation, 6)?, Locale::En, [600, 100])?;
        let line = format!("value (source 0, settings 0): {shown}");
        assert_eq!(window.said()?, line, "{text} {notation:?}");
        assert_eq!(window.signs(), glyphs, "{text} {notation:?}");
    }
    Ok(())
}

#[test]
fn the_word_is_in_the_language_of_the_result_and_not_escaped() -> Checked {
    let decimal = format(NumberNotation::Decimal, 6)?;
    let said = |text, locale| Window::new(value(text, None), decimal, locale, [600, 100])?.said();
    let line = |number| format!("value (source 0, settings 0): {number}");
    assert_eq!(said("1/3", Locale::De)?, line("ungef\u{e4}hr 0.333333"));
    assert_eq!(said("3/8", Locale::De)?, line("0.375"));
    // What stands beside the value is as it was, also a number.
    let item = value("1/3", Some("x != 1/3"));
    let window = Window::new(item, decimal, Locale::En, [600, 100])?;
    assert_eq!(
        window.said()?,
        "term (source 0, settings 0): approximately 0.333333\n\
         condition (source 0, settings 0): x != 1/3"
    );
    Ok(())
}

#[test]
fn a_result_that_is_out_of_date_is_written_in_the_same_way() -> Checked {
    let item = value("1/3", None);
    let settings = SettingsVersion::new(1);
    let current = Versions {
        settings,
        ..Versions::default()
    };
    let mut app = Calc::with_result(item.clone(), current, Shows::ResultInScrolls)?;
    let decimal = format(NumberNotation::Decimal, 6)?;
    app.reading.set_format(Some(&item), decimal);
    let mut fonts = font_set()?;
    let (ran, output) = Ran::first_on(app, 600, 100, &mut fonts)?;
    let window = Window {
        ran,
        output,
        fonts,
        item,
    };
    let line = "value (source 0, settings 0, stale): approximately 0.333333";
    assert_eq!(window.said()?, line);
    Ok(())
}

#[test]
fn a_rounded_number_that_is_too_long_for_the_text_says_how_long_it_is() -> Checked {
    // 5,000 digits before the point, which are all shown, and the last one is rounded.
    let item = value(&format!("1{}1/3", "0".repeat(4_999)), None);
    let decimal = format(NumberNotation::Decimal, 6)?;
    let window = Window::new(item, decimal, Locale::En, [600, 100])?;
    let line = format!(
        "value (source 0, settings 0): approximately {} ... (5000 bytes)",
        "3".repeat(4_096)
    );
    assert_eq!(window.said()?, line);
    assert_eq!(window.left_out(), [4_980]);
    Ok(())
}

/// The exact text of a number of which 45 digits are before the point.
fn long(sign: &str) -> String {
    format!("{sign}1{}1/3", "0".repeat(44))
}

#[test]
fn the_mark_in_a_rounded_number_is_selected_and_opened_both_ways() -> Checked {
    let decimal = format(NumberNotation::Decimal, 6)?;
    for sign in ["", "-"] {
        for condition in [None, Some("x != 0")] {
            let exact = long(sign);
            let item = value(&exact, condition);
            let size = [700, 100];
            let mut by_key = Window::new(item.clone(), decimal, Locale::En, size)?;
            assert_eq!((by_key.left_out(), by_key.selected()?), (vec![25], None));
            // With the key that goes to the marks, and with the one that goes back.
            let whole = Some((exact.clone(), true));
            for step in [OmissionStep::Next, OmissionStep::Previous] {
                assert!(by_key.step(step)?);
                assert_eq!(by_key.selected()?, whole);
            }
            let ground = by_key.ground()?;

            // With the arrow keys: the whole value, and to the condition and back.
            let mut by_arrow = Window::new(item.clone(), decimal, Locale::En, size)?;
            by_arrow.select()?;
            assert_eq!(by_arrow.selected()?, whole);
            by_arrow.press(NamedKey::RIGHT)?;
            let beside = condition.map_or(whole.clone(), |text| Some((text.to_string(), false)));
            assert_eq!(by_arrow.selected()?, beside);
            by_arrow.press(NamedKey::LEFT)?;
            assert_eq!(by_arrow.selected()?, whole);
            assert_eq!(by_arrow.ground()?, ground);
            // Nothing is inside: the digits are none of the exact text.
            by_arrow.press(NamedKey::DOWN)?;
            assert_eq!(by_arrow.selected()?, whole);

            // Both show the digits, and take them back with the mark.
            for mut window in [by_key, by_arrow] {
                let signs = window.signs();
                assert!(window.step(OmissionStep::More)?);
                assert_eq!(window.left_out(), []);
                assert_eq!(window.selected()?, Some((exact.clone(), false)));
                assert!(window.signs() > signs);
                assert!(window.ground()?.size().width() > ground.size().width());
                assert!(window.step(OmissionStep::Less)?);
                assert_eq!(
                    (window.left_out(), window.selected()?),
                    (vec![25], whole.clone())
                );
                assert_eq!((window.signs(), window.ground()?), (signs, ground));
            }
        }
    }
    Ok(())
}

#[test]
fn the_mark_is_selected_with_the_number_while_digits_are_left_out() -> Checked {
    // 200 digits show 20 of them, then 40, 80 and 160 before all.
    let exact = format!("1{}1/3", "0".repeat(199));
    let decimal = format(NumberNotation::Decimal, 6)?;
    let item = value(&exact, None);
    let mut window = Window::new(item, decimal, Locale::En, [300, 100])?;
    let steps = [vec![160], vec![120], vec![]];
    assert_eq!(window.left_out(), [180]);
    assert!(window.step(OmissionStep::Next)?);
    // The number is wider than the window from the first step, and is shown from
    // where it starts.
    let mut places = Vec::new();
    for left_out in steps {
        let has_mark = !left_out.is_empty();
        assert!(window.step(OmissionStep::More)?);
        assert_eq!(window.left_out(), left_out);
        assert_eq!(window.selected()?, Some((exact.clone(), has_mark)));
        let ground = window.ground()?;
        assert!(ground.size().width() > Fx::from_pixels(300).ok_or("a width")?);
        places.push(ground.origin().x.units());
    }
    let start = places[0];
    assert!((0..128).contains(&start), "{start}");
    assert_eq!(places, [start; 3]);
    Ok(())
}

#[test]
fn another_notation_closes_the_places_and_keeps_what_is_selected_in_sight() -> Checked {
    use NumberNotation::{Decimal, Engineering, Fraction, Scientific};
    let six = |notation| format(notation, 6);
    // Of a fraction the numerator is selected, and then the number that shows it.
    let mut window = Window::new(value("22/7", None), six(Fraction)?, Locale::En, [600, 100])?;
    window.select()?;
    window.press(NamedKey::DOWN)?;
    assert_eq!(window.selected()?, Some(("22".to_string(), false)));
    for notation in [Decimal, Scientific, Engineering, Fraction] {
        window.set(six(notation)?)?;
        assert_eq!(window.selected()?, Some(("22/7".to_string(), false)));
        window.ground()?;
    }
    // With nothing selected nothing is, and more digits are another formula.
    window.reading().deselect();
    window.set(six(Decimal)?)?;
    window.set(format(Decimal, 12)?)?;
    assert_eq!(window.selected()?, None);
    assert_eq!(grounds(&window.output, &TOKENS)?, []);

    // A long integer is the same as a decimal, so what is opened and selected stays.
    let digits = "7".repeat(45);
    let mut window = Window::new(value(&digits, None), six(Fraction)?, Locale::En, [600, 100])?;
    window.step(OmissionStep::Next)?;
    let mark = Some((digits[10..35].to_string(), true));
    assert_eq!(window.selected()?, mark);
    window.set(six(Decimal)?)?;
    assert_eq!(
        (window.selected()?, window.left_out()),
        (mark.clone(), vec![25])
    );
    window.step(OmissionStep::More)?;
    window.set(six(Fraction)?)?;
    assert_eq!(window.left_out(), []);
    // In scientific notation it is short, and back again nothing is opened.
    window.set(six(Scientific)?)?;
    assert_eq!(window.left_out(), []);
    assert_eq!(window.selected()?, Some((digits.clone(), false)));
    window.set(six(Decimal)?)?;
    assert_eq!(window.left_out(), [25]);
    assert!(!window.step(OmissionStep::Less)?);
    // The mark is not there in scientific notation, and the number is around it.
    window.step(OmissionStep::Next)?;
    assert_eq!(window.selected()?, mark);
    window.set(six(Scientific)?)?;
    assert_eq!(window.selected()?, Some((digits, false)));

    // A formula is the same in every notation.
    let sum = vec!["x/3"; 41].join(" + ");
    let mut window = Window::new(value(&sum, None), six(Fraction)?, Locale::En, [600, 200])?;
    window.step(OmissionStep::Next)?;
    window.step(OmissionStep::More)?;
    let (left_out, selected, signs) = (window.left_out(), window.selected()?, window.signs());
    for notation in [Decimal, Scientific, Engineering] {
        window.set(six(notation)?)?;
        assert_eq!(window.left_out(), left_out);
        assert_eq!(
            (window.selected()?, window.signs()),
            (selected.clone(), signs)
        );
    }
    Ok(())
}

#[test]
fn the_format_is_kept_when_there_is_no_number_to_write() -> Checked {
    let decimal = format(NumberNotation::Decimal, 6)?;
    let mut reading = ResultReading::new();
    assert_eq!(reading.format(), NumberFormat::DEFAULT);
    reading.set_format(None, decimal);
    let state = DisplayItem {
        content: Content::State("undefined".to_string()),
        ..value("", None)
    };
    reading.set_format(Some(&state), decimal);
    assert_eq!((reading.format(), reading.selected()), (decimal, None));
    assert!(!reading.select_value(&state));
    // Another result is shown in the same way.
    reading.clear();
    assert_eq!(reading.format(), decimal);

    // Beside a condition with too many parts everything is text. The number is
    // selected as a whole all the same.
    let condition = format!("{} != 0", vec!["x"; 3_000].join(" + "));
    let item = value(&long(""), Some(&condition));
    assert_eq!(reading.omissions(&item), []);
    assert!(reading.select_value(&item));
    let whole = reading.selected();
    reading.set_format(Some(&item), NumberFormat::DEFAULT);
    assert_eq!((reading.selected(), reading.omission()), (whole, None));
    Ok(())
}

/// The first `count` settings of `line` as they stand on one line, each with spaces
/// that do not break.
fn first_settings(line: &str, count: usize) -> String {
    let items: Vec<String> = line
        .split(" · ")
        .take(count)
        .map(|item| item.replace(' ', "\u{a0}"))
        .collect();
    items.join(" ·\u{a0}")
}

#[test]
fn settings_that_do_not_fit_on_the_line_are_missing_as_a_whole_from_the_last() -> Checked {
    let mut fonts = font_set()?;
    let engineering = DisplaySettings::default()
        .with_digits(Digits::MAX)
        .with_notation(NumberNotation::Engineering);
    for (locale, all) in [
        (Locale::En, "Engineering · 30 digits · Exact · Radians"),
        (Locale::De, "Technisch · 30 Ziffern · Exakt · Bogenma\u{df}"),
    ] {
        for tier in [
            FontTier::Standard,
            FontTier::Large,
            FontTier::ExtraLarge,
            FontTier::Double,
        ] {
            let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
            let style = TextStyle::new(SANS, tokens.font_size(FontSize::Body)).map_err(failed)?;
            let mut widths = Vec::new();
            for count in 1..=4 {
                let text = first_settings(all, count);
                let line = fonts.layout(&text, style, None).map_err(failed)?;
                widths.push(line.width());
            }
            // One pixel less than each width, and one that is just enough.
            for (at, width) in widths.iter().enumerate() {
                let enough = u32::try_from((width.units() + 63) / 64).map_err(failed)?;
                for (surface, fits) in [(enough - 1, at.saturating_sub(1)), (enough, at)] {
                    let app = Calc {
                        locale,
                        shows: Shows::Settings(engineering),
                        ..Calc::default()
                    };
                    let (ran, output) =
                        Ran::first_with_tokens(app, surface, 100, tokens, &mut fonts)?;
                    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
                    let text = laid.boxes()[1].text.as_ref().ok_or("no text")?;
                    assert_eq!(text.paragraph.lines().len(), 1);
                    // The first one is there also when it is too wide.
                    if at > 0 || surface == enough {
                        assert_eq!(text.paragraph.width(), widths[fits], "{surface} {tier:?}");
                    }
                    let nodes = output.accessibility.iter();
                    let mut nodes = nodes.flat_map(|(_, update)| &update.nodes);
                    let node = nodes.find(|(_, node)| node.role() == Role::Status);
                    let (_, node) = node.ok_or("no node")?;
                    assert_eq!(node.value(), Some(all));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn the_line_says_what_is_chosen() -> Checked {
    let catalog = Catalog::builtin(Locale::En).map_err(failed)?;
    let mut settings = DisplaySettings::default();
    let line = |settings| {
        let line = kosmo_math_controls::SettingsLine::new(settings, &catalog);
        (line.name().to_string(), line.text().to_string())
    };
    let name = "Display settings".to_string();
    // Once around, with the digits that were chosen.
    for notation in [
        "Fraction",
        "Decimal",
        "Scientific",
        "Engineering",
        "Fraction",
    ] {
        let text = format!("{notation} · 10 digits · Exact · Radians");
        assert_eq!(line(settings), (name.clone(), text));
        settings = settings.with_next_notation();
    }
    assert_eq!(settings.numbers().notation, NumberNotation::Decimal);
    // Digits lead from a fraction to a decimal, and stay for the way back.
    let twelve = Digits::new(12).ok_or("twelve")?;
    let settings = DisplaySettings::default().with_digits(twelve);
    assert_eq!(settings.numbers().notation, NumberNotation::Decimal);
    for notation in [NumberNotation::Scientific, NumberNotation::Engineering] {
        let settings = settings.with_notation(notation).with_digits(Digits::MAX);
        assert_eq!(settings.numbers().notation, notation);
        assert_eq!(settings.numbers().digits, Digits::MAX);
    }
    let back = settings.with_notation(NumberNotation::Fraction);
    let text = "Fraction · 12 digits · Exact · Radians".to_string();
    assert_eq!(line(back), (name, text));
    assert_eq!(
        back.with_notation(NumberNotation::Decimal).numbers().digits,
        twelve
    );
    Ok(())
}

#[test]
fn the_text_of_the_line_is_as_high_as_a_line() -> Checked {
    let mut fonts = font_set()?;
    let app = Calc {
        shows: Shows::Settings(DisplaySettings::default()),
        ..Calc::default()
    };
    let (ran, _) = Ran::first_on(app, 60, 100, &mut fonts)?;
    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
    let line = TOKENS.line_height(FontSize::Body);
    assert_eq!(Some(laid.boxes()[1].size.height()), line);
    assert!(laid.boxes()[1].size.width() <= Fx::from_pixels(60).ok_or("a width")?);
    Ok(())
}
