//! How results are shown: the settings, the line that says them, and the text of a
//! number as they show it.
//!
//! These settings change only what is drawn and read out. Nothing is computed again
//! for them, and no request has them. A setting that changes the result itself, such
//! as a complex domain, belongs to the settings of a request and their version.

use kosmo_controls::{Label, State};
use kosmo_math_model::display::{Content, DisplayItem};
use kosmo_math_model::number_format::{Digits, NumberFormat, NumberNotation};
use kosmo_platform::accesskit::{self, Role};
use kosmo_ui::{App, Catalog, ColorToken, Control, DrawContext, Kind, MessageId, Node};

use crate::result::head_of;

/// How the results of an application are shown, which its user chooses.
///
/// ```
/// use kosmo_math_controls::DisplaySettings;
/// use kosmo_math_model::number_format::{Digits, NumberNotation};
///
/// let settings = DisplaySettings::default();
/// assert_eq!(settings.numbers().notation, NumberNotation::Fraction);
/// // A fraction has no number of digits, so whoever chooses one wants a decimal.
/// let six = settings.with_digits(Digits::MIN);
/// assert_eq!(six.numbers().notation, NumberNotation::Decimal);
/// let scientific = six.with_notation(NumberNotation::Scientific);
/// assert_eq!(scientific.numbers().digits, Digits::MIN);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DisplaySettings {
    numbers: NumberFormat,
}

impl DisplaySettings {
    /// How a result that is a number is written.
    pub const fn numbers(self) -> NumberFormat {
        self.numbers
    }

    /// The settings with `digits` significant digits. They have a decimal in place of
    /// a fraction, in which the digits would not be seen, and any other notation stays.
    pub const fn with_digits(self, digits: Digits) -> DisplaySettings {
        let notation = match self.numbers.notation {
            NumberNotation::Fraction => NumberNotation::Decimal,
            other => other,
        };
        DisplaySettings {
            numbers: NumberFormat { notation, digits },
        }
    }

    /// The settings with `notation`, and the same number of digits, which a fraction
    /// keeps for the next notation.
    pub const fn with_notation(self, notation: NumberNotation) -> DisplaySettings {
        let digits = self.numbers.digits;
        DisplaySettings {
            numbers: NumberFormat { notation, digits },
        }
    }

    /// The settings with the next notation: a fraction, a decimal, scientific,
    /// engineering, and again a fraction.
    pub const fn with_next_notation(self) -> DisplaySettings {
        self.with_notation(match self.numbers.notation {
            NumberNotation::Fraction => NumberNotation::Decimal,
            NumberNotation::Decimal => NumberNotation::Scientific,
            NumberNotation::Scientific => NumberNotation::Engineering,
            // The last one, and one that a later release adds.
            _ => NumberNotation::Fraction,
        })
    }

    /// What the line says, in this order: the notation, the number of digits, that
    /// results are exact, and the unit of angles.
    fn items(self, catalog: &Catalog) -> [String; 4] {
        let word = |id| catalog.format(id, &[]).unwrap_or_default();
        let digits = u64::from(self.numbers.digits.get());
        [
            word(match self.numbers.notation {
                NumberNotation::Decimal => MessageId::DisplayDecimal,
                NumberNotation::Scientific => MessageId::DisplayScientific,
                NumberNotation::Engineering => MessageId::DisplayEngineering,
                _ => MessageId::DisplayFraction,
            }),
            catalog
                .format_count(MessageId::DisplayDigits, ("count", digits), &[])
                .unwrap_or_default(),
            word(MessageId::DisplayExact),
            word(MessageId::DisplayRadians),
        ]
    }
}

/// A line that says how results are shown, such as
/// `Fraction · 10 digits · Exact · Radians`, in `ColorToken::TextSecondary`.
///
/// It is one line of text. Of the settings that do not fit on it the last ones are
/// missing, each as a whole. Its accessibility node is a `Role::Status` whose name
/// says that these are the settings, and whose value has all of them.
///
/// ```
/// use kosmo_math_controls::{DisplaySettings, SettingsLine};
/// use kosmo_ui::{Catalog, Locale};
///
/// let catalog = Catalog::builtin(Locale::En)?;
/// let line = SettingsLine::new(DisplaySettings::default(), &catalog);
/// assert_eq!(line.text(), "Fraction · 10 digits · Exact · Radians");
/// # Ok::<(), kosmo_ui::L10nError>(())
/// ```
///
/// With the feature `call-probes`, which only the command line turns on, drawing it
/// records the call probe `kosmo-math-controls::settings_line` of `kosmo-testkit`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SettingsLine {
    name: String,
    /// All settings with the spaces that a reader hears.
    text: String,
    label: Label,
}

impl SettingsLine {
    /// The line that says `settings` in the language of `catalog`.
    pub fn new(settings: DisplaySettings, catalog: &Catalog) -> SettingsLine {
        const NO_BREAK: &str = "\u{a0}";
        let items = settings.items(catalog);
        // A line breaks at a space. The only ones are those in front of the dots, so
        // a setting is never cut and no dot is left at the end.
        let kept = items.each_ref().map(|item| item.replace(' ', NO_BREAK));
        let label = Label::new(kept.join(&format!(" ·{NO_BREAK}")));
        SettingsLine {
            name: catalog
                .format(MessageId::DisplaySettings, &[])
                .unwrap_or_default(),
            text: items.join(" · "),
            label: label.color(ColorToken::TextSecondary).first_line(),
        }
    }

    /// The name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// All settings, also those that do not fit on the line: the value of its
    /// accessibility node.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl<A: App> Control<A> for SettingsLine {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("settings-line")
    }

    fn layout(&self, state: &State) -> Node<'_> {
        Control::<A>::layout(&self.label, state)
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Status);
        node.set_label(self.name.as_str());
        node.set_value(self.text.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::settings_line");
        Control::<A>::draw(&self.label, cx);
    }
}

/// `item` as text says it when its value is written in `format`: with the number that
/// is shown in place of the exact text, and whether that number is rounded. `None`
/// when the exact text is shown.
///
/// Whoever writes a rounded number has to say so, with [`say_rounded`] in a line of a
/// result.
///
/// ```
/// use kosmo_math_controls::item_in;
/// use kosmo_math_model::display::{Content, DisplayItem, Freshness};
/// use kosmo_math_model::number_format::{Digits, NumberFormat, NumberNotation};
/// use kosmo_math_model::version::Versions;
///
/// let third = DisplayItem {
///     versions: Versions::default(),
///     content: Content::Value("1/3".to_string()),
/// };
/// let format = NumberFormat { notation: NumberNotation::Decimal, digits: Digits::MIN };
/// let (shown, is_rounded) = item_in(&third, format).ok_or("a number")?;
/// assert_eq!(shown.render(Freshness::Current), "value (source 0, settings 0): 0.333");
/// assert!(is_rounded);
/// # Ok::<(), &str>(())
/// ```
pub fn item_in(item: &DisplayItem, format: NumberFormat) -> Option<(DisplayItem, bool)> {
    let number = item.number_in(format)?;
    let text = number.linear_text();
    let mut item = item.clone();
    match &mut item.content {
        Content::Value(value) => *value = text,
        Content::Answer(answer) => answer.text = text,
        // Nothing else is a number.
        _ => return None,
    }
    Some((item, number.is_rounded()))
}

/// The line `line` of a result with `word`, which says that its number is rounded,
/// before the number: behind `value (source S, settings T): `.
///
/// ```
/// use kosmo_math_controls::say_rounded;
///
/// assert_eq!(
///     say_rounded("value (source 1, settings 0): 0.333", "approximately"),
///     "value (source 1, settings 0): approximately 0.333"
/// );
/// ```
pub fn say_rounded(line: &str, word: &str) -> String {
    let (head, number) = line.split_at(head_of(line).len());
    format!("{head}{word} {number}")
}
