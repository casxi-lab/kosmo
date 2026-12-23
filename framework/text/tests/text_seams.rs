//! Integration tests for replaceable text storage, grapheme segmentation, and
//! shaping/line-breaking seams in `kosmo-text`.

use std::borrow::Cow;
use std::ops::Range;

use kosmo_render::{Glyph, GlyphId};
use kosmo_text::{
    FontSet, GraphemeSegmenter, IcuGraphemeSegmenter, Line, MATH_BYTES, MONO_BYTES, Paragraph,
    SANS, SANS_BYTES, StringBuffer, TextBuffer, TextBufferError, TextError, TextShaper, TextStyle,
};
use kosmo_types::{Fx, Point};

/// Non-contiguous chunked buffer proving callers can operate purely through
/// the `TextBuffer` trait without relying on contiguous storage.
#[derive(Clone, Debug, Default)]
struct ChunkedBuffer {
    chunks: Vec<String>,
    max_chunk_bytes: usize,
}

impl ChunkedBuffer {
    fn new(max_chunk_bytes: usize) -> Self {
        Self {
            chunks: Vec::new(),
            max_chunk_bytes: max_chunk_bytes.max(4),
        }
    }

    fn push_chunked(&mut self, mut slice: &str) {
        while !slice.is_empty() {
            if slice.len() <= self.max_chunk_bytes {
                self.chunks.push(slice.to_owned());
                break;
            }
            let mut split = self.max_chunk_bytes;
            while split > 0 && !slice.is_char_boundary(split) {
                split -= 1;
            }
            if split == 0 {
                // Single UTF-8 scalar larger than `max_chunk_bytes`.
                split = slice.chars().next().map_or(slice.len(), char::len_utf8);
            }
            self.chunks.push(slice[..split].to_owned());
            slice = &slice[split..];
        }
    }

    fn locate(&self, byte_offset: usize) -> Option<(usize, usize)> {
        let mut cursor = 0;
        for (idx, chunk) in self.chunks.iter().enumerate() {
            let end = cursor + chunk.len();
            if byte_offset < end {
                return Some((idx, byte_offset - cursor));
            }
            cursor = end;
        }
        if byte_offset == cursor {
            Some((self.chunks.len(), 0))
        } else {
            None
        }
    }
}

impl TextBuffer for ChunkedBuffer {
    fn len(&self) -> usize {
        self.chunks.iter().map(String::len).sum()
    }

    fn text(&self) -> Cow<'_, str> {
        let mut out = String::with_capacity(self.len());
        for chunk in &self.chunks {
            out.push_str(chunk);
        }
        Cow::Owned(out)
    }

    fn is_char_boundary(&self, byte_offset: usize) -> bool {
        let Some((idx, local)) = self.locate(byte_offset) else {
            return false;
        };
        if idx == self.chunks.len() {
            local == 0
        } else {
            self.chunks[idx].is_char_boundary(local)
        }
    }

    fn slice(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        if !self.is_char_boundary(range.start) || !self.is_char_boundary(range.end) {
            return None;
        }
        let mut out = String::with_capacity(range.len());
        let mut cursor = 0;
        for chunk in &self.chunks {
            let chunk_start = cursor;
            let chunk_end = cursor + chunk.len();
            if chunk_end > range.start && chunk_start < range.end {
                let local_start = range.start.saturating_sub(chunk_start);
                let local_end = range.end.min(chunk_end) - chunk_start;
                out.push_str(&chunk[local_start..local_end]);
            }
            cursor = chunk_end;
        }
        Some(Cow::Owned(out))
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<(), TextBufferError> {
        if range.start > range.end || range.end > self.len() {
            return Err(TextBufferError::InvalidRange);
        }
        if !self.is_char_boundary(range.start) || !self.is_char_boundary(range.end) {
            return Err(TextBufferError::InvalidRange);
        }
        let prefix = self.slice(0..range.start).unwrap_or(Cow::Borrowed(""));
        let suffix = self
            .slice(range.end..self.len())
            .unwrap_or(Cow::Borrowed(""));
        let mut combined = String::with_capacity(prefix.len() + replacement.len() + suffix.len());
        combined.push_str(&prefix);
        combined.push_str(replacement);
        combined.push_str(&suffix);
        self.chunks.clear();
        self.push_chunked(&combined);
        Ok(())
    }

    fn set_text(&mut self, text: &str) {
        self.chunks.clear();
        self.push_chunked(text);
    }

    fn clear(&mut self) {
        self.chunks.clear();
    }
}

/// Code-point segmenter splitting at every Unicode scalar boundary rather than
/// extended grapheme clusters.
#[derive(Clone, Copy, Debug, Default)]
struct CodePointSegmenter;

impl GraphemeSegmenter for CodePointSegmenter {
    fn boundaries(&self, text: &str) -> Vec<usize> {
        let mut out: Vec<usize> = text.char_indices().map(|(idx, _)| idx).collect();
        out.push(text.len());
        out
    }
}

/// Fixed-advance shaper giving every scalar value an identical advance in 26.6
/// fixed-point units, breaking lines whenever the line advance would exceed
/// `max_width`.
#[derive(Clone, Debug)]
struct FixedAdvanceShaper {
    advance: Fx,
    line_height: Fx,
    recorded_widths: Vec<Option<Fx>>,
}

impl FixedAdvanceShaper {
    fn new(advance: Fx, line_height: Fx) -> Self {
        Self {
            advance,
            line_height,
            recorded_widths: Vec::new(),
        }
    }
}

impl TextShaper for FixedAdvanceShaper {
    fn shape_paragraph(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<Fx>,
    ) -> Result<Paragraph, TextError> {
        self.recorded_widths.push(max_width);
        let mut lines = Vec::new();
        let mut line_start = 0usize;
        let mut line_x = Fx::ZERO;
        let mut glyphs = Vec::new();
        let mut max_line_width = Fx::ZERO;
        let mut line_index = 0i32;

        let baseline_for =
            |idx: i32| Fx::from_units(self.line_height.units().saturating_mul(idx + 1));

        for (byte_idx, ch) in text.char_indices() {
            if let Some(limit) = max_width
                && !glyphs.is_empty()
                && line_x.units() + self.advance.units() > limit.units()
            {
                max_line_width = max_line_width.max(line_x);
                lines.push(Line::new(
                    line_start..byte_idx,
                    baseline_for(line_index),
                    core::mem::take(&mut glyphs),
                ));
                line_start = byte_idx;
                line_x = Fx::ZERO;
                line_index += 1;
            }
            glyphs.push(Glyph {
                id: GlyphId::new(ch as u32),
                origin: Point::new(line_x, baseline_for(line_index)),
            });
            line_x = Fx::from_units(line_x.units() + self.advance.units());
        }

        max_line_width = max_line_width.max(line_x);
        lines.push(Line::new(
            line_start..text.len(),
            baseline_for(line_index),
            glyphs,
        ));
        let total_height = Fx::from_units(self.line_height.units() * (lines.len() as i32));
        Ok(Paragraph::new(style, max_line_width, total_height, lines))
    }

    fn caret_x(
        &mut self,
        text: &str,
        _style: TextStyle,
        byte_offset: usize,
    ) -> Result<Fx, TextError> {
        let mut clamped = byte_offset.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let count = text[..clamped].chars().count() as i32;
        Ok(Fx::from_units(self.advance.units().saturating_mul(count)))
    }
}

fn exercise_buffer_through_trait<B: TextBuffer>(buf: &mut B) -> Vec<String> {
    let mut trace = Vec::new();
    assert!(buf.is_empty());
    assert_eq!(buf.len(), 0);
    assert_eq!(buf.text().as_ref(), "");

    assert_eq!(buf.replace_range(0..0, "hello"), Ok(()));
    trace.push(buf.text().into_owned());

    assert_eq!(
        buf.replace_range(
            5..5,
            " e\u{0301} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        ),
        Ok(())
    );
    trace.push(buf.text().into_owned());

    // Middle byte of the 2-byte combining acute mark U+0301 is not a char boundary.
    let combining_mid = "hello e".len() + 1;
    assert!(!buf.is_char_boundary(combining_mid));
    assert_eq!(
        buf.replace_range(combining_mid..combining_mid, "x"),
        Err(TextBufferError::InvalidRange)
    );
    assert_eq!(buf.slice(combining_mid..buf.len()), None);
    let inverted = Range { start: 3, end: 1 };
    assert_eq!(
        buf.replace_range(inverted, "x"),
        Err(TextBufferError::InvalidRange)
    );
    assert_eq!(
        buf.replace_range(0..buf.len() + 1, "x"),
        Err(TextBufferError::InvalidRange)
    );
    trace.push(buf.text().into_owned());

    let replace_start = "hello ".len();
    let replace_end = "hello e\u{0301}".len();
    assert_eq!(
        buf.slice(replace_start..replace_end).as_deref(),
        Some("e\u{0301}")
    );
    assert_eq!(
        buf.replace_range(replace_start..replace_end, "\u{1F1E9}\u{1F1EA}"),
        Ok(())
    );
    trace.push(buf.text().into_owned());

    buf.set_text("a\t\u{221A}x");
    trace.push(buf.text().into_owned());

    buf.clear();
    assert!(buf.is_empty());
    trace.push(buf.text().into_owned());
    trace
}

#[test]
fn chunked_and_string_buffers_match_through_text_buffer_trait() {
    let mut string_buf = StringBuffer::new();
    let mut chunked_buf = ChunkedBuffer::new(4);

    let trace_string = exercise_buffer_through_trait(&mut string_buf);
    let trace_chunked = exercise_buffer_through_trait(&mut chunked_buf);

    assert_eq!(trace_string, trace_chunked);

    // Verify chunked buffer genuinely splits into multiple chunks.
    chunked_buf.set_text("abcdefghijkl");
    assert!(chunked_buf.chunks.len() >= 3);
    assert_eq!(chunked_buf.text().as_ref(), "abcdefghijkl");
    assert_eq!(chunked_buf.slice(2..10).as_deref(), Some("cdefghij"));
}

#[test]
fn injected_code_point_segmenter_changes_caret_steps_and_default_restores_uax29() {
    let combining = "e\u{0301}";
    let zwj_family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let rainbow_flag = "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}";
    let flags_odd = "\u{1F1E9}\u{1F1EA}\u{1F1EF}";

    // Default ICU4X extended grapheme cluster segmenter.
    let icu = IcuGraphemeSegmenter::new();
    assert_eq!(icu.boundaries(combining), vec![0, combining.len()]);
    assert_eq!(icu.grapheme_count(combining), 1);
    assert_eq!(icu.next_boundary(combining, 0), combining.len());
    assert_eq!(icu.prev_boundary(combining, combining.len()), 0);

    assert_eq!(icu.boundaries(zwj_family), vec![0, zwj_family.len()]);
    assert_eq!(icu.grapheme_count(zwj_family), 1);

    assert_eq!(icu.boundaries(rainbow_flag), vec![0, rainbow_flag.len()]);
    assert_eq!(icu.grapheme_count(rainbow_flag), 1);

    // Odd-length regional-indicator run pairs left to right: [DE][J].
    assert_eq!(icu.boundaries(flags_odd), vec![0, 8, 12]);
    assert_eq!(icu.grapheme_count(flags_odd), 2);

    // Injected code-point segmenter splits every scalar value instead.
    let cp = CodePointSegmenter;
    assert_eq!(cp.boundaries(combining), vec![0, 1, 3]);
    assert_eq!(cp.grapheme_count(combining), 2);
    assert_eq!(cp.next_boundary(combining, 0), 1);
    assert_eq!(cp.next_boundary(combining, 1), 3);

    assert_eq!(cp.grapheme_count(zwj_family), 5);
    assert_eq!(cp.boundaries(flags_odd), vec![0, 4, 8, 12]);

    // Constructing a fresh default restores UAX 29 with no global state.
    let restored = IcuGraphemeSegmenter::new();
    assert_eq!(restored.boundaries(combining), vec![0, combining.len()]);
    assert_eq!(restored.grapheme_count(zwj_family), 1);
}

#[test]
fn injected_fixed_advance_and_line_breaking_shaper_vs_default_font_set() {
    let style = TextStyle::new(SANS, Fx::from_units(16 * 64)).unwrap();
    let sample = "abcdefghij";

    let mut default_shaper = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let default_para = default_shaper.shape_paragraph(sample, style, None).unwrap();
    assert_eq!(default_para.lines().len(), 1);
    assert_eq!(default_para.lines()[0].text(), 0..sample.len());

    // Default caret x starts at 0 and advances monotonically across characters.
    let mut prev_x = Fx::ZERO;
    assert_eq!(default_shaper.caret_x(sample, style, 0).unwrap(), Fx::ZERO);
    for idx in 1..=sample.len() {
        let x = default_shaper.caret_x(sample, style, idx).unwrap();
        assert!(x > prev_x, "caret x should advance at byte {idx}");
        prev_x = x;
    }
    // Non-char-boundary offset in multi-byte text snaps backward without panic.
    let multi = "a\u{00E9}b";
    let x_after_a = default_shaper.caret_x(multi, style, 1).unwrap();
    let x_mid_e = default_shaper.caret_x(multi, style, 2).unwrap();
    assert_eq!(x_mid_e, x_after_a);

    // Trailing space advances caret x past the space.
    let with_space = "a ";
    let x_before_space = default_shaper.caret_x(with_space, style, 1).unwrap();
    let x_after_space = default_shaper.caret_x(with_space, style, 2).unwrap();
    assert!(x_after_space > x_before_space);

    // Inject mock fixed-advance shaper (10 px = 640 Fx units per scalar).
    let step = Fx::from_units(10 * 64);
    let line_h = Fx::from_units(20 * 64);
    let mut mock = FixedAdvanceShaper::new(step, line_h);

    // Single-line call passes max_width = None -> 1 unwrapped line.
    let single = mock.shape_paragraph(sample, style, None).unwrap();
    assert_eq!(single.lines().len(), 1);
    assert_eq!(single.lines()[0].text(), 0..10);
    assert_eq!(single.width(), Fx::from_units(100 * 64));

    // Caret x matches fixed-advance prediction exactly and differs from proportional Fira Sans.
    for idx in 0..=sample.len() {
        assert_eq!(
            mock.caret_x(sample, style, idx).unwrap(),
            Fx::from_units((idx as i32) * step.units())
        );
    }
    assert_ne!(
        mock.caret_x(sample, style, 5).unwrap(),
        default_shaper.caret_x(sample, style, 5).unwrap()
    );

    // Line-breaking call with Some(30 px) breaks 10 chars into 3+3+3+1 ranges.
    let wrapped = mock
        .shape_paragraph(sample, style, Some(Fx::from_units(30 * 64)))
        .unwrap();
    let ranges: Vec<Range<usize>> = wrapped.lines().iter().map(Line::text).collect();
    assert_eq!(ranges, vec![0..3, 3..6, 6..9, 9..10]);
    assert_eq!(wrapped.width(), Fx::from_units(30 * 64));
    assert_eq!(wrapped.height(), Fx::from_units(80 * 64));
    assert_eq!(
        mock.recorded_widths,
        vec![None, Some(Fx::from_units(30 * 64))]
    );

    // Fresh FontSet restores default parley shaping with no global state.
    let mut restored = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let restored_para = restored.shape_paragraph(sample, style, None).unwrap();
    assert_eq!(restored_para, default_para);

    // Additional default FontSet::caret_x edge cases: empty string, combining
    // cluster snap to shaping-cluster start, emoji monotonic advances, ligature
    // ("office") monotonic advances, and end-of-line.
    assert_eq!(default_shaper.caret_x("", style, 0).unwrap(), Fx::ZERO);
    assert_eq!(default_shaper.caret_x("", style, 99).unwrap(), Fx::ZERO);

    let combining = "e\u{0301}x";
    assert_eq!(
        default_shaper.caret_x(combining, style, 1).unwrap(),
        Fx::ZERO
    );
    assert_eq!(
        default_shaper.caret_x(combining, style, 2).unwrap(),
        Fx::ZERO
    );
    let comb_after = default_shaper.caret_x(combining, style, 3).unwrap();
    let comb_end = default_shaper
        .caret_x(combining, style, combining.len())
        .unwrap();
    assert!(comb_after > Fx::ZERO);
    assert!(comb_end > comb_after);
    assert_eq!(
        default_shaper.caret_x(combining, style, 999).unwrap(),
        comb_end
    );

    let emoji = "a\u{1F600}b";
    let ex0 = default_shaper.caret_x(emoji, style, 0).unwrap();
    let ex1 = default_shaper.caret_x(emoji, style, 1).unwrap();
    let ex5 = default_shaper.caret_x(emoji, style, 5).unwrap();
    let ex6 = default_shaper.caret_x(emoji, style, 6).unwrap();
    assert!(ex0 < ex1 && ex1 < ex5 && ex5 < ex6);

    let ligature = "office";
    let mut lig_prev = default_shaper.caret_x(ligature, style, 0).unwrap();
    for idx in 1..=ligature.len() {
        let x = default_shaper.caret_x(ligature, style, idx).unwrap();
        assert!(x >= lig_prev, "ligature caret_x regressed at byte {idx}");
        lig_prev = x;
    }
    assert!(lig_prev > Fx::ZERO);
}

#[test]
fn icu_segmenter_matches_direct_icu_oracle_and_snaps_out_of_range_and_mid_codepoint() {
    let items: &[&str] = &[
        "0",
        "1",
        "9",
        "+",
        "-",
        "*",
        "/",
        "x",
        "y",
        "=",
        "(",
        ")",
        "\u{221A}",
        "\u{03C0}",
        "\u{2264}",
        "\u{00B2}",
        "\u{00E9}",
        "\u{00DF}",
        "\u{4E2D}",
        "\u{6587}",
        "\u{1F600}",
        "\u{1D465}",
        "e\u{0301}",
        "a\u{0308}\u{0323}",
        "\u{0301}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
        "\u{1F1E9}\u{1F1EA}",
        "\u{1F1EF}\u{1F1F5}",
        "\u{1F1E9}",
        "\u{0009}",
    ];

    let seam = IcuGraphemeSegmenter::new();
    let direct = icu_segmenter::GraphemeClusterSegmenter::new();

    // Empty string.
    assert_eq!(
        seam.boundaries(""),
        direct.segment_str("").collect::<Vec<_>>()
    );

    // Every individual corpus item.
    for &item in items {
        let expected: Vec<usize> = direct.segment_str(item).collect();
        assert_eq!(seam.boundaries(item), expected, "mismatch on {item:?}");
    }

    // All ordered pairs of corpus items.
    for &a in items {
        for &b in items {
            let mut s = String::with_capacity(a.len() + b.len());
            s.push_str(a);
            s.push_str(b);
            let expected: Vec<usize> = direct.segment_str(&s).collect();
            assert_eq!(seam.boundaries(&s), expected, "mismatch on pair {s:?}");
        }
    }

    // Representative triples spanning combining, ZWJ, flags, math, CJK, and tab.
    let triple_subset = [
        "e",
        "\u{0301}",
        "e\u{0301}",
        "\u{1F1E9}",
        "\u{1F1EA}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "\u{1F600}",
        "\u{4E2D}",
        "\u{0009}",
    ];
    for &a in &triple_subset {
        for &b in &triple_subset {
            for &c in &triple_subset {
                let mut s = String::with_capacity(a.len() + b.len() + c.len());
                s.push_str(a);
                s.push_str(b);
                s.push_str(c);
                let expected: Vec<usize> = direct.segment_str(&s).collect();
                assert_eq!(seam.boundaries(&s), expected, "mismatch on triple {s:?}");
            }
        }
    }

    // Direct out-of-range and mid-code-point edge cases on floor/prev/next.
    let s = "e\u{0301}"; // 3 bytes, single cluster [0, 3].
    assert_eq!(seam.floor_boundary(s, 100), 3);
    assert_eq!(seam.floor_boundary(s, 2), 0);
    assert_eq!(seam.prev_boundary(s, 0), 0);
    assert_eq!(seam.prev_boundary(s, 2), 0);
    assert_eq!(seam.prev_boundary(s, 100), 0);
    assert_eq!(seam.next_boundary(s, 0), 3);
    assert_eq!(seam.next_boundary(s, 2), 3);
    assert_eq!(seam.next_boundary(s, 100), 3);
}
