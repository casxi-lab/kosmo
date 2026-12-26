//! The results that the tests of the result view show, each a display item
//! built as the display model reads the output line of its case, and the
//! texts that the view shows of them.
//!
//! The crate depends on no crate that reads output lines, so the items are
//! built directly: their fields are those that reading the output line of
//! each case gives.

use kosmo_math_model::display::{
    Answer, Content, DisplayItem, ErrorKind, LimitAmount, LimitExceeded, LimitId, ValueKind,
};
use kosmo_math_model::version::{ContextVersion, SettingsVersion, Versions};
use kosmo_math_model::{EditBuffer, Fragment, Place};

use super::{Checked, failed};

/// The versions of a region whose line was written by one insertion, so
/// with the source version 1, and whose context and settings versions are
/// `context` and `settings`.
pub fn after_one_insertion(context: u64, settings: u64) -> Checked<Versions> {
    let mut line = EditBuffer::new();
    line.insert_text("1/3+1/6").map_err(failed)?;
    Ok(Versions {
        source: line.version(),
        context: ContextVersion::new(context),
        settings: SettingsVersion::new(settings),
    })
}

/// The value `1/2` of `eval 1/3+1/6`, from the value line
/// `value 1 0 0 1/2`: the versions (1, 0, 0).
pub fn one_half() -> Checked<DisplayItem> {
    Ok(DisplayItem {
        versions: after_one_insertion(0, 0)?,
        content: Content::Value("1/2".to_string()),
    })
}

/// The division by zero of `eval 0*(1/0)`, from its error line: the
/// versions (0, 0, 0) and the items 3..6 of the root, `1/0`.
pub fn division_by_zero() -> Checked<DisplayItem> {
    let root = EditBuffer::new().root();
    let fragment = Fragment::new(root, 3..6).ok_or("no fragment 3..6")?;
    Ok(DisplayItem {
        versions: Versions::default(),
        content: Content::Error {
            kind: ErrorKind::DivisionByZero,
            place: Place::Fragment(fragment),
            characters: None,
        },
    })
}

/// The value `log(x)` of `fexpr log(x)` under the condition `x != 0`, and
/// computed under the assumption `x: real`: the versions (0, 0, 0).
pub fn conditioned() -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: "log(x)".to_string(),
            condition: Some("x != 0".to_string()),
            assumptions: Some("x: real".to_string()),
        }),
    }
}

/// An error of the kind `kind` about the whole line: the versions (0, 0, 0).
pub fn error(kind: ErrorKind) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Error {
            kind,
            place: Place::Line,
            characters: None,
        },
    }
}

/// The state `IterationLimit`, from the state line
/// `state 1 2 3 IterationLimit`: the versions (1, 2, 3).
pub fn iteration_limit() -> Checked<DisplayItem> {
    Ok(DisplayItem {
        versions: after_one_insertion(2, 3)?,
        content: Content::State("IterationLimit".to_string()),
    })
}

/// A limit of a parameter whose name holds U+0085, a C1 control
/// character, and U+202E, a bidirectional control character, as an error
/// line writes such a name: the versions (0, 0, 0).
pub fn control_characters() -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Error {
            kind: ErrorKind::ResourceLimit(LimitExceeded {
                limit: LimitId::Parameter("n\u{85}\u{202e}k".to_string()),
                scope: None,
                allowed: 1,
                amount: LimitAmount::Required(2),
            }),
            place: Place::Line,
            characters: None,
        },
    }
}

/// The expected rendering of the value of `expand x (x+1)^600` under raised
/// limits, which `kosmo-math-kalyx` tests: the head, the first 65,536
/// bytes of the display text and ` ... (82958 bytes)`, with a line feed.
const LONG_VALUE: &str = include_str!("../../../math-kalyx/tests/data/long-value.txt");

/// The length of the display text of that value, in bytes.
pub const LONG_BYTES: usize = 82_958;

/// The first 65,536 bytes of the display text of that value.
fn long_beginning() -> Checked<&'static str> {
    LONG_VALUE
        .strip_prefix("value (source 0, settings 0): ")
        .and_then(|rest| rest.strip_suffix(" ... (82958 bytes)\n"))
        .ok_or_else(|| "long-value.txt is not the rendering of the long value".to_string())
}

/// A value as long as that value, 82,958 bytes, whose text begins with the
/// first 65,536 bytes of its display text, which come again after them:
/// the versions (0, 0, 0).
pub fn long_value() -> Checked<DisplayItem> {
    let beginning = long_beginning()?;
    let text: String = beginning.chars().cycle().take(LONG_BYTES).collect();
    if text.len() != LONG_BYTES {
        return Err(format!("the long value has {} bytes", text.len()));
    }
    Ok(DisplayItem {
        versions: Versions::default(),
        content: Content::Value(text),
    })
}

/// The text that the result view shows of the long value: the head, its
/// first 4,096 bytes, the bound of the view, and ` ... (82958 bytes)`.
pub fn long_value_shown() -> Checked<String> {
    let beginning = long_beginning()?;
    let shown = beginning
        .get(..4_096)
        .ok_or("the display text is shorter than the bound of the view")?;
    Ok(format!(
        "value (source 0, settings 0): {shown} ... ({LONG_BYTES} bytes)"
    ))
}
