//! Entering an expression into the current line.

use kosmo_sdk::kosmo_math_model::{EditBuffer, Rejected, Snapshot};
use kosmo_sdk::kosmo_scratchpad::Scratchpad;
use kosmo_sdk::kosmo_types::{
    HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_sdk::kosmo_ui::{Command, HOST_KEY_MAP, INSERT_TEXT, resolve};

/// Why an expression was not entered whole: where the first byte that was
/// not entered lies, and why it was not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NotEntered {
    /// The position of that byte in the expression, counted from 0. The
    /// characters before it were entered, one item each, so it is also the
    /// position in the current line after them when the line was empty.
    pub position: usize,
    /// How the current line rejected the character there, or `None` when
    /// the bytes there are not UTF-8.
    pub rejected: Option<Rejected>,
}

impl NotEntered {
    /// The name that the terminal writes for it: `OutsideCharacterSet` for
    /// a character outside the character set and for bytes that are not
    /// UTF-8, and the name of any other rejection, such as `TooDeep`.
    pub fn name(&self) -> &'static str {
        match self.rejected {
            None | Some(Rejected::Character(_)) => "OutsideCharacterSet",
            Some(Rejected::InsertTooLong) => "InsertTooLong",
            Some(Rejected::TooManyItems) => "TooManyItems",
            Some(Rejected::TooDeep) => "TooDeep",
            Some(Rejected::NotInSnapshot) => "NotInSnapshot",
            Some(Rejected::VersionExhausted) => "VersionExhausted",
            Some(_) => "Rejected",
        }
    }
}

/// Enters `expression` into the current line of `pad` one character at a
/// time through the insert operation, as the terminal does with the
/// expression of every line it submits.
///
/// Each character is an edit of its own, so the source version of the line
/// increases by one for each. Entering stops at the first character that the
/// line rejects, which changes nothing, or at the first bytes that are not
/// UTF-8: the characters before stay in the line, and the error gives the
/// position. Every character outside ASCII is outside the character set.
pub fn enter(pad: &mut Scratchpad, expression: &[u8]) -> Result<(), NotEntered> {
    each_character(expression, |c| pad.insert_char(c))
}

/// The line of an operand beside the expression, entered into a line of its
/// own by the rules of [`enter`].
pub(crate) fn operand_line(operand: &[u8]) -> Result<Snapshot, NotEntered> {
    let mut line = EditBuffer::new();
    each_character(operand, |c| line.insert_char(c))?;
    Ok(line.snapshot())
}

/// Gives `insert` the characters of `text` until it rejects one.
fn each_character(
    text: &[u8],
    mut insert: impl FnMut(char) -> Result<(), Rejected>,
) -> Result<(), NotEntered> {
    let mut position = 0;
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            insert(c).map_err(|rejected| NotEntered {
                position,
                rejected: Some(rejected),
            })?;
            position += c.len_utf8();
        }
        if !chunk.invalid().is_empty() {
            return Err(NotEntered {
                position,
                rejected: None,
            });
        }
    }
    Ok(())
}

fn bytes_to_key_events(body: &[u8], append_execute: bool) -> Result<Vec<KeyEvent>, NotEntered> {
    let mut events = Vec::new();
    let mut position = 0_usize;
    let mut tick = 1_u64;
    for chunk in body.utf8_chunks() {
        for ch in chunk.valid().chars() {
            events.push(KeyEvent {
                usage: HidUsage::new(0, 0),
                meaning: KeyMeaning::Char(ch),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(tick),
                synthetic: false,
            });
            position += ch.len_utf8();
            tick = tick.saturating_add(1);
        }
        if !chunk.invalid().is_empty() {
            return Err(NotEntered {
                position,
                rejected: None,
            });
        }
    }
    if append_execute {
        events.push(KeyEvent {
            usage: HidUsage::new(0x07, 0x28),
            meaning: KeyMeaning::Named(NamedKey::EXECUTE),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(tick),
            synthetic: false,
        });
    }
    Ok(events)
}

/// Translates one raw line-mode terminal input line (stripping a single
/// trailing `'\n'` or `"\r\n"` terminator) into the canonical sequence of
/// framework [`KeyEvent`]s: one `KeyMeaning::Char(c)` press per UTF-8
/// character followed by `KeyMeaning::Named(NamedKey::EXECUTE)` when a line
/// terminator was present.
///
/// This pure bridge preserves the zero-termios line-mode terminal contract
/// while aligning terminal line input with the headless and display-server
/// frontends over the shared framework key maps.
pub fn line_to_key_events(line: &[u8]) -> Result<Vec<KeyEvent>, NotEntered> {
    let (body, has_newline) = if let Some(rest) = line.strip_suffix(b"\r\n") {
        (rest, true)
    } else if let Some(rest) = line.strip_suffix(b"\n") {
        (rest, true)
    } else {
        (line, false)
    };
    bytes_to_key_events(body, has_newline)
}

/// Enters `expression` into `pad` by translating its bytes directly into
/// character [`KeyEvent`]s followed by an explicit `NamedKey::EXECUTE` press
/// (without stripping any bytes from `expression`) and resolving every key
/// event against [`HOST_KEY_MAP`], returning the resolved framework command
/// sequence (ending in [`EVALUATE_SELECTION`](kosmo_sdk::kosmo_ui::EVALUATE_SELECTION))
/// on success.
///
/// Preserves the exact partial-prefix insertion and byte-position error
/// contract of [`enter`] when a character is rejected or invalid UTF-8 occurs.
pub fn enter_with_keymap(
    pad: &mut Scratchpad,
    expression: &[u8],
) -> Result<Vec<Command>, NotEntered> {
    let (events, trailing_utf8_err) = match bytes_to_key_events(expression, true) {
        Ok(events) => (events, None),
        Err(not) => {
            let prefix = expression.get(..not.position).unwrap_or_default();
            let prefix_events = bytes_to_key_events(prefix, false).unwrap_or_default();
            (prefix_events, Some(not))
        }
    };

    let mut commands = Vec::with_capacity(events.len());
    let mut position = 0_usize;
    for event in &events {
        let Some(cmd) = resolve(event, [HOST_KEY_MAP]) else {
            continue;
        };
        if cmd.id == INSERT_TEXT
            && let Some(ch) = cmd.text
        {
            pad.insert_char(ch).map_err(|rejected| NotEntered {
                position,
                rejected: Some(rejected),
            })?;
            position += ch.len_utf8();
        }
        commands.push(cmd);
    }
    if let Some(not) = trailing_utf8_err {
        return Err(not);
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entering_stops_at_the_first_rejected_character_and_keeps_those_before() {
        let mut pad = Scratchpad::new();
        let not = enter(&mut pad, "x\u{b2}+1".as_bytes()).unwrap_err();
        assert_eq!(
            not,
            NotEntered {
                position: 1,
                rejected: Some(Rejected::Character('\u{b2}'))
            }
        );
        assert_eq!(not.name(), "OutsideCharacterSet");
        assert_eq!(pad.line().items().len(), 1);
        assert_eq!(pad.line().version().get(), 1);
    }

    #[test]
    fn bytes_that_are_not_utf8_are_outside_the_character_set() {
        let mut pad = Scratchpad::new();
        let not = enter(&mut pad, b"12\xff3").unwrap_err();
        assert_eq!(
            not,
            NotEntered {
                position: 2,
                rejected: None
            }
        );
        assert_eq!(not.name(), "OutsideCharacterSet");
        assert_eq!(pad.line().items().len(), 2);
    }

    #[test]
    fn other_rejections_are_named_by_their_kind() {
        let mut pad = Scratchpad::new();
        let not = enter(&mut pad, "(".repeat(70).as_bytes()).unwrap_err();
        assert_eq!(not.position, 64);
        assert_eq!(not.name(), "TooDeep");
        for (rejected, name) in [
            (Rejected::InsertTooLong, "InsertTooLong"),
            (Rejected::TooManyItems, "TooManyItems"),
            (Rejected::NotInSnapshot, "NotInSnapshot"),
            (Rejected::VersionExhausted, "VersionExhausted"),
        ] {
            let not = NotEntered {
                position: 0,
                rejected: Some(rejected),
            };
            assert_eq!(not.name(), name);
        }
    }

    #[test]
    fn enter_with_keymap_matches_enter_on_rejected_and_malformed_inputs() {
        let deep = "(".repeat(70);
        let cases: &[&[u8]] = &[b"2\r", "x\u{b2}+1".as_bytes(), b"12\xff3", deep.as_bytes()];
        for &input in cases {
            let mut pad_direct = Scratchpad::new();
            let mut pad_keymap = Scratchpad::new();
            let err_direct = enter(&mut pad_direct, input).unwrap_err();
            let err_keymap = enter_with_keymap(&mut pad_keymap, input).unwrap_err();
            assert_eq!(err_keymap, err_direct, "error mismatch for {input:?}");
            assert_eq!(
                pad_keymap.line().items().len(),
                pad_direct.line().items().len(),
                "partial prefix mismatch for {input:?}"
            );
            assert_eq!(
                pad_keymap.line().version(),
                pad_direct.line().version(),
                "line version mismatch for {input:?}"
            );
        }
    }
}
