//! Replaceable text storage, grapheme cluster segmentation, and shaping seams.
//!
//! Callers of [`TextBuffer`], [`GraphemeSegmenter`], and [`TextShaper`] depend
//! only on the traits so alternative buffers (such as a rope or piece table),
//! segmenters, or shapers can be substituted without changing editing or
//! presentation logic. The defaults are [`StringBuffer`],
//! [`IcuGraphemeSegmenter`], and [`FontSet`].

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use kosmo_types::Fx;

use crate::fonts::FontSet;
use crate::layout::{Paragraph, TextError, TextStyle};

/// Why a [`TextBuffer`] mutation cannot be applied.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextBufferError {
    /// The byte range is inverted, extends beyond the buffer length, or does
    /// not fall on UTF-8 character boundaries.
    InvalidRange,
}

impl fmt::Display for TextBufferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextBufferError::InvalidRange => {
                f.write_str("byte range is out of bounds or not on UTF-8 character boundaries")
            }
        }
    }
}

impl core::error::Error for TextBufferError {}

/// Replaceable UTF-8 text storage interface.
///
/// Editing models program against this trait rather than a concrete storage
/// representation so a contiguous [`StringBuffer`] can later be swapped for a
/// chunked buffer, piece table, or rope without changing callers.
pub trait TextBuffer {
    /// Total length of the stored UTF-8 text in bytes.
    fn len(&self) -> usize;

    /// Whether the buffer contains zero bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the entire text, borrowing when contiguous or materializing an
    /// owned copy for non-contiguous storage.
    fn text(&self) -> Cow<'_, str>;

    /// Returns the UTF-8 substring in `range`, or `None` when `range` is
    /// inverted, out of bounds, or not on UTF-8 character boundaries.
    fn slice(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        let full = self.text();
        if range.start > range.end || range.end > full.len() {
            return None;
        }
        if !full.is_char_boundary(range.start) || !full.is_char_boundary(range.end) {
            return None;
        }
        match full {
            Cow::Borrowed(s) => Some(Cow::Borrowed(&s[range])),
            Cow::Owned(s) => Some(Cow::Owned(String::from(&s[range]))),
        }
    }

    /// Whether `byte_offset` lies on a UTF-8 character boundary within
    /// `0..=self.len()`.
    fn is_char_boundary(&self, byte_offset: usize) -> bool {
        let full = self.text();
        byte_offset <= full.len() && full.is_char_boundary(byte_offset)
    }

    /// Replaces `range` with `replacement`.
    ///
    /// Returns [`TextBufferError::InvalidRange`] without modifying the buffer
    /// when `range` is inverted, out of bounds, or not on UTF-8 character
    /// boundaries.
    fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<(), TextBufferError>;

    /// Replaces the entire buffer contents with `text`.
    fn set_text(&mut self, text: &str) {
        let _ = self.replace_range(0..self.len(), text);
    }

    /// Removes all bytes from the buffer.
    fn clear(&mut self) {
        self.set_text("");
    }
}

impl<B: TextBuffer + ?Sized> TextBuffer for &mut B {
    fn len(&self) -> usize {
        (**self).len()
    }

    fn is_empty(&self) -> bool {
        (**self).is_empty()
    }

    fn text(&self) -> Cow<'_, str> {
        (**self).text()
    }

    fn slice(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        (**self).slice(range)
    }

    fn is_char_boundary(&self, byte_offset: usize) -> bool {
        (**self).is_char_boundary(byte_offset)
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<(), TextBufferError> {
        (**self).replace_range(range, replacement)
    }

    fn set_text(&mut self, text: &str) {
        (**self).set_text(text);
    }

    fn clear(&mut self) {
        (**self).clear();
    }
}

/// Default [`TextBuffer`] backed by a contiguous [`String`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct StringBuffer {
    text: String,
}

impl StringBuffer {
    /// Creates an empty [`StringBuffer`].
    pub const fn new() -> StringBuffer {
        StringBuffer {
            text: String::new(),
        }
    }

    /// Returns the stored text as a string slice.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Consumes the buffer and returns the inner [`String`].
    pub fn into_string(self) -> String {
        self.text
    }
}

impl From<String> for StringBuffer {
    fn from(text: String) -> StringBuffer {
        StringBuffer { text }
    }
}

impl From<&str> for StringBuffer {
    fn from(text: &str) -> StringBuffer {
        StringBuffer {
            text: String::from(text),
        }
    }
}

impl AsRef<str> for StringBuffer {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl TextBuffer for StringBuffer {
    fn len(&self) -> usize {
        self.text.len()
    }

    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.text)
    }

    fn slice(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        if range.start > range.end || range.end > self.text.len() {
            return None;
        }
        if !self.text.is_char_boundary(range.start) || !self.text.is_char_boundary(range.end) {
            return None;
        }
        Some(Cow::Borrowed(&self.text[range]))
    }

    fn is_char_boundary(&self, byte_offset: usize) -> bool {
        byte_offset <= self.text.len() && self.text.is_char_boundary(byte_offset)
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<(), TextBufferError> {
        if range.start > range.end || range.end > self.text.len() {
            return Err(TextBufferError::InvalidRange);
        }
        if !self.text.is_char_boundary(range.start) || !self.text.is_char_boundary(range.end) {
            return Err(TextBufferError::InvalidRange);
        }
        self.text.replace_range(range, replacement);
        Ok(())
    }

    fn set_text(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
    }

    fn clear(&mut self) {
        self.text.clear();
    }
}

/// Replaceable grapheme cluster segmentation interface.
///
/// The default implementation is [`IcuGraphemeSegmenter`], which implements
/// UAX 29 extended grapheme cluster boundaries from compiled ICU4X data.
pub trait GraphemeSegmenter {
    /// Returns all grapheme cluster boundary byte offsets in `text` in strictly
    /// ascending order.
    ///
    /// For empty `text`, returns `[0]`. For non-empty `text`, starts with `0`
    /// and ends with `text.len()`. Every returned offset lies on a UTF-8
    /// character boundary of `text`.
    fn boundaries(&self, text: &str) -> Vec<usize>;

    /// Whether `byte_offset` is a grapheme cluster boundary of `text`.
    fn is_boundary(&self, text: &str, byte_offset: usize) -> bool {
        if byte_offset > text.len() || !text.is_char_boundary(byte_offset) {
            return false;
        }
        self.boundaries(text).binary_search(&byte_offset).is_ok()
    }

    /// Snaps `byte_offset` to the largest grapheme cluster boundary
    /// `<= byte_offset`, clamping offsets past `text.len()` to `text.len()`.
    /// Never panics.
    fn floor_boundary(&self, text: &str, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(text.len());
        let bounds = self.boundaries(text);
        match bounds.binary_search(&clamped) {
            Ok(idx) => bounds[idx],
            Err(insert_idx) => insert_idx
                .checked_sub(1)
                .and_then(|idx| bounds.get(idx).copied())
                .unwrap_or(0),
        }
    }

    /// Returns the grapheme cluster boundary strictly preceding `byte_offset`,
    /// or `0` when `byte_offset == 0`.
    fn prev_boundary(&self, text: &str, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(text.len());
        let bounds = self.boundaries(text);
        let idx = match bounds.binary_search(&clamped) {
            Ok(idx) => idx,
            Err(insert_idx) => insert_idx,
        };
        idx.checked_sub(1)
            .and_then(|prev| bounds.get(prev).copied())
            .unwrap_or(0)
    }

    /// Returns the grapheme cluster boundary strictly following `byte_offset`,
    /// or `text.len()` when `byte_offset >= text.len()`.
    fn next_boundary(&self, text: &str, byte_offset: usize) -> usize {
        if byte_offset >= text.len() {
            return text.len();
        }
        let bounds = self.boundaries(text);
        let next_idx = match bounds.binary_search(&byte_offset) {
            Ok(idx) => idx.saturating_add(1),
            Err(insert_idx) => insert_idx,
        };
        bounds.get(next_idx).copied().unwrap_or(text.len())
    }

    /// Converts a UTF-8 byte offset to a grapheme cluster index in
    /// `0..=self.grapheme_count(text)`.
    ///
    /// Non-boundary offsets snap to the preceding grapheme boundary, and
    /// offsets past `text.len()` clamp to the end. Never panics.
    fn byte_to_grapheme(&self, text: &str, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(text.len());
        let bounds = self.boundaries(text);
        match bounds.binary_search(&clamped) {
            Ok(idx) => idx,
            Err(insert_idx) => insert_idx.saturating_sub(1),
        }
    }

    /// Converts a grapheme cluster index to its UTF-8 byte offset.
    ///
    /// Indices beyond the grapheme cluster count clamp to `text.len()`. Never
    /// panics.
    fn grapheme_to_byte(&self, text: &str, grapheme_index: usize) -> usize {
        let bounds = self.boundaries(text);
        bounds.get(grapheme_index).copied().unwrap_or(text.len())
    }

    /// Number of grapheme clusters in `text`.
    fn grapheme_count(&self, text: &str) -> usize {
        self.boundaries(text).len().saturating_sub(1)
    }

    /// Byte length of each grapheme cluster in `text`, in logical order.
    fn grapheme_byte_lengths(&self, text: &str) -> Vec<usize> {
        let bounds = self.boundaries(text);
        bounds
            .windows(2)
            .map(|pair| pair[1].saturating_sub(pair[0]))
            .collect()
    }
}

impl<G: GraphemeSegmenter + ?Sized> GraphemeSegmenter for &G {
    fn boundaries(&self, text: &str) -> Vec<usize> {
        (**self).boundaries(text)
    }

    fn is_boundary(&self, text: &str, byte_offset: usize) -> bool {
        (**self).is_boundary(text, byte_offset)
    }

    fn floor_boundary(&self, text: &str, byte_offset: usize) -> usize {
        (**self).floor_boundary(text, byte_offset)
    }

    fn prev_boundary(&self, text: &str, byte_offset: usize) -> usize {
        (**self).prev_boundary(text, byte_offset)
    }

    fn next_boundary(&self, text: &str, byte_offset: usize) -> usize {
        (**self).next_boundary(text, byte_offset)
    }

    fn byte_to_grapheme(&self, text: &str, byte_offset: usize) -> usize {
        (**self).byte_to_grapheme(text, byte_offset)
    }

    fn grapheme_to_byte(&self, text: &str, grapheme_index: usize) -> usize {
        (**self).grapheme_to_byte(text, grapheme_index)
    }

    fn grapheme_count(&self, text: &str) -> usize {
        (**self).grapheme_count(text)
    }

    fn grapheme_byte_lengths(&self, text: &str) -> Vec<usize> {
        (**self).grapheme_byte_lengths(text)
    }
}

/// Default [`GraphemeSegmenter`] backed by ICU4X
/// (`icu_segmenter::GraphemeClusterSegmenter`) with compiled UAX 29 data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IcuGraphemeSegmenter;

impl IcuGraphemeSegmenter {
    /// Creates an ICU4X extended grapheme cluster segmenter.
    pub const fn new() -> IcuGraphemeSegmenter {
        IcuGraphemeSegmenter
    }
}

impl GraphemeSegmenter for IcuGraphemeSegmenter {
    fn boundaries(&self, text: &str) -> Vec<usize> {
        let segmenter = icu_segmenter::GraphemeClusterSegmenter::new();
        segmenter.segment_str(text).collect()
    }
}

/// Replaceable shaping and line-breaking interface.
///
/// A shaper owns both glyph shaping and line breaking through
/// [`TextShaper::shape_paragraph`]: passing `None` for `max_width` shapes a
/// single unwrapped line (apart from explicit line breaks), while passing
/// `Some(max_width)` breaks lines to fit that width. [`FontSet`] provides the
/// default parley-backed implementation.
pub trait TextShaper {
    /// Shapes `text` in `style`, breaking lines at `max_width` when provided.
    fn shape_paragraph(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<Fx>,
    ) -> Result<Paragraph, TextError>;

    /// Returns the horizontal caret position in paragraph coordinates for
    /// `byte_offset` within single-line `text` laid out in `style`.
    fn caret_x(
        &mut self,
        text: &str,
        style: TextStyle,
        byte_offset: usize,
    ) -> Result<Fx, TextError>;
}

impl<S: TextShaper + ?Sized> TextShaper for &mut S {
    fn shape_paragraph(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<Fx>,
    ) -> Result<Paragraph, TextError> {
        (**self).shape_paragraph(text, style, max_width)
    }

    fn caret_x(
        &mut self,
        text: &str,
        style: TextStyle,
        byte_offset: usize,
    ) -> Result<Fx, TextError> {
        (**self).caret_x(text, style, byte_offset)
    }
}

impl TextShaper for FontSet {
    fn shape_paragraph(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<Fx>,
    ) -> Result<Paragraph, TextError> {
        self.layout(text, style, max_width)
    }

    fn caret_x(
        &mut self,
        text: &str,
        style: TextStyle,
        byte_offset: usize,
    ) -> Result<Fx, TextError> {
        FontSet::caret_x(self, text, style, byte_offset)
    }
}
