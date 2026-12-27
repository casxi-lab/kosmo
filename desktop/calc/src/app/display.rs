//! The commands that choose how results are shown: the notation of numbers and how
//! many digits they have, and those that wait for a later release of kalyx.
//!
//! They change [`DisplaySettings`] and nothing else, so they submit no job and leave
//! the versions of the line and of its result as they are. A later setting that
//! changes what is computed belongs to the settings of a request.

use kosmo_sdk::kosmo_math_controls::DisplaySettings;
use kosmo_sdk::kosmo_math_model::number_format::{Digits, NumberNotation};
use kosmo_sdk::kosmo_ui::{CommandId, CommandState, MenuItem, MessageId};

use super::take_command_state;
use crate::{
    DIGITS_06, DIGITS_10, DIGITS_12, DIGITS_30, NEXT_NOTATION, NOTATION_DECIMAL,
    NOTATION_ENGINEERING, NOTATION_FRACTION, NOTATION_SCIENTIFIC, SHOW_APPROXIMATE_ONLY,
    SHOW_EXACT_AND_APPROXIMATE, SHOW_POLAR, USE_COMPLEX_DOMAIN, USE_DEGREES, USE_HEXADECIMAL,
};

/// What a command changes in how results are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    /// The notation of numbers.
    Notation(NumberNotation),
    /// The notation after the one that is chosen.
    NextNotation,
    /// The number of digits.
    Digits(Digits),
    /// Something that the kalyx of this release does not support. The command is
    /// there, disabled, and says so.
    NotSupported,
}

/// A command, its name in the message catalogs and in English, and what it changes.
type Row = (CommandId, MessageId, &'static str, Change);

/// `count` digits, which is a number of digits that a number can have.
const fn digits(count: u8) -> Change {
    Change::Digits(match Digits::new(count) {
        Some(digits) => digits,
        None => Digits::DEFAULT,
    })
}

/// The commands in the order of the menu, in groups between which it has a line.
const GROUPS: [&[Row]; 3] = [
    &[
        (
            NOTATION_FRACTION,
            MessageId::CmdNotationFraction,
            "Fraction Notation",
            Change::Notation(NumberNotation::Fraction),
        ),
        (
            NOTATION_DECIMAL,
            MessageId::CmdNotationDecimal,
            "Decimal Notation",
            Change::Notation(NumberNotation::Decimal),
        ),
        (
            NOTATION_SCIENTIFIC,
            MessageId::CmdNotationScientific,
            "Scientific Notation",
            Change::Notation(NumberNotation::Scientific),
        ),
        (
            NOTATION_ENGINEERING,
            MessageId::CmdNotationEngineering,
            "Engineering Notation",
            Change::Notation(NumberNotation::Engineering),
        ),
        (
            NEXT_NOTATION,
            MessageId::CmdNextNotation,
            "Next Notation",
            Change::NextNotation,
        ),
    ],
    &[
        (DIGITS_06, MessageId::CmdDigits06, "6 Digits", digits(6)),
        (DIGITS_10, MessageId::CmdDigits10, "10 Digits", digits(10)),
        (DIGITS_12, MessageId::CmdDigits12, "12 Digits", digits(12)),
        (DIGITS_30, MessageId::CmdDigits30, "30 Digits", digits(30)),
    ],
    &[
        (
            SHOW_EXACT_AND_APPROXIMATE,
            MessageId::CmdShowExactAndApproximate,
            "Show Exact and Approximate",
            Change::NotSupported,
        ),
        (
            SHOW_APPROXIMATE_ONLY,
            MessageId::CmdShowApproximateOnly,
            "Show Approximate Only",
            Change::NotSupported,
        ),
        (
            SHOW_POLAR,
            MessageId::CmdShowPolar,
            "Show Polar Form",
            Change::NotSupported,
        ),
        (
            USE_DEGREES,
            MessageId::CmdUseDegrees,
            "Use Degrees",
            Change::NotSupported,
        ),
        (
            USE_HEXADECIMAL,
            MessageId::CmdUseHexadecimal,
            "Use Hexadecimal",
            Change::NotSupported,
        ),
        (
            USE_COMPLEX_DOMAIN,
            MessageId::CmdUseComplexDomain,
            "Use Complex Domain",
            Change::NotSupported,
        ),
    ],
];

impl Change {
    /// What the command `id` changes, if it is one of these.
    pub(super) fn of(id: CommandId) -> Option<Change> {
        let mut rows = GROUPS.iter().copied().flatten();
        rows.find(|row| row.0 == id).map(|row| row.3)
    }

    /// `settings` with this change.
    pub(super) const fn apply(self, settings: DisplaySettings) -> DisplaySettings {
        match self {
            Change::Notation(notation) => settings.with_notation(notation),
            Change::NextNotation => settings.with_next_notation(),
            Change::Digits(digits) => settings.with_digits(digits),
            Change::NotSupported => settings,
        }
    }

    /// Whether `settings` have what the command chooses, or `None` for one that is no
    /// choice of its group.
    fn is_chosen(self, settings: DisplaySettings) -> Option<bool> {
        let numbers = settings.numbers();
        match self {
            Change::Notation(notation) => Some(numbers.notation == notation),
            Change::Digits(digits) => Some(numbers.digits == digits),
            Change::NextNotation | Change::NotSupported => None,
        }
    }
}

/// The states of the commands, each made by `state` from its name, with a mark at
/// what `settings` have.
pub(super) fn states(
    settings: DisplaySettings,
    state: impl Fn(CommandId, MessageId, &str) -> CommandState,
) -> Vec<CommandState> {
    let rows = GROUPS.iter().copied().flatten();
    let states = rows.map(|(id, message, english, change)| {
        let state = state(*id, *message, english);
        match change.is_chosen(settings) {
            Some(is_chosen) => state.checked(is_chosen),
            None => state,
        }
    });
    states.collect()
}

/// The submenu named `label` with the commands in their state of `states`.
pub(super) fn submenu(label: String, states: &[CommandState]) -> MenuItem {
    let mut items = Vec::new();
    for group in GROUPS {
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        let rows = group.iter();
        items.extend(rows.map(|row| MenuItem::action(take_command_state(states, row.0))));
    }
    MenuItem::submenu(label, true, items)
}

/// The line of the record that says `settings`, such as `display decimal 6`, or
/// `None` when they are as at the start.
pub(super) fn record(settings: DisplaySettings) -> Option<String> {
    let numbers = settings.numbers();
    let notation = match numbers.notation {
        NumberNotation::Fraction => "fraction",
        NumberNotation::Decimal => "decimal",
        NumberNotation::Scientific => "scientific",
        NumberNotation::Engineering => "engineering",
        // One that a later release adds has no command here.
        _ => "other",
    };
    let is_changed = settings != DisplaySettings::default();
    is_changed.then(|| format!("display {notation} {}", numbers.digits.get()))
}
