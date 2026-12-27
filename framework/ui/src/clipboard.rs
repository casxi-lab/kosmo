//! Clipboard media-type constants, offer state tracking, deterministic type
//! negotiation, and pure single-line [`TextModel`] copy/cut/paste helpers.

use std::fmt;

use kosmo_platform::{
    ClipboardPort, ClipboardSnapshot, MAX_CLIPBOARD_BYTES, PlatformError, SurfaceId,
};
use kosmo_text::{GraphemeSegmenter, TextBuffer};
use kosmo_types::MonoTime;

use crate::text_model::TextModel;

/// Structured mathematical expression media type carrying kalyx linear display
/// text that `kosmo-math-kalyx` reads back into a line.
pub const MIME_KOSMO_MATH_V1: &str = "application/x-kosmo-math;v=1";

/// Plain UTF-8 text fallback media type accepted by all text-capable targets.
pub const MIME_TEXT_PLAIN: &str = "text/plain";

/// Pure state mirror of the clipboard media types currently offered to the
/// focused application session.
///
/// Updated from platform offer announcements (such as server
/// `Clipboard.OfferAvailable`) so command enablement (`PASTE`) tracks live
/// clipboard availability without issuing unauthorized background reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipboardOfferState {
    types: Vec<String>,
}

impl ClipboardOfferState {
    /// Creates an empty offer state (no clipboard snapshot available).
    pub const fn new() -> ClipboardOfferState {
        ClipboardOfferState { types: Vec::new() }
    }

    /// Creates an offer state from an iterator of media type tags.
    pub fn from_types<I, S>(types: I) -> ClipboardOfferState
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        ClipboardOfferState {
            types: types.into_iter().map(Into::into).collect(),
        }
    }

    /// Replaces the tracked media types with `offered`, returning `true` if
    /// the offered list changed.
    pub fn update(&mut self, offered: &[String]) -> bool {
        if self.types.as_slice() == offered {
            return false;
        }
        self.types.clear();
        self.types.extend(offered.iter().cloned());
        true
    }

    /// Clears all offered media types.
    pub fn clear(&mut self) {
        self.types.clear();
    }

    /// Currently offered media type tags in server-advertised order.
    pub fn types(&self) -> &[String] {
        &self.types
    }

    /// Whether no clipboard media types are currently offered.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// Whether `media_type` is present in the current offer (exact match).
    pub fn contains(&self, media_type: &str) -> bool {
        self.types.iter().any(|tag| tag == media_type)
    }

    /// Pure availability check for command enablement: returns `true` iff any
    /// type in `preferred` or [`MIME_TEXT_PLAIN`] is currently offered.
    ///
    /// Unlike [`negotiate_paste_type`], this query does not perform paste
    /// negotiation or record a paste negotiation call probe.
    pub fn supports_any(&self, preferred: &[&str]) -> bool {
        preferred.iter().any(|tag| self.contains(tag)) || self.contains(MIME_TEXT_PLAIN)
    }
}

/// Selects the media type to request on paste from `offered`, choosing the
/// first entry in `preferred` present in `offered` (exact match) and falling
/// back deterministically to [`MIME_TEXT_PLAIN`] when none of `preferred`
/// matches but plain text is offered.
///
/// Returns `None` when neither `preferred` nor [`MIME_TEXT_PLAIN`] is offered.
pub fn negotiate_paste_type<'a>(offered: &'a [String], preferred: &[&'a str]) -> Option<&'a str> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-ui::clipboard_negotiate");
    for &wanted in preferred {
        if offered.iter().any(|tag| tag == wanted) {
            return Some(wanted);
        }
    }
    if offered.iter().any(|tag| tag == MIME_TEXT_PLAIN) {
        return Some(MIME_TEXT_PLAIN);
    }
    None
}

/// Error returned when a clipboard copy or cut operation cannot complete.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    /// Active source control has no selected or non-empty content to copy.
    NothingToCopy,
    /// What would be copied has a place where something is missing. The text of a copy
    /// has nothing to say so.
    HasHole,
    /// Cut was attempted on a read-only source (such as a result or history row).
    ReadOnly,
    /// The application refuses the operation while one of its jobs runs.
    Busy,
    /// Serialized payload exceeded [`MAX_CLIPBOARD_BYTES`]; nothing was truncated.
    TooLarge {
        /// Serialized payload size in bytes.
        bytes: usize,
        /// Platform ceiling in bytes.
        limit: usize,
    },
    /// Source buffer or selection changed before a deferred cut committed;
    /// source content was left intact.
    Stale,
    /// Platform clipboard write failed; source content was left intact.
    Platform(PlatformError),
}

impl fmt::Display for CopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CopyError::NothingToCopy => f.write_str("nothing to copy"),
            CopyError::HasHole => f.write_str("something is missing in what would be copied"),
            CopyError::ReadOnly => f.write_str("cannot cut from a read-only control"),
            CopyError::Busy => f.write_str("clipboard write unavailable while a job is running"),
            CopyError::TooLarge { bytes, limit } => {
                write!(f, "clipboard payload {bytes} B exceeds limit of {limit} B")
            }
            CopyError::Stale => f.write_str("source changed before deferred cut committed"),
            CopyError::Platform(err) => write!(f, "clipboard write failed: {err}"),
        }
    }
}

impl std::error::Error for CopyError {}

/// Error returned when a clipboard paste operation cannot complete.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// Clipboard currently holds no snapshot.
    Empty,
    /// Clipboard offers no supported media type and no `text/plain` fallback.
    UnknownFormat,
    /// Clipboard payload bytes were not valid UTF-8.
    InvalidUtf8,
    /// Payload failed structured math read-back validation; target was unchanged.
    ReadBackFailed,
    /// Target buffer rejected the insertion (for example, line capacity bound).
    Rejected,
    /// The application refuses the operation while one of its jobs runs.
    Busy,
    /// Target buffer or selection changed before a deferred paste executed;
    /// target content was left intact.
    Stale,
    /// Platform clipboard read failed.
    Platform(PlatformError),
}

impl fmt::Display for PasteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PasteError::Empty => f.write_str("clipboard is empty"),
            PasteError::UnknownFormat => f.write_str("clipboard offers no supported media type"),
            PasteError::InvalidUtf8 => f.write_str("clipboard payload is not valid UTF-8"),
            PasteError::ReadBackFailed => {
                f.write_str("clipboard math payload could not be read back")
            }
            PasteError::Rejected => f.write_str("target control rejected pasted text"),
            PasteError::Busy => f.write_str("paste unavailable while a job is running"),
            PasteError::Stale => f.write_str("target changed before deferred paste executed"),
            PasteError::Platform(err) => write!(f, "clipboard read failed: {err}"),
        }
    }
}

impl std::error::Error for PasteError {}

/// Builds a sealed [`ClipboardSnapshot`] (`text/plain`) from the active
/// selection of `model`, or its full text when the selection is collapsed.
///
/// Validates non-emptiness and `<= MAX_CLIPBOARD_BYTES` without truncation.
pub fn text_model_copy_snapshot<B: TextBuffer, G: GraphemeSegmenter>(
    model: &TextModel<B, G>,
) -> Result<ClipboardSnapshot, CopyError> {
    let text = if model.has_selection() {
        model.selected_text()
    } else {
        model.text()
    };
    if text.is_empty() {
        return Err(CopyError::NothingToCopy);
    }
    let bytes = text.as_bytes();
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        return Err(CopyError::TooLarge {
            bytes: bytes.len(),
            limit: MAX_CLIPBOARD_BYTES,
        });
    }
    Ok(ClipboardSnapshot::new(
        vec![MIME_TEXT_PLAIN.to_owned()],
        bytes.to_vec(),
    ))
}

/// Copies the active selection (or full text when collapsed) of `model` onto
/// `platform` as `text/plain` for `surface`, leaving `model` unchanged.
pub fn copy_text_model<B: TextBuffer, G: GraphemeSegmenter, P: ClipboardPort>(
    model: &TextModel<B, G>,
    platform: &mut P,
    surface: SurfaceId,
) -> Result<(), CopyError> {
    let snapshot = text_model_copy_snapshot(model)?;
    platform
        .set_clipboard(surface, snapshot)
        .map_err(CopyError::Platform)
}

/// Cuts the active selection (or full text when collapsed) of `model` onto
/// `platform` as `text/plain` for `surface`.
///
/// Validates `<= MAX_CLIPBOARD_BYTES` and commits the source deletion as a
/// single atomic undoable edit ONLY after `platform.set_clipboard` returns
/// `Ok(())`; any validation or platform error leaves `model` intact.
pub fn cut_text_model<B: TextBuffer, G: GraphemeSegmenter, P: ClipboardPort>(
    model: &mut TextModel<B, G>,
    platform: &mut P,
    surface: SurfaceId,
    time: MonoTime,
) -> Result<bool, CopyError> {
    let snapshot = text_model_copy_snapshot(model)?;
    let had_selection = model.has_selection();
    platform
        .set_clipboard(surface, snapshot)
        .map_err(CopyError::Platform)?;
    Ok(commit_text_model_cut(model, had_selection, time))
}

/// Deletes the cut range of `model` (`replace_selection("", time)` when a
/// selection was active, else `clear(time)`) as a single atomic undoable edit.
///
/// Callers must invoke this ONLY after `ClipboardPort::set_clipboard` succeeds.
pub fn commit_text_model_cut<B: TextBuffer, G: GraphemeSegmenter>(
    model: &mut TextModel<B, G>,
    had_selection: bool,
    time: MonoTime,
) -> bool {
    if had_selection && model.has_selection() {
        model.replace_selection("", time)
    } else {
        model.clear(time)
    }
}

/// Negotiates `text/plain` from `offered`, reads the clipboard snapshot via
/// `platform.get_clipboard`, validates UTF-8, and replaces the active
/// selection (or inserts at the caret) in `model` as a single atomic undoable
/// edit, filtering forbidden single-line breaks (`U+000A`–`U+000D`, `U+0085`,
/// `U+2028`, `U+2029`) while preserving horizontal tab (`U+0009`).
///
/// Returns [`PasteError::Rejected`] when the underlying [`TextBuffer`] rejects
/// the replacement, leaving `model` unchanged.
pub fn paste_text_model<B: TextBuffer, G: GraphemeSegmenter, P: ClipboardPort>(
    model: &mut TextModel<B, G>,
    offered: &[String],
    platform: &mut P,
    surface: SurfaceId,
    time: MonoTime,
) -> Result<bool, PasteError> {
    if offered.is_empty() {
        return Err(PasteError::Empty);
    }
    let Some(wanted) = negotiate_paste_type(offered, &[MIME_TEXT_PLAIN]) else {
        return Err(PasteError::UnknownFormat);
    };
    let Some(data) = platform
        .get_clipboard(surface, wanted)
        .map_err(PasteError::Platform)?
    else {
        return Err(PasteError::Empty);
    };
    let text = std::str::from_utf8(&data.bytes).map_err(|_| PasteError::InvalidUtf8)?;
    model
        .try_replace_selection(text, time)
        .map_err(|_| PasteError::Rejected)
}
