//! The display model of exact results, and their rendering as lines of text
//! without a screen.
//!
//! A [`DisplayItem`] is what one result shows: a value, a mathematical
//! state, an error, or an output line of the computation library that could
//! not be read, with the [`Versions`] of the request whose result it is. A
//! value has a [`ValueKind`], and it can hold only under a condition or be
//! computed under assumptions, which are then shown on lines of their own.
//! The place of an error is in the snapshot that the request was converted
//! from, never in the line being edited, whose content may have changed
//! since.
//!
//! The model does not judge whether a result is current. Whoever shows it
//! compares its versions with the current ones and passes the outcome as
//! [`Freshness`], and [`DisplayItem::lines`] marks a stale result.
//! [`DisplayItem::parts`] gives a value in two dimensions, with its condition
//! and its assumptions.
//!
//! ```
//! use kosmo_math_model::display::{Content, DisplayItem, Freshness};
//! use kosmo_math_model::version::{SettingsVersion, Versions};
//!
//! let item = DisplayItem {
//!     versions: Versions::default(),
//!     content: Content::Value("1/2".to_string()),
//! };
//! assert_eq!(item.lines(Freshness::Current), ["value (source 0, settings 0): 1/2"]);
//!
//! // After the settings changed, the result is shown as stale.
//! let current = Versions {
//!     settings: SettingsVersion::new(1),
//!     ..Versions::default()
//! };
//! assert_ne!(item.versions, current);
//! assert_eq!(
//!     item.lines(Freshness::Stale),
//!     ["value (source 0, settings 0, stale): 1/2"]
//! );
//! ```

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use crate::Place;
use crate::version::Versions;

mod value_kind;

pub use value_kind::ValueKind;

/// The most bytes of an item's text that a rendering shows after its
/// colon, or after the colons of its lines together. A longer text is cut
/// and followed by ` ... (L bytes)` with its length `L`, as
/// [`DisplayItem::render`] describes. The bound is the default
/// `max_output_bytes` of kalyx 0.2.0, which bounds the whole output line and
/// which kosmo's default limits keep, so that the display text of every
/// value computed under either is shown whole, with its condition.
pub const MAX_DISPLAY_BYTES: usize = 65_536;

/// One result as the display model holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayItem {
    /// The versions of the request whose result it is.
    pub versions: Versions,
    /// What the result shows.
    pub content: Content,
}

/// Whether a result is shown as the current one or as stale, as whoever
/// shows it judges from its versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Freshness {
    /// The result of the current versions.
    Current,
    /// A result of versions that are no longer current.
    Stale,
}

/// What a result shows.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// An exact value of the kind [`ValueKind::Term`], by its display text
    /// as kalyx writes it: text that its grammar reads back as the same
    /// value.
    Value(String),
    /// An exact value of any other kind.
    Answer(Answer),
    /// A mathematical state, by its name, such as `IterationLimit`.
    State(String),
    /// An error, by its kind and its place in the submitted snapshot.
    Error {
        /// What went wrong.
        kind: ErrorKind,
        /// Where in the submitted snapshot it went wrong.
        place: Place,
        /// The characters of the line that the place is about, as
        /// [`LinearText::characters`](crate::LinearText::characters) counts
        /// them, or `None` when the line has no template: its items are its
        /// characters then.
        characters: Option<Range<usize>>,
    },
    /// An error in an operand of the request or in a calculation that the
    /// request ran inside itself.
    ErrorAt {
        /// What went wrong.
        kind: ErrorKind,
        /// Which operand and which calculation the error is in.
        location: Location,
        /// Where in that text it went wrong.
        place: TextPlace,
        /// The characters of the line that the place is about, as in
        /// [`Content::Error`].
        characters: Option<Range<usize>>,
    },
    /// An output line that could not be read, which is shown as an internal
    /// error.
    Unreadable(Unreadable),
}

/// An exact value whose kind is not [`ValueKind::Term`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// What kind of value it is.
    pub kind: ValueKind,
    /// Its display text as kalyx writes it.
    pub text: String,
    /// The condition under which the value holds, as kalyx writes it, or
    /// `None` when it holds wherever the input is defined. Several
    /// conditions are one text, such as `and(x != 0, y != 0)`.
    pub condition: Option<String>,
    /// The assumptions that the value was computed under, as kalyx writes
    /// them, such as `x: positive`, or `None` when there are none.
    pub assumptions: Option<String>,
}

/// Which text of a request an error is in: an operand, and the calculations
/// that the request ran inside itself, from the outermost to the innermost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The operand: 0 for the input, then the operands in their order.
    pub operand: u64,
    /// The calculations inside the request.
    pub frames: Vec<Frame>,
}

/// The place of an error in the text that its [`Location`] names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextPlace {
    /// The text is the input, and this is the place in the submitted
    /// snapshot.
    Input(Place),
    /// The text is another operand, whose line is not known. These are the
    /// bytes of its text that the output line gives, or `None` for the whole
    /// operand.
    Operand(Option<Range<usize>>),
    /// The text is another operand, and this is the place in the snapshot
    /// from which that operand was converted.
    OperandLine(Place),
}

/// A calculation that a request ran inside itself, and the operand of that
/// calculation which the error is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The name of the operation, such as `ineq`.
    pub name: String,
    /// The operand of that calculation: 0 for its input.
    pub operand: u64,
}

impl Location {
    /// Whether the error is in the text of the input: the operand is the
    /// input, and so is that of every calculation inside the request.
    pub fn is_input(&self) -> bool {
        self.operand == 0 && self.frames.iter().all(|frame| frame.operand == 0)
    }
}

impl fmt::Display for Location {
    /// The location as an output line of kalyx writes it, such as
    /// `0>ineq#0`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.operand)?;
        for frame in &self.frames {
            write!(f, ">{}#{}", frame.name, frame.operand)?;
        }
        Ok(())
    }
}

/// The kind of an error, as kalyx 0.2.0 names it. Its fifteen kinds have a
/// variant of their own here; [`ErrorKind::Other`] holds any other kind by
/// its name.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// A limit of the request was reached.
    ResourceLimit(LimitExceeded),
    /// The request was cancelled.
    Cancelled,
    /// The deadline of the request passed.
    DeadlineExceeded,
    /// The input does not follow the grammar.
    Syntax,
    /// The input holds a symbol that the operation cannot use.
    UnknownSymbol,
    /// A division by zero.
    DivisionByZero,
    /// An exponent that is not an integer.
    NonIntegerExponent,
    /// The input is not a polynomial in the variable with rational
    /// coefficients.
    NotPolynomial,
    /// A request that this version of kalyx does not support, such as one
    /// whose variable is the reserved name `pi`, `i` or `undefined`.
    Unsupported,
    /// A fault of kalyx itself.
    Internal,
    /// A function or the operation is not defined for what it is given,
    /// such as `log(0)`.
    OutsideDomain,
    /// Values that must belong to the same structure, such as one number
    /// field, belong to different ones.
    VariableMismatch,
    /// An interval or a width that the operation cannot use: its ends are in
    /// the wrong order, it is not a single interval, or the width is not
    /// positive.
    InvalidInterval,
    /// The assumptions contradict each other.
    ContradictoryAssumptions,
    /// A name is given a value twice or cannot have one, or the value is not
    /// written as `name = value`.
    InvalidBinding,
    /// A kind that has no variant of its own here, by the name that the
    /// output line gives: a new kind of a later version.
    Other(String),
}

impl ErrorKind {
    /// The name of the kind, as an output line of kalyx writes it.
    pub fn name(&self) -> &str {
        match self {
            ErrorKind::ResourceLimit(_) => "ResourceLimit",
            ErrorKind::Cancelled => "Cancelled",
            ErrorKind::DeadlineExceeded => "DeadlineExceeded",
            ErrorKind::Syntax => "Syntax",
            ErrorKind::UnknownSymbol => "UnknownSymbol",
            ErrorKind::DivisionByZero => "DivisionByZero",
            ErrorKind::NonIntegerExponent => "NonIntegerExponent",
            ErrorKind::NotPolynomial => "NotPolynomial",
            ErrorKind::Unsupported => "Unsupported",
            ErrorKind::Internal => "Internal",
            ErrorKind::OutsideDomain => "OutsideDomain",
            ErrorKind::VariableMismatch => "VariableMismatch",
            ErrorKind::InvalidInterval => "InvalidInterval",
            ErrorKind::ContradictoryAssumptions => "ContradictoryAssumptions",
            ErrorKind::InvalidBinding => "InvalidBinding",
            ErrorKind::Other(name) => name,
        }
    }
}

/// The limit that a request reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitExceeded {
    /// The limit.
    pub limit: LimitId,
    /// Where the limit was reached, such as `Value`, for the limits that
    /// count storage.
    pub scope: Option<String>,
    /// The value of the limit in force.
    pub allowed: u64,
    /// How far the request went.
    pub amount: LimitAmount,
}

/// Which limit a request reached.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LimitId {
    /// A field of kalyx's `Limits`, by its name, such as `max_work`.
    Field(String),
    /// A parameter of the request, by its name as the output line writes
    /// it: escaped, so that it holds no ASCII control character. kalyx
    /// 0.2.0 writes a backslash as `\\`, the other bytes from `0x00` to
    /// `0x1F` and `0x7F` as escapes, and every other byte as it is.
    Parameter(String),
}

/// How far a request went past a limit.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitAmount {
    /// The total at the check.
    Used(u64),
    /// The amount needed.
    Required(u64),
    /// An upper bound of the amount needed.
    Bound(u64),
}

/// Why an output line could not be read.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// The line is not UTF-8.
    NotUtf8,
    /// The line does not end with a line feed.
    Unterminated,
    /// The line holds an ASCII control character, a byte from `0x00` to
    /// `0x1F` or `0x7F`, other than the tabs between its fields and the
    /// final line feed.
    ControlCharacter,
    /// The first field names none of the kinds in [`LineKind`].
    UnknownKind,
    /// The line is an answer line, and its value has none of the kinds in
    /// [`ValueKind`] that such a line holds.
    UnknownValueKind,
    /// The line has the wrong number of fields for its kind.
    FieldCount {
        /// The kind of the line.
        kind: LineKind,
        /// The number of fields it has.
        found: usize,
        /// The number of fields that a line of its kind has.
        expected: usize,
    },
    /// A field is not written as the format of output lines requires.
    Malformed,
    /// The span of an error does not lie in the linear text of the
    /// submitted snapshot, that of the input or of the operand.
    SpanOutside {
        /// The span, as the line gives it.
        span: Range<usize>,
        /// The length of the text in bytes.
        len: usize,
    },
    /// The line echoes versions other than those of the request.
    OtherVersions,
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unreadable::NotUtf8 => f.write_str("the output line is not UTF-8"),
            Unreadable::Unterminated => {
                f.write_str("the output line does not end with a line feed")
            }
            Unreadable::ControlCharacter => {
                f.write_str("the output line holds a control character")
            }
            Unreadable::UnknownKind => f.write_str("the output line is of an unknown kind"),
            Unreadable::UnknownValueKind => {
                f.write_str("the value of the output line is of an unknown kind")
            }
            Unreadable::FieldCount {
                kind,
                found,
                expected,
            } => {
                let fields = if *found == 1 { "field" } else { "fields" };
                write!(
                    f,
                    "the output line has {found} {fields}; {} line has {expected}",
                    kind.with_article()
                )
            }
            Unreadable::Malformed => f.write_str("a field of the output line is malformed"),
            Unreadable::SpanOutside { span, len } => write!(
                f,
                "the span {}..{} does not lie in the {len} bytes of the text",
                span.start, span.end
            ),
            Unreadable::OtherVersions => {
                f.write_str("the output line echoes other versions than the request")
            }
        }
    }
}

/// The kind of an output line that kosmo reads, which fixes its number of
/// fields.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// A value line.
    Value,
    /// A state line.
    State,
    /// An error line.
    Error,
    /// An answer line.
    Answer,
    /// An error line with a location.
    ErrorAt,
}

impl LineKind {
    /// The kind as the first field of a line writes it, after an article.
    const fn with_article(self) -> &'static str {
        match self {
            LineKind::Value => "a value",
            LineKind::State => "a state",
            LineKind::Error => "an error",
            LineKind::Answer => "an answer",
            LineKind::ErrorAt => "an error-at",
        }
    }
}

impl DisplayItem {
    /// The item as lines of text, without line feeds: the line of
    /// [`DisplayItem::render`], then a line for the condition of a value and
    /// one for its assumptions, each only when the value has them:
    ///
    /// ```text
    /// function-value (source 1, settings 0): log(x)
    /// condition (source 1, settings 0): x != 0
    /// ```
    ///
    /// A value without its condition can be wrong, so whoever shows an item
    /// shows all of its lines.
    pub fn lines(&self, freshness: Freshness) -> Vec<String> {
        self.lines_within(freshness, MAX_DISPLAY_BYTES)
    }

    /// The lines of [`DisplayItem::lines`], their texts after the colons
    /// bounded by `bound` bytes together in place of [`MAX_DISPLAY_BYTES`].
    /// Each text may take an equal part of the bound, and what a short one
    /// leaves goes to the longer ones. A text that is longer than its part is
    /// cut as [`DisplayItem::render_within`] cuts it, so the condition of a
    /// long value is always among the lines, and a cut condition says so.
    ///
    /// ```
    /// use kosmo_math_model::display::{Answer, Content, DisplayItem, Freshness, ValueKind};
    /// use kosmo_math_model::version::Versions;
    ///
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Answer(Answer {
    ///         kind: ValueKind::FunctionValue,
    ///         text: "log(x) + log(y)".to_string(),
    ///         condition: Some("and(x != 0, y != 0)".to_string()),
    ///         assumptions: None,
    ///     }),
    /// };
    /// assert_eq!(
    ///     item.lines_within(Freshness::Current, 20),
    ///     [
    ///         "function-value (source 0, settings 0): log(x) + l ... (15 bytes)",
    ///         "condition (source 0, settings 0): and(x != 0 ... (19 bytes)",
    ///     ]
    /// );
    /// ```
    pub fn lines_within(&self, freshness: Freshness, bound: usize) -> Vec<String> {
        let mut lengths = vec![self.content.text().len()];
        lengths.extend(self.content.details().iter().map(|(_, text)| text.len()));
        let first = parts_of(bound, &lengths).first().copied().unwrap_or(bound);
        let mut lines = vec![self.render_within(freshness, first)];
        lines.extend(self.details_within(freshness, bound - first));
        lines
    }

    /// The lines of [`DisplayItem::lines`] after the first: those of the
    /// condition and of the assumptions, their texts after the colons
    /// bounded by `bound` bytes together, shared as
    /// [`DisplayItem::lines_within`] shares its bound. None for content that
    /// has neither. A view that puts text of its own around the first line
    /// takes the other lines from here.
    pub fn details_within(&self, freshness: Freshness, bound: usize) -> Vec<String> {
        let details = self.content.details();
        let lengths: Vec<usize> = details.iter().map(|(_, text)| text.len()).collect();
        details
            .iter()
            .zip(parts_of(bound, &lengths))
            .map(|((head, text), part)| self.line(head, text, freshness, part))
            .collect()
    }

    /// The first line of the item as text, with no line feed at its end. The
    /// condition and the assumptions of a value are not in it, so whoever
    /// shows an item takes [`DisplayItem::lines`]. When the item is read from
    /// an output line, its strings hold no ASCII control character, so the
    /// line holds no line feed or carriage return:
    ///
    /// ```text
    /// <head> (source S, settings T[, stale]): <text>
    /// ```
    ///
    /// - The head is `value`, `state` or `error`, the name of the kind of
    ///   any other value, such as `roots`, or `internal error` for an output
    ///   line that could not be read.
    /// - `S` and `T` are the source and settings versions of the request.
    ///   The context version is not written: no operation changes it yet.
    /// - `, stale` marks a result shown as [`Freshness::Stale`].
    /// - The text of a value is its display text as it is, and the text of
    ///   a state its name.
    /// - The text of an error is the name of its kind. A `ResourceLimit`
    ///   adds `(L, allowed A, W N)`: `L` is the name of a field of the
    ///   limits, or `parameter` and the escaped name of a parameter,
    ///   followed by ` in` and the scope when there is one; `A` is the
    ///   value of the limit; `W N` is `used N`, `required N` or
    ///   `required at most N`. Then comes the place: ` at items a..b` for
    ///   a fragment, ` at position i` for a position and
    ///   ` on the whole line`. In the line of an operand ` of operand k`
    ///   follows, and in a text whose line is not known the place is
    ///   ` at bytes a..b`. An error in such a text or in a calculation
    ///   inside the request ends with its [`Location`], as in
    ///   ` (location 0>ineq#0)`. kalyx's message is not shown.
    /// - The text of an output line that could not be read says why, in
    ///   English.
    ///
    /// Text longer than [`MAX_DISPLAY_BYTES`] keeps its longest beginning
    /// that ends on a UTF-8 character boundary within that many bytes,
    /// followed by ` ... (L bytes)` with its length `L`. The rendering
    /// depends only on the item and `freshness`.
    pub fn render(&self, freshness: Freshness) -> String {
        self.render_within(freshness, MAX_DISPLAY_BYTES)
    }

    /// The item rendered as [`DisplayItem::render`] renders it, with the
    /// text after the colon bounded by `bound` bytes in place of
    /// [`MAX_DISPLAY_BYTES`]: a longer text keeps its longest beginning
    /// that ends on a UTF-8 character boundary within `bound` bytes,
    /// followed by ` ... (L bytes)` with its length `L`. A view that shows
    /// fewer bytes than the display model holds renders with its own
    /// bound.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::render` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    ///
    /// ```
    /// use kosmo_math_model::display::{Content, DisplayItem, Freshness};
    /// use kosmo_math_model::version::Versions;
    ///
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Value("1234567/89".to_string()),
    /// };
    /// assert_eq!(
    ///     item.render_within(Freshness::Current, 4),
    ///     "value (source 0, settings 0): 1234 ... (10 bytes)"
    /// );
    /// assert_eq!(item.render_within(Freshness::Current, 10), item.render(Freshness::Current));
    /// ```
    pub fn render_within(&self, freshness: Freshness, bound: usize) -> String {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::render");
        let head = match &self.content {
            Content::Value(_) => "value",
            Content::Answer(answer) => answer.kind.name(),
            Content::State(_) => "state",
            Content::Error { .. } | Content::ErrorAt { .. } => "error",
            Content::Unreadable(_) => "internal error",
        };
        self.line(head, &self.content.text(), freshness, bound)
    }

    /// The line with the head `head` and the text `text` within `bound`
    /// bytes.
    fn line(&self, head: &str, text: &str, freshness: Freshness, bound: usize) -> String {
        let stale = match freshness {
            Freshness::Current => "",
            Freshness::Stale => ", stale",
        };
        let (shown, cut) = bounded(text, bound);
        format!(
            "{head} (source {}, settings {}{stale}): {shown}{cut}",
            self.versions.source.get(),
            self.versions.settings.get()
        )
    }
}

impl Content {
    /// The kind of an error, or `None` for content that is no error.
    pub fn error_kind(&self) -> Option<&ErrorKind> {
        match self {
            Content::Error { kind, .. } | Content::ErrorAt { kind, .. } => Some(kind),
            _ => None,
        }
    }

    /// What a value holds under: its condition and its assumptions, each
    /// after its head, and only those that it has.
    fn details(&self) -> Vec<(&'static str, &str)> {
        let Content::Answer(answer) = self else {
            return Vec::new();
        };
        let details = [
            ("condition", &answer.condition),
            ("assumptions", &answer.assumptions),
        ];
        details
            .into_iter()
            .filter_map(|(head, text)| Some((head, text.as_deref()?)))
            .collect()
    }

    /// The display text of a value that can go into a line of input, by its
    /// kind: see [`ValueKind::is_input`]. A condition of the value is not
    /// part of the text.
    pub fn input_text(&self) -> Option<&str> {
        match self {
            Content::Value(text) => Some(text),
            Content::Answer(answer) if answer.kind.is_input() => Some(&answer.text),
            _ => None,
        }
    }

    /// The text that a copy of a value gives, or `None` for content that is
    /// no value: its display text, followed by a line for its condition and
    /// one for its assumptions when it has them. The text of a value without
    /// either is its display text alone.
    ///
    /// ```
    /// use kosmo_math_model::display::{Answer, Content, ValueKind};
    ///
    /// let content = Content::Answer(Answer {
    ///     kind: ValueKind::FunctionValue,
    ///     text: "log(x)".to_string(),
    ///     condition: Some("x != 0".to_string()),
    ///     assumptions: None,
    /// });
    /// assert_eq!(content.copied_text().as_deref(), Some("log(x)\ncondition: x != 0"));
    /// ```
    pub fn copied_text(&self) -> Option<Cow<'_, str>> {
        let mut copied = match self {
            Content::Value(text) => Cow::Borrowed(text.as_str()),
            Content::Answer(answer) => Cow::Borrowed(answer.text.as_str()),
            _ => return None,
        };
        for (head, text) in self.details() {
            copied.to_mut().extend(["\n", head, ": ", text]);
        }
        Some(copied)
    }

    /// The text after the colon of the rendering, before the bound.
    fn text(&self) -> Cow<'_, str> {
        match self {
            Content::Value(text) | Content::State(text) => Cow::Borrowed(text),
            Content::Answer(answer) => Cow::Borrowed(&answer.text),
            Content::Error {
                kind,
                place,
                characters,
            } => Cow::Owned(format!(
                "{}{}{}",
                kind.name(),
                limit_of(kind),
                place_of(*place, characters.as_ref())
            )),
            Content::ErrorAt {
                kind,
                location,
                place,
                characters,
            } => {
                // The operand alone is named with its place.
                let named =
                    matches!(place, TextPlace::OperandLine(_)) && location.frames.is_empty();
                let place = match place {
                    TextPlace::Input(place) => place_of(*place, characters.as_ref()),
                    TextPlace::Operand(Some(span)) => {
                        format!(" at bytes {}..{}", span.start, span.end)
                    }
                    TextPlace::Operand(None) => String::new(),
                    TextPlace::OperandLine(place) => {
                        let place = place_of(*place, characters.as_ref());
                        format!("{place} of operand {}", location.operand)
                    }
                };
                let location = if named {
                    String::new()
                } else {
                    format!(" (location {location})")
                };
                Cow::Owned(format!(
                    "{}{}{place}{location}",
                    kind.name(),
                    limit_of(kind)
                ))
            }
            Content::Unreadable(reason) => Cow::Owned(reason.to_string()),
        }
    }
}

/// The limit of a `ResourceLimit` in brackets after a space, or nothing for
/// any other kind.
fn limit_of(kind: &ErrorKind) -> String {
    let ErrorKind::ResourceLimit(exceeded) = kind else {
        return String::new();
    };
    let limit = match &exceeded.limit {
        LimitId::Field(name) => name.clone(),
        LimitId::Parameter(name) => format!("parameter {name}"),
    };
    let scope = exceeded
        .scope
        .as_ref()
        .map(|scope| format!(" in {scope}"))
        .unwrap_or_default();
    let (word, amount) = match exceeded.amount {
        LimitAmount::Used(amount) => ("used", amount),
        LimitAmount::Required(amount) => ("required", amount),
        LimitAmount::Bound(amount) => ("required at most", amount),
    };
    format!(
        " ({limit}{scope}, allowed {}, {word} {amount})",
        exceeded.allowed
    )
}

/// The place of an error, after a space: the characters `characters` of the
/// line, or else the items of the place.
fn place_of(place: Place, characters: Option<&Range<usize>>) -> String {
    let items = match place {
        Place::Line => return " on the whole line".to_string(),
        Place::Fragment(fragment) => fragment.range(),
        Place::Position(position) => position.index..position.index,
    };
    let Range { start, end } = characters.unwrap_or(&items);
    match place {
        Place::Position(_) => format!(" at position {start}"),
        _ => format!(" at items {start}..{end}"),
    }
}

/// `text` within `bound` bytes, and what follows it: nothing when it fits,
/// or else its length.
fn bounded(text: &str, bound: usize) -> (&str, String) {
    let shown = beginning(text, bound);
    if shown.len() == text.len() {
        return (text, String::new());
    }
    (shown, format!(" ... ({} bytes)", text.len()))
}

/// The longest beginning of `text` that ends on a character boundary within
/// `bound` bytes: the whole text when it fits.
pub(crate) fn beginning(text: &str, bound: usize) -> &str {
    let end = text.floor_char_boundary(bound);
    text.get(..end).unwrap_or_default()
}

/// The bytes that each of the texts of `lengths` may take of `bound`: an
/// equal part, and what the shorter texts leave shared among the longer ones.
pub(crate) fn parts_of(bound: usize, lengths: &[usize]) -> Vec<usize> {
    let mut parts = vec![0; lengths.len()];
    let mut shortest_first: Vec<(usize, usize)> = lengths.iter().copied().enumerate().collect();
    shortest_first.sort_by_key(|&(_, length)| length);
    let (mut left, mut waiting) = (bound, lengths.len());
    for (k, length) in shortest_first {
        let part = length.min(left.checked_div(waiting).unwrap_or(0));
        if let Some(slot) = parts.get_mut(k) {
            *slot = part;
        }
        left -= part;
        waiting -= 1;
    }
    parts
}

#[cfg(test)]
mod tests;
