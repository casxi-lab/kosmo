//! Seeded random edit sequence tests, grapheme boundary invariants,
//! byte/grapheme index round-trip checks, replaceable buffer/segmenter seam
//! checks, and local undo/redo contract tests for `kosmo_ui::TextModel`.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::ops::Range;

use kosmo_text::{
    GraphemeSegmenter, IcuGraphemeSegmenter, StringBuffer, TextBuffer, TextBufferError,
};
use kosmo_types::MonoTime;
use kosmo_ui::{
    DEFAULT_UNDO_DEPTH, TextModel, TextSelection, UNDO_GROUP_WINDOW_NS, UndoOutcome,
    is_line_break_char,
};

const SEED_ASCII_MATH: u64 = 0xC020_0001;
const SEED_LATIN_THREE_BYTE: u64 = 0xC020_0002;
const SEED_EMOJI_MATH: u64 = 0xC020_0003;
const SEED_COMBINING: u64 = 0xC020_0004;
const SEED_ZWJ: u64 = 0xC020_0005;
const SEED_FLAGS: u64 = 0xC020_0006;
const SEED_MIXED_SELECTION: u64 = 0xC020_0007;
const SEED_SINGLE_LINE: u64 = 0xC020_0008;

const STEPS_STANDARD: usize = 1024;
const STEPS_MIXED: usize = 2048;

const STEP_TICK_NS: u64 = 100_000_000;
const GAP_TICK_NS: u64 = 600_000_000;

const CORPUS_ASCII_MATH: &[&str] = &[
    "0",
    "1",
    "2",
    "3",
    "9",
    "+",
    "-",
    "*",
    "/",
    "=",
    "(",
    ")",
    " ",
    "\u{221A}",
    "\u{03C0}",
    "\u{2264}",
    "\u{00B2}",
    "12",
    "\u{221A}2",
];

const CORPUS_LATIN_THREE_BYTE: &[&str] = &[
    "\u{00E9}",
    "\u{00DF}",
    "\u{4E2D}",
    "\u{6587}",
    "a",
    "z",
    "\u{00E9}\u{00DF}",
    "\u{4E2D}\u{6587}",
];

const CORPUS_EMOJI_MATH: &[&str] = &[
    "\u{1F600}",
    "\u{1D465}",
    "x",
    "y",
    "0",
    "+",
    "\u{1F600}x",
    "2\u{1D465}",
];

const CORPUS_COMBINING: &[&str] = &[
    "e\u{0301}",
    "a\u{0308}\u{0323}",
    "e",
    "a",
    "\u{0301}",
    "\u{0308}\u{0323}",
    "x",
    "e\u{0301}a\u{0308}\u{0323}",
];

const CORPUS_ZWJ: &[&str] = &[
    "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
    "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
    "\u{1F468}",
    "\u{200D}\u{1F469}",
    "a",
    " ",
];

const CORPUS_FLAGS: &[&str] = &[
    "\u{1F1E9}\u{1F1EA}",
    "\u{1F1EF}\u{1F1F5}",
    "\u{1F1E9}",
    "\u{1F1EA}",
    "\u{1F1EF}",
    "\u{1F1F5}",
    "\u{1F1E9}\u{1F1EA}\u{1F1EF}",
    "x",
];

const CORPUS_MIXED: &[&str] = &[
    "0",
    "+",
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
    "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
    "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
    "\u{1F1E9}\u{1F1EA}",
    "\u{1F1EF}\u{1F1F5}",
    "\u{1F1E9}",
];

const CORPUS_SINGLE_LINE: &[&str] = &[
    "a\u{000A}b",
    "c\u{000B}d",
    "e\u{000C}f",
    "g\u{000D}h",
    "i\u{0085}j",
    "k\u{2028}l",
    "m\u{2029}n",
    "p\u{0009}q",
    "\u{0009}",
    "\u{000A}",
    "\u{000D}\u{000A}",
    "\u{000B}\u{000C}\u{0085}\u{2028}\u{2029}",
    "e\u{0301}\u{000A}a\u{0308}\u{0323}",
    "\u{0009}e\u{0301}\u{2028}",
    "x",
    "e\u{0301}",
];

/// Deterministic SplitMix64 PRNG for seeded random edit sequences.
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next() % (bound as u64)) as usize
        }
    }
}

/// Non-contiguous chunked buffer implementing `TextBuffer` for seam equivalence
/// tests against `StringBuffer`.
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
            let start = cursor;
            let end = cursor + chunk.len();
            if end > range.start && start < range.end {
                let local_start = range.start.saturating_sub(start);
                let local_end = range.end.min(end) - start;
                out.push_str(&chunk[local_start..local_end]);
            }
            cursor = end;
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

/// Code-point segmenter splitting on every Unicode scalar boundary.
#[derive(Clone, Copy, Debug, Default)]
struct CodePointSegmenter;

impl GraphemeSegmenter for CodePointSegmenter {
    fn boundaries(&self, text: &str) -> Vec<usize> {
        let mut out: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        out.push(text.len());
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefKind {
    InsertChar,
    DeleteBackward,
    DeleteForward,
    Atomic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RefSnapshot {
    text: String,
    anchor: usize,
    focus: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RefEntry {
    before: RefSnapshot,
    after: RefSnapshot,
    kind: RefKind,
    time_ns: u64,
}

/// Independent reference model using plain `String`, ICU4X grapheme boundaries,
/// and a snapshot undo/redo history following the 500 ms group window and
/// 100-entry capacity contract.
struct ReferenceModel {
    text: String,
    anchor: usize,
    focus: usize,
    undo: VecDeque<RefEntry>,
    redo: Vec<RefEntry>,
    group_open: bool,
}

impl ReferenceModel {
    fn new() -> Self {
        Self {
            text: String::new(),
            anchor: 0,
            focus: 0,
            undo: VecDeque::new(),
            redo: Vec::new(),
            group_open: false,
        }
    }

    fn strip_line_breaks(s: &str) -> String {
        s.chars()
            .filter(|&ch| {
                !matches!(
                    ch,
                    '\u{000A}'
                        | '\u{000B}'
                        | '\u{000C}'
                        | '\u{000D}'
                        | '\u{0085}'
                        | '\u{2028}'
                        | '\u{2029}'
                )
            })
            .collect()
    }

    fn boundaries(text: &str) -> Vec<usize> {
        IcuGraphemeSegmenter::new().boundaries(text)
    }

    fn floor_boundary(text: &str, offset: usize) -> usize {
        let clamped = offset.min(text.len());
        let bounds = Self::boundaries(text);
        match bounds.binary_search(&clamped) {
            Ok(i) => bounds[i],
            Err(ins) => ins.checked_sub(1).map_or(0, |i| bounds[i]),
        }
    }

    fn prev_boundary(text: &str, offset: usize) -> usize {
        let clamped = offset.min(text.len());
        let bounds = Self::boundaries(text);
        let pos = match bounds.binary_search(&clamped) {
            Ok(i) | Err(i) => i,
        };
        pos.checked_sub(1).map_or(0, |i| bounds[i])
    }

    fn next_boundary(text: &str, offset: usize) -> usize {
        if offset >= text.len() {
            return text.len();
        }
        let bounds = Self::boundaries(text);
        let pos = match bounds.binary_search(&offset) {
            Ok(i) => i + 1,
            Err(i) => i,
        };
        bounds.get(pos).copied().unwrap_or(text.len())
    }

    fn snapshot(&self) -> RefSnapshot {
        RefSnapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            focus: self.focus,
        }
    }

    fn record(&mut self, before: RefSnapshot, after: RefSnapshot, kind: RefKind, time_ns: u64) {
        self.redo.clear();
        if self.group_open
            && kind != RefKind::Atomic
            && let Some(last) = self.undo.back_mut()
            && last.kind == kind
            && time_ns
                .checked_sub(last.time_ns)
                .is_some_and(|dt| dt <= UNDO_GROUP_WINDOW_NS)
        {
            last.after = after;
            last.time_ns = time_ns;
            return;
        }
        if self.undo.len() >= DEFAULT_UNDO_DEPTH {
            let _ = self.undo.pop_front();
        }
        self.undo.push_back(RefEntry {
            before,
            after,
            kind,
            time_ns,
        });
        self.group_open = kind != RefKind::Atomic;
    }

    fn insert(&mut self, s: &str, time_ns: u64) {
        let filtered = Self::strip_line_breaks(s);
        if filtered.is_empty() {
            return;
        }
        let before = self.snapshot();
        let had_selection = self.anchor != self.focus;
        let start = self.anchor.min(self.focus);
        let end = self.anchor.max(self.focus);
        self.text.replace_range(start..end, &filtered);
        let raw = start + filtered.len();
        let seg = IcuGraphemeSegmenter::new();
        let caret = if seg.is_boundary(&self.text, raw) {
            raw
        } else {
            seg.next_boundary(&self.text, raw)
        };
        self.anchor = caret;
        self.focus = caret;
        let after = self.snapshot();
        if before.text == after.text {
            self.group_open = false;
            return;
        }
        let grapheme_count = Self::boundaries(&filtered).len().saturating_sub(1);
        let kind = if !had_selection && grapheme_count == 1 {
            RefKind::InsertChar
        } else {
            RefKind::Atomic
        };
        self.record(before, after, kind, time_ns);
    }

    fn replace_selection(&mut self, s: &str, time_ns: u64) {
        let filtered = Self::strip_line_breaks(s);
        let start = self.anchor.min(self.focus);
        let end = self.anchor.max(self.focus);
        if start == end && filtered.is_empty() {
            self.group_open = false;
            return;
        }
        let before = self.snapshot();
        self.text.replace_range(start..end, &filtered);
        let raw = start + filtered.len();
        let seg = IcuGraphemeSegmenter::new();
        let caret = if seg.is_boundary(&self.text, raw) {
            raw
        } else {
            seg.next_boundary(&self.text, raw)
        };
        self.anchor = caret;
        self.focus = caret;
        let after = self.snapshot();
        if before.text == after.text {
            self.group_open = false;
            return;
        }
        self.record(before, after, RefKind::Atomic, time_ns);
    }

    fn delete_backward(&mut self, time_ns: u64) {
        if self.anchor != self.focus {
            let before = self.snapshot();
            let start = self.anchor.min(self.focus);
            let end = self.anchor.max(self.focus);
            self.text.replace_range(start..end, "");
            let caret = Self::floor_boundary(&self.text, start);
            self.anchor = caret;
            self.focus = caret;
            let after = self.snapshot();
            self.record(before, after, RefKind::Atomic, time_ns);
            return;
        }
        if self.focus == 0 {
            return;
        }
        let prev = Self::prev_boundary(&self.text, self.focus);
        if prev == self.focus {
            return;
        }
        let before = self.snapshot();
        self.text.replace_range(prev..self.focus, "");
        let caret = Self::floor_boundary(&self.text, prev);
        self.anchor = caret;
        self.focus = caret;
        let after = self.snapshot();
        self.record(before, after, RefKind::DeleteBackward, time_ns);
    }

    fn delete_forward(&mut self, time_ns: u64) {
        if self.anchor != self.focus {
            let before = self.snapshot();
            let start = self.anchor.min(self.focus);
            let end = self.anchor.max(self.focus);
            self.text.replace_range(start..end, "");
            let caret = Self::floor_boundary(&self.text, start);
            self.anchor = caret;
            self.focus = caret;
            let after = self.snapshot();
            self.record(before, after, RefKind::Atomic, time_ns);
            return;
        }
        if self.focus >= self.text.len() {
            return;
        }
        let next = Self::next_boundary(&self.text, self.focus);
        if next == self.focus {
            return;
        }
        let before = self.snapshot();
        self.text.replace_range(self.focus..next, "");
        let caret = Self::floor_boundary(&self.text, self.focus);
        self.anchor = caret;
        self.focus = caret;
        let after = self.snapshot();
        self.record(before, after, RefKind::DeleteForward, time_ns);
    }

    fn move_left(&mut self) {
        self.group_open = false;
        if self.anchor != self.focus {
            let start = self.anchor.min(self.focus);
            self.anchor = start;
            self.focus = start;
        } else {
            let prev = Self::prev_boundary(&self.text, self.focus);
            self.anchor = prev;
            self.focus = prev;
        }
    }

    fn move_right(&mut self) {
        self.group_open = false;
        if self.anchor != self.focus {
            let end = self.anchor.max(self.focus);
            self.anchor = end;
            self.focus = end;
        } else {
            let next = Self::next_boundary(&self.text, self.focus);
            self.anchor = next;
            self.focus = next;
        }
    }

    fn move_home(&mut self) {
        self.group_open = false;
        self.anchor = 0;
        self.focus = 0;
    }

    fn move_end(&mut self) {
        self.group_open = false;
        let end = self.text.len();
        self.anchor = end;
        self.focus = end;
    }

    fn extend_selection_left(&mut self) {
        self.group_open = false;
        self.focus = Self::prev_boundary(&self.text, self.focus);
    }

    fn extend_selection_right(&mut self) {
        self.group_open = false;
        self.focus = Self::next_boundary(&self.text, self.focus);
    }

    fn close_group(&mut self) {
        self.group_open = false;
    }

    fn undo(&mut self) {
        self.group_open = false;
        if let Some(entry) = self.undo.pop_back() {
            self.text.clone_from(&entry.before.text);
            self.anchor = entry.before.anchor;
            self.focus = entry.before.focus;
            self.redo.push(entry);
        }
    }

    fn redo(&mut self) {
        self.group_open = false;
        if let Some(entry) = self.redo.pop() {
            self.text.clone_from(&entry.after.text);
            self.anchor = entry.after.anchor;
            self.focus = entry.after.focus;
            if self.undo.len() >= DEFAULT_UNDO_DEPTH {
                let _ = self.undo.pop_front();
            }
            self.undo.push_back(entry);
        }
    }
}

#[derive(Clone, Copy)]
enum OpMix {
    Standard,
    SelectionHeavy,
}

#[derive(Clone, Copy, Debug)]
enum EditOp {
    Insert,
    DeleteBackward,
    DeleteForward,
    MoveLeft,
    MoveRight,
    Home,
    End,
    ExtendSelectionLeft,
    ExtendSelectionRight,
    ReplaceSelection,
    CloseGroup,
    Undo,
    Redo,
}

fn draw_op(rng: &mut SplitMix64, mix: OpMix) -> EditOp {
    const STANDARD: &[EditOp] = &[
        EditOp::Insert,
        EditOp::Insert,
        EditOp::Insert,
        EditOp::DeleteBackward,
        EditOp::DeleteForward,
        EditOp::MoveLeft,
        EditOp::MoveRight,
        EditOp::Home,
        EditOp::End,
        EditOp::ExtendSelectionLeft,
        EditOp::ExtendSelectionRight,
        EditOp::ReplaceSelection,
        EditOp::CloseGroup,
        EditOp::Undo,
        EditOp::Redo,
    ];
    const SELECTION_HEAVY: &[EditOp] = &[
        EditOp::Insert,
        EditOp::Insert,
        EditOp::Insert,
        EditOp::DeleteBackward,
        EditOp::DeleteForward,
        EditOp::MoveLeft,
        EditOp::MoveRight,
        EditOp::Home,
        EditOp::End,
        EditOp::ExtendSelectionLeft,
        EditOp::ExtendSelectionLeft,
        EditOp::ExtendSelectionRight,
        EditOp::ExtendSelectionRight,
        EditOp::ReplaceSelection,
        EditOp::ReplaceSelection,
        EditOp::CloseGroup,
        EditOp::Undo,
        EditOp::Redo,
    ];
    let table = match mix {
        OpMix::Standard => STANDARD,
        OpMix::SelectionHeavy => SELECTION_HEAVY,
    };
    table[rng.below(table.len())]
}

fn run_random_sequence<B: TextBuffer>(
    seed: u64,
    steps: usize,
    corpus: &[&str],
    mix: OpMix,
    mut model: TextModel<B, IcuGraphemeSegmenter>,
    check_no_line_breaks: bool,
) -> String {
    let mut rng = SplitMix64::new(seed);
    let mut reference = ReferenceModel::new();
    let mut now_ns: u64 = 0;
    let mut log = String::with_capacity(steps * 48);

    for step in 0..steps {
        now_ns += STEP_TICK_NS;
        if rng.below(8) == 0 {
            now_ns += GAP_TICK_NS;
        }
        let time = MonoTime::from_nanos(now_ns);
        let op = draw_op(&mut rng, mix);

        match op {
            EditOp::Insert => {
                let sample = corpus[rng.below(corpus.len())];
                model.insert(sample, time);
                reference.insert(sample, now_ns);
            }
            EditOp::DeleteBackward => {
                model.delete_backward(time);
                reference.delete_backward(now_ns);
            }
            EditOp::DeleteForward => {
                model.delete_forward(time);
                reference.delete_forward(now_ns);
            }
            EditOp::MoveLeft => {
                model.move_left();
                reference.move_left();
            }
            EditOp::MoveRight => {
                model.move_right();
                reference.move_right();
            }
            EditOp::Home => {
                model.move_home();
                reference.move_home();
            }
            EditOp::End => {
                model.move_end();
                reference.move_end();
            }
            EditOp::ExtendSelectionLeft => {
                model.extend_selection_left();
                reference.extend_selection_left();
            }
            EditOp::ExtendSelectionRight => {
                model.extend_selection_right();
                reference.extend_selection_right();
            }
            EditOp::ReplaceSelection => {
                let sample = corpus[rng.below(corpus.len())];
                model.replace_selection(sample, time);
                reference.replace_selection(sample, now_ns);
            }
            EditOp::CloseGroup => {
                model.close_group();
                reference.close_group();
            }
            EditOp::Undo => {
                let _ = model.undo();
                reference.undo();
            }
            EditOp::Redo => {
                let _ = model.redo();
                reference.redo();
            }
        }

        let text = model.text();
        let caret = model.caret();
        let anchor = model.anchor();
        let focus = model.focus();

        // Exact equivalence against the independent reference model.
        assert_eq!(
            text.as_ref(),
            reference.text.as_str(),
            "seed={seed:#x} step={step} op={op:?} text mismatch"
        );
        assert_eq!(
            caret, reference.focus,
            "seed={seed:#x} step={step} op={op:?} caret mismatch"
        );
        assert_eq!(
            anchor, reference.anchor,
            "seed={seed:#x} step={step} op={op:?} anchor mismatch"
        );
        assert_eq!(
            focus, reference.focus,
            "seed={seed:#x} step={step} op={op:?} focus mismatch"
        );
        assert_eq!(
            model.undo_len(),
            reference.undo.len(),
            "seed={seed:#x} step={step} op={op:?} undo_len mismatch"
        );
        assert_eq!(
            model.redo_len(),
            reference.redo.len(),
            "seed={seed:#x} step={step} op={op:?} redo_len mismatch"
        );

        // UTF-8 char boundary invariant on caret, anchor, and focus.
        assert!(
            text.is_char_boundary(caret),
            "seed={seed:#x} step={step} caret {caret} not on char boundary"
        );
        assert!(
            text.is_char_boundary(anchor),
            "seed={seed:#x} step={step} anchor {anchor} not on char boundary"
        );
        assert!(
            text.is_char_boundary(focus),
            "seed={seed:#x} step={step} focus {focus} not on char boundary"
        );

        // Extended grapheme cluster boundary invariant on caret, anchor, and focus.
        let bounds = IcuGraphemeSegmenter::new().boundaries(&text);
        assert!(
            bounds.binary_search(&caret).is_ok(),
            "seed={seed:#x} step={step} caret {caret} not in grapheme boundaries {bounds:?}"
        );
        assert!(
            bounds.binary_search(&anchor).is_ok(),
            "seed={seed:#x} step={step} anchor {anchor} not in grapheme boundaries {bounds:?}"
        );
        assert!(
            bounds.binary_search(&focus).is_ok(),
            "seed={seed:#x} step={step} focus {focus} not in grapheme boundaries {bounds:?}"
        );

        if check_no_line_breaks {
            assert!(
                !text.chars().any(is_line_break_char),
                "seed={seed:#x} step={step} stored forbidden line break in {text:?}"
            );
        }

        let _ = writeln!(
            log,
            "{step}:t={now_ns}:{op:?}:len={}:a={anchor}:f={focus}:u={}:r={}:text={:?}",
            text.len(),
            model.undo_len(),
            model.redo_len(),
            text.as_ref()
        );
    }

    log
}

fn assert_deterministic_random_sequence(
    seed: u64,
    steps: usize,
    corpus: &[&str],
    mix: OpMix,
    check_no_line_breaks: bool,
) -> String {
    let run1 = run_random_sequence(
        seed,
        steps,
        corpus,
        mix,
        TextModel::<StringBuffer, IcuGraphemeSegmenter>::new(),
        check_no_line_breaks,
    );
    let run2 = run_random_sequence(
        seed,
        steps,
        corpus,
        mix,
        TextModel::<StringBuffer, IcuGraphemeSegmenter>::new(),
        check_no_line_breaks,
    );
    assert_eq!(
        run1, run2,
        "seed={seed:#x} two runs produced divergent logs"
    );
    run1
}

#[test]
fn random_edits_ascii_and_math_symbols_match_reference() {
    assert_deterministic_random_sequence(
        SEED_ASCII_MATH,
        STEPS_STANDARD,
        CORPUS_ASCII_MATH,
        OpMix::Standard,
        false,
    );
}

#[test]
fn random_edits_two_and_three_byte_utf8_match_reference() {
    assert_deterministic_random_sequence(
        SEED_LATIN_THREE_BYTE,
        STEPS_STANDARD,
        CORPUS_LATIN_THREE_BYTE,
        OpMix::Standard,
        false,
    );
}

#[test]
fn random_edits_four_byte_emoji_and_math_match_reference() {
    assert_deterministic_random_sequence(
        SEED_EMOJI_MATH,
        STEPS_STANDARD,
        CORPUS_EMOJI_MATH,
        OpMix::Standard,
        false,
    );
}

#[test]
fn random_edits_combining_mark_clusters_match_reference() {
    assert_deterministic_random_sequence(
        SEED_COMBINING,
        STEPS_STANDARD,
        CORPUS_COMBINING,
        OpMix::Standard,
        false,
    );

    // Fixed check: each base + combining marks cluster is one caret step.
    let mut model: TextModel = TextModel::new();
    let t0 = MonoTime::from_nanos(0);
    model.insert("e\u{0301}", t0);
    model.insert("a\u{0308}\u{0323}", MonoTime::from_nanos(STEP_TICK_NS));
    let first_len = "e\u{0301}".len();
    let total_len = model.len();
    assert_eq!(model.caret(), total_len);
    model.move_left();
    assert_eq!(model.caret(), first_len);
    model.move_left();
    assert_eq!(model.caret(), 0);
    model.move_right();
    assert_eq!(model.caret(), first_len);
    model.move_right();
    assert_eq!(model.caret(), total_len);
}

#[test]
fn random_edits_zwj_sequences_match_reference() {
    assert_deterministic_random_sequence(
        SEED_ZWJ,
        STEPS_STANDARD,
        CORPUS_ZWJ,
        OpMix::Standard,
        false,
    );

    // Fixed check: a ZWJ sequence is one caret step and one delete-backward.
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let rainbow = "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}";
    let mut model: TextModel = TextModel::new();
    model.insert(family, MonoTime::from_nanos(0));
    model.insert(rainbow, MonoTime::from_nanos(STEP_TICK_NS));
    assert_eq!(model.grapheme_count(), 2);
    model.move_left();
    assert_eq!(model.caret(), family.len());
    model.move_left();
    assert_eq!(model.caret(), 0);
    model.move_right();
    assert_eq!(model.caret(), family.len());
    model.move_end();
    assert!(model.delete_backward(MonoTime::from_nanos(2 * STEP_TICK_NS)));
    assert_eq!(model.text().as_ref(), family);
    assert!(model.delete_backward(MonoTime::from_nanos(3 * STEP_TICK_NS)));
    assert_eq!(model.text().as_ref(), "");
}

#[test]
fn random_edits_regional_indicator_flags_match_reference() {
    assert_deterministic_random_sequence(
        SEED_FLAGS,
        STEPS_STANDARD,
        CORPUS_FLAGS,
        OpMix::Standard,
        false,
    );

    // Fixed check: odd-length run pairs left-to-right (DE + J = 2 clusters).
    let odd_run = "\u{1F1E9}\u{1F1EA}\u{1F1EF}";
    let mut model: TextModel = TextModel::new();
    model.set_text(odd_run);
    assert_eq!(model.grapheme_boundaries(), vec![0, 8, 12]);
    assert_eq!(model.grapheme_count(), 2);
    model.move_home();
    model.move_right();
    assert_eq!(model.caret(), 8);
    model.move_right();
    assert_eq!(model.caret(), 12);
    model.move_left();
    assert_eq!(model.caret(), 8);
    model.move_left();
    assert_eq!(model.caret(), 0);
}

#[test]
fn random_edits_mixed_selection_heavy_match_reference_and_chunked_buffer() {
    let string_log = assert_deterministic_random_sequence(
        SEED_MIXED_SELECTION,
        STEPS_MIXED,
        CORPUS_MIXED,
        OpMix::SelectionHeavy,
        false,
    );
    let chunked_log = run_random_sequence(
        SEED_MIXED_SELECTION,
        STEPS_MIXED,
        CORPUS_MIXED,
        OpMix::SelectionHeavy,
        TextModel::with_parts(ChunkedBuffer::new(4), IcuGraphemeSegmenter::new()),
        false,
    );
    assert_eq!(
        string_log, chunked_log,
        "chunked buffer and StringBuffer produced different step logs"
    );
}

#[test]
fn random_edits_single_line_drops_line_breaks_and_keeps_tab() {
    assert_deterministic_random_sequence(
        SEED_SINGLE_LINE,
        STEPS_STANDARD,
        CORPUS_SINGLE_LINE,
        OpMix::Standard,
        true,
    );

    // Direct verification of every dropped break and retained horizontal tab.
    let mut model: TextModel = TextModel::new();
    let sample = "a\u{000A}b\u{000B}c\u{000C}d\u{000D}e\u{0085}f\u{2028}g\u{2029}h\u{0009}i";
    assert!(model.insert(sample, MonoTime::from_nanos(0)));
    assert_eq!(model.text().as_ref(), "abcdefgh\ti");
    assert!(!model.text().chars().any(is_line_break_char));

    // Inserting only forbidden line breaks is a no-op.
    let before_undo_len = model.undo_len();
    assert!(!model.insert(
        "\u{000A}\u{000D}\u{2028}\u{2029}",
        MonoTime::from_nanos(STEP_TICK_NS)
    ));
    assert_eq!(model.text().as_ref(), "abcdefgh\ti");
    assert_eq!(model.undo_len(), before_undo_len);
}

#[test]
fn grapheme_and_utf8_boundaries_snap_safely_and_round_trip() {
    let samples = [
        "",
        "abc",
        "\u{00E9}\u{00DF}\u{4E2D}\u{6587}\u{1F600}",
        "e\u{0301}a\u{0308}\u{0323}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{1F1E9}\u{1F1EA}",
    ];

    for sample in samples {
        let mut model: TextModel = TextModel::new();
        model.set_text(sample);
        let bounds = model.grapheme_boundaries();

        // Exact round-trip on every grapheme boundary.
        for (expected_idx, &byte_b) in bounds.iter().enumerate() {
            assert!(sample.is_char_boundary(byte_b));
            let g_idx = model.byte_to_grapheme(byte_b);
            assert_eq!(g_idx, expected_idx);
            assert_eq!(model.grapheme_to_byte(g_idx), byte_b);
        }

        // Non-boundary and out-of-range byte offsets snap to preceding boundary without panicking.
        for offset in 0..=(sample.len() + 8) {
            let g_idx = model.byte_to_grapheme(offset);
            let snapped_byte = model.grapheme_to_byte(g_idx);
            let expected_floor = bounds
                .iter()
                .copied()
                .take_while(|&b| b <= offset.min(sample.len()))
                .last()
                .unwrap_or(0);
            assert_eq!(snapped_byte, expected_floor);

            model.set_caret(offset);
            assert_eq!(model.caret(), expected_floor);
            assert!(sample.is_char_boundary(model.caret()));

            model.set_selection(offset, sample.len().saturating_sub(offset));
            assert!(sample.is_char_boundary(model.anchor()));
            assert!(sample.is_char_boundary(model.focus()));
            assert!(bounds.binary_search(&model.anchor()).is_ok());
            assert!(bounds.binary_search(&model.focus()).is_ok());
        }

        // Out-of-range grapheme indices clamp to text.len() without panicking.
        assert_eq!(model.grapheme_to_byte(bounds.len() + 10), sample.len());

        // Grapheme byte lengths sum to total UTF-8 byte length.
        let lengths = model.grapheme_byte_lengths();
        assert_eq!(lengths.len(), model.grapheme_count());
        assert_eq!(lengths.iter().sum::<usize>(), sample.len());
    }
}

#[test]
fn injected_code_point_segmenter_changes_model_caret_steps() {
    let text = "e\u{0301}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";

    let mut default_model: TextModel = TextModel::new();
    default_model.set_text(text);
    assert_eq!(default_model.grapheme_count(), 2);
    default_model.move_home();
    let mut default_stops = vec![default_model.caret()];
    while default_model.caret() < default_model.len() {
        default_model.move_right();
        default_stops.push(default_model.caret());
    }
    assert_eq!(default_stops, vec![0, 3, text.len()]);

    let mut cp_model = TextModel::with_parts(StringBuffer::new(), CodePointSegmenter);
    cp_model.set_text(text);
    assert_eq!(cp_model.grapheme_count(), 7);
    cp_model.move_home();
    let mut cp_stops = vec![cp_model.caret()];
    while cp_model.caret() < cp_model.len() {
        cp_model.move_right();
        cp_stops.push(cp_model.caret());
    }
    assert_eq!(cp_stops.len(), 8);

    // Constructing a fresh default model restores UAX 29 with no global state.
    let mut restored: TextModel = TextModel::new();
    restored.set_text(text);
    assert_eq!(restored.grapheme_count(), 2);
}

#[test]
fn local_undo_merges_typing_within_group_window_and_round_trips() {
    let mut model: TextModel = TextModel::new();
    model.insert("a", MonoTime::from_nanos(0));
    model.insert("b", MonoTime::from_nanos(STEP_TICK_NS));
    model.insert("c", MonoTime::from_nanos(2 * STEP_TICK_NS));

    assert_eq!(model.text().as_ref(), "abc");
    assert_eq!(model.caret(), 3);
    assert_eq!(model.selection(), TextSelection::collapsed(3));
    assert_eq!(model.undo_len(), 1);
    assert_eq!(model.redo_len(), 0);

    let snapshot_before_undo = (model.text().into_owned(), model.caret(), model.selection());

    assert_eq!(model.undo(), UndoOutcome::Applied);
    assert_eq!(model.text().as_ref(), "");
    assert_eq!(model.caret(), 0);
    assert_eq!(model.selection(), TextSelection::collapsed(0));
    assert_eq!(model.undo_len(), 0);
    assert_eq!(model.redo_len(), 1);
    assert_eq!(model.undo(), UndoOutcome::Empty);

    assert_eq!(model.redo(), UndoOutcome::Applied);
    assert_eq!(
        (model.text().into_owned(), model.caret(), model.selection()),
        snapshot_before_undo
    );
    assert_eq!(model.undo_len(), 1);
    assert_eq!(model.redo_len(), 0);
    assert_eq!(model.redo(), UndoOutcome::Empty);
}

#[test]
fn group_boundaries_depth_limit_and_redo_truncation_follow_undo_contract() {
    let mut model: TextModel = TextModel::new();
    let mut t = 0u64;
    let tick = |t: &mut u64| {
        let now = MonoTime::from_nanos(*t);
        *t += STEP_TICK_NS;
        now
    };

    // Group 1: typing within window.
    model.insert("a", tick(&mut t));
    assert_eq!(model.undo_len(), 1);

    // Boundary 1: caret move closes open group.
    model.move_home();
    assert!(!model.is_group_open());
    model.insert("e\u{0301}", tick(&mut t));
    assert_eq!(model.undo_len(), 2);

    // Boundary 2: selection change closes open group.
    model.extend_selection_left();
    assert!(!model.is_group_open());

    // Boundary 3: replace_selection is atomic and leaves group closed.
    model.replace_selection("b", tick(&mut t));
    assert_eq!(model.undo_len(), 3);
    assert!(!model.is_group_open());
    model.insert("c", tick(&mut t));
    assert_eq!(model.undo_len(), 4);

    // Boundary 4: focus_out closes open group.
    model.focus_out();
    assert!(!model.is_group_open());
    model.insert("d", tick(&mut t));
    assert_eq!(model.undo_len(), 5);

    // New edit after undo clears redo.
    assert_eq!(model.undo(), UndoOutcome::Applied);
    assert_eq!(model.redo_len(), 1);
    assert!(model.can_redo());
    model.insert("z", tick(&mut t));
    assert_eq!(model.redo_len(), 0);
    assert!(!model.can_redo());

    // Depth limit: 101 distinct groups retain DEFAULT_UNDO_DEPTH (100) and evict the oldest.
    let mut bounded: TextModel = TextModel::new();
    for i in 0..(DEFAULT_UNDO_DEPTH + 1) {
        bounded.close_group();
        let ch = if i % 2 == 0 { "a" } else { "e\u{0301}" };
        bounded.insert(ch, MonoTime::from_nanos((i as u64) * STEP_TICK_NS));
    }
    assert_eq!(bounded.undo_len(), DEFAULT_UNDO_DEPTH);

    let mut undone = 0usize;
    while bounded.undo() == UndoOutcome::Applied {
        undone += 1;
    }
    assert_eq!(undone, DEFAULT_UNDO_DEPTH);
    // The 1st edit ("a") was evicted, so unwinding stops at "a", not empty.
    assert_eq!(bounded.text().as_ref(), "a");
    assert_eq!(bounded.undo(), UndoOutcome::Empty);
}

#[test]
fn text_version_bumps_monotonically_only_on_content_mutation() {
    let mut model: TextModel = TextModel::new();
    let v0 = model.version();
    assert_eq!(v0.get(), 0);

    // Caret/selection moves and no-op edits never bump version.
    model.move_left();
    model.move_right();
    model.move_home();
    model.move_end();
    model.select_all();
    assert!(!model.insert("\n\r", MonoTime::from_nanos(0)));
    assert_eq!(model.version(), v0);

    // Content-mutating insert bumps version by 1.
    assert!(model.insert("ab", MonoTime::from_nanos(10)));
    let v1 = model.version();
    assert_eq!(v1.get(), 1);

    // Selection/caret moves still do not bump version.
    model.move_left();
    model.extend_selection_left();
    model.set_caret(0);
    model.set_selection(0, 2);
    assert_eq!(model.version(), v1);

    // Undo and redo that alter stored text bump version monotonically.
    assert_eq!(model.undo(), UndoOutcome::Applied);
    let v2 = model.version();
    assert!(v2 > v1);
    assert_eq!(model.redo(), UndoOutcome::Applied);
    let v3 = model.version();
    assert!(v3 > v2);

    // set_text with identical text does not bump; different text bumps.
    model.set_text("ab");
    assert_eq!(model.version(), v3);
    model.set_text("cd");
    assert!(model.version() > v3);
}

#[test]
fn insert_and_replace_selection_ceil_snap_on_fusing_clusters() {
    let t0 = MonoTime::from_nanos(0);
    let t1 = MonoTime::from_nanos(100_000_000);

    // 1. Typing 'e' then 'x' before combining acute produces "e\u{0301}x", not "xe\u{0301}".
    let mut m1: TextModel = TextModel::new();
    m1.set_text("\u{0301}");
    m1.move_home();
    assert!(m1.insert("e", t0));
    assert_eq!(m1.text().as_ref(), "e\u{0301}");
    assert_eq!(m1.caret(), 3);
    assert!(m1.insert("x", t1));
    assert_eq!(m1.text().as_ref(), "e\u{0301}x");
    assert_eq!(m1.caret(), 4);

    // 2. Typing regional indicators before '\u{1F1EA}' keeps typing order.
    let mut m2: TextModel = TextModel::new();
    m2.set_text("\u{1F1EA}");
    m2.move_home();
    assert!(m2.insert("\u{1F1E9}", t0));
    assert_eq!(m2.caret(), 8);
    assert!(m2.insert("\u{1F1EF}", t1));
    assert_eq!(m2.text().as_ref(), "\u{1F1E9}\u{1F1EA}\u{1F1EF}");
    assert_eq!(m2.caret(), 12);

    // 3. Inserting '\u{1F468}' before "\u{200D}\u{1F469}" fuses and places caret after cluster.
    let mut m3: TextModel = TextModel::new();
    m3.set_text("\u{200D}\u{1F469}");
    m3.move_home();
    assert!(m3.insert("\u{1F468}", t0));
    assert_eq!(m3.text().as_ref(), "\u{1F468}\u{200D}\u{1F469}");
    assert!(m3.caret() >= "\u{1F468}".len());
    assert_eq!(m3.caret(), m3.len());

    // 4. Inserting 'e' between '\t' and '\u{0301}' places caret after "e\u{0301}".
    let mut m4: TextModel = TextModel::new();
    m4.set_text("\t\u{0301}");
    m4.set_caret(1);
    assert!(m4.insert("e", t0));
    assert_eq!(m4.text().as_ref(), "\te\u{0301}");
    assert_eq!(m4.caret(), 4);

    // Same forward-snap rule applies to replace_selection: replacing '\t' (0..1)
    // before '\u{0301}' with "e" fuses into "e\u{0301}" and places caret at 3.
    let mut m5: TextModel = TextModel::new();
    m5.set_text("\t\u{0301}");
    m5.set_selection(0, 1);
    assert!(m5.replace_selection("e", t0));
    assert_eq!(m5.text().as_ref(), "e\u{0301}");
    assert_eq!(m5.caret(), 3);
}

#[test]
fn fusing_deletions_resnap_caret_onto_grapheme_boundary() {
    let t0 = MonoTime::from_nanos(0);

    // delete_backward removes 'x' between two regional indicators, fusing them into one flag.
    let mut m1: TextModel = TextModel::new();
    m1.set_text("\u{1F1E9}x\u{1F1EA}");
    m1.set_caret(5);
    assert!(m1.delete_backward(t0));
    assert_eq!(m1.text().as_ref(), "\u{1F1E9}\u{1F1EA}");
    assert!(m1.grapheme_boundaries().contains(&m1.caret()));
    assert_eq!(m1.caret(), 0);

    // delete_forward removes '\t' between 'e' and '\u{0301}', fusing them into "e\u{0301}".
    let mut m2: TextModel = TextModel::new();
    m2.set_text("e\t\u{0301}");
    m2.set_caret(1);
    assert!(m2.delete_forward(t0));
    assert_eq!(m2.text().as_ref(), "e\u{0301}");
    assert!(m2.grapheme_boundaries().contains(&m2.caret()));
    assert_eq!(m2.caret(), 0);
}

#[test]
fn single_line_filter_enforced_in_set_text_with_parts_and_with_buffer() {
    let mut m: TextModel = TextModel::new();
    m.set_text("a\nb\u{2028}c\td");
    assert_eq!(m.text().as_ref(), "abc\td");
    assert_eq!(m.caret(), "abc\td".len());

    let raw = "x\u{000A}\u{000B}\u{000C}\u{000D}\u{0085}\u{2028}\u{2029}y\u{0009}z";
    let m_parts = TextModel::with_parts(StringBuffer::from(raw), IcuGraphemeSegmenter::new());
    assert_eq!(m_parts.text().as_ref(), "xy\tz");
    assert_eq!(m_parts.caret(), 4);

    let m_buf: TextModel<StringBuffer> = TextModel::with_buffer(StringBuffer::from(raw));
    assert_eq!(m_buf.text().as_ref(), "xy\tz");

    let mut chunked = ChunkedBuffer::new(3);
    chunked.set_text(raw);
    let m_chunked = TextModel::with_parts(chunked, IcuGraphemeSegmenter::new());
    assert_eq!(m_chunked.text().as_ref(), "xy\tz");
    assert_eq!(m_chunked.caret(), 4);
}

#[test]
fn replace_selection_noop_and_identical_text_rules() {
    // 1. Replacing selection with identical text collapses selection and closes
    // the group without recording an undo entry, clearing redo, or bumping version.
    let mut m: TextModel = TextModel::new();
    assert!(m.insert("a", MonoTime::from_nanos(0)));
    m.close_group();
    assert!(m.insert("b", MonoTime::from_nanos(100_000_000)));
    assert_eq!(m.undo(), UndoOutcome::Applied);
    assert_eq!(m.text().as_ref(), "a");
    assert_eq!(m.undo_len(), 1);
    assert_eq!(m.redo_len(), 1);
    let v_before = m.version();

    m.select_all();
    assert!(!m.replace_selection("a", MonoTime::from_nanos(200_000_000)));
    assert_eq!(m.selection(), TextSelection::collapsed(1));
    assert_eq!(m.undo_len(), 1);
    assert_eq!(m.redo_len(), 1);
    assert_eq!(m.version(), v_before);
    assert!(!m.is_group_open());

    // 2. Empty selection + empty text replace_selection closes an open undo group
    // so the next edit within 500 ms starts a distinct undo group.
    let mut m2: TextModel = TextModel::new();
    assert!(m2.insert("a", MonoTime::from_nanos(0)));
    assert!(m2.is_group_open());
    assert!(!m2.replace_selection("", MonoTime::from_nanos(100_000_000)));
    assert!(!m2.is_group_open());
    assert!(m2.insert("b", MonoTime::from_nanos(200_000_000)));
    assert_eq!(m2.undo_len(), 2);
}

// Integration tests for synthetic `Role::TextRun` accessibility children
// emitted for `Role::TextInput` controls.
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]
mod a11y_text_run {
    use kosmo_platform::accesskit::{Node as A11yNode, NodeId, Role, TextPosition, TextSelection};
    use kosmo_platform::{AccessibilityTree, MAX_A11Y_NODES, PixelSize};
    use kosmo_text::FontSet;
    use kosmo_types::{Fx, MonoTime, Size};
    use kosmo_ui::{
        App, Column, Control, DrawContext, Input, JobPort, Key, Kind, LayoutInput, MAX_WIDGETS,
        Message, Node, Out, Runtime, SurfaceId, TEXT_RUN_NODE_ID_BIT, TOKENS, TextRunA11y, View,
        WidgetId, text_run_node_id,
    };

    const SANS_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
    const MONO_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
    const MATH_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firamath/FiraMath-Regular.otf");

    const SURFACE: SurfaceId = SurfaceId::new(1);

    #[derive(Default)]
    struct NoopPort;

    impl JobPort for NoopPort {
        type Request = ();
        type Submission = u64;
        type Rejection = ();
        type CancelAnswer = ();
        type Report = ();

        fn submit(&mut self, _: ()) -> Result<u64, ()> {
            Ok(0)
        }

        fn cancel(&mut self, _: &u64) {}

        fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
            0
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Part {
        Window,
        Input {
            label: &'static str,
            run: Option<TextRunA11y>,
        },
        LabelWithRun(TextRunA11y),
        Spacer,
    }

    impl Control<TestApp> for Part {
        type State = ();

        fn kind(&self) -> Kind {
            Kind::new(match self {
                Part::Window => "window",
                Part::Input { .. } => "input",
                Part::LabelWithRun(_) => "label-with-run",
                Part::Spacer => "spacer",
            })
        }

        fn layout(&self, _: &()) -> Node<'_> {
            match self {
                Part::Window => Node::Column(Column::new()),
                Part::Input { .. } | Part::LabelWithRun(_) => {
                    let w = Fx::from_pixels(120).unwrap();
                    let h = Fx::from_pixels(24).unwrap();
                    Node::Fixed(Size::new(w, h).unwrap())
                }
                Part::Spacer => Node::Empty,
            }
        }

        fn accessibility(&self, _: &(), node: &mut A11yNode) {
            match self {
                Part::Window => {
                    node.set_role(Role::Window);
                    node.set_label("Main");
                }
                Part::Input { label, run } => {
                    node.set_role(Role::TextInput);
                    node.set_label(*label);
                    if let Some(run) = run {
                        node.set_value(run.text.as_str());
                    }
                }
                Part::LabelWithRun(run) => {
                    node.set_role(Role::Label);
                    node.set_label(run.text.as_str());
                }
                Part::Spacer => {}
            }
        }

        fn accessibility_text_run(&self, _: &()) -> Option<TextRunA11y> {
            match self {
                Part::Input { run, .. } => run.clone(),
                Part::LabelWithRun(run) => Some(run.clone()),
                Part::Window | Part::Spacer => None,
            }
        }

        fn draw(&self, _: &mut DrawContext<'_, ()>) {}
    }

    struct TestApp {
        view: View<Part>,
    }

    impl App for TestApp {
        type Message = ();
        type Control = Part;
        type Port = NoopPort;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<Part> {
            self.view.clone()
        }
    }

    fn fonts() -> FontSet {
        FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap()
    }

    fn run_a11y_round(
        runtime: &mut Runtime<TestApp>,
        app: &mut TestApp,
        fonts: &mut FontSet,
    ) -> Vec<kosmo_platform::accesskit::TreeUpdate> {
        let layout =
            LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, PixelSize::new(200, 100).unwrap());
        let output = runtime
            .round(app, Input::new(MonoTime::ZERO))
            .finish_with(app, layout);
        output
            .accessibility
            .into_iter()
            .map(|(surface, update)| {
                assert_eq!(surface, SURFACE);
                update
            })
            .collect()
    }

    fn find_input_widget(runtime: &Runtime<TestApp>) -> WidgetId {
        runtime
            .tree()
            .preorder()
            .into_iter()
            .find(|&id| matches!(runtime.tree().control(id), Some(Part::Input { .. })))
            .expect("input control must exist in tree")
    }

    #[test]
    fn text_input_emits_deterministic_text_run_child_and_selection() {
        // "a" (1 byte), "é" (2 bytes), "👨‍👩‍👧" (18 UTF-8 bytes), "z" (1 byte)
        let text = "aé👨‍👩‍👧z";
        let grapheme_lengths = vec![1, 2, 18, 1];
        assert_eq!(grapheme_lengths.iter().sum::<usize>(), text.len());

        let mut app = TestApp {
            view: View::new(Key::new(0), Part::Window).child(
                View::new(
                    Key::new(1),
                    Part::Input {
                        label: "Expression",
                        run: Some(TextRunA11y::new(text, grapheme_lengths, 3, 1)),
                    },
                )
                .focused(),
            ),
        };
        let mut fonts = fonts();
        let mut runtime = Runtime::new();

        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        let tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();

        let widget_id = find_input_widget(&runtime);
        let input_node_id = NodeId(widget_id.to_bits());
        let run_node_id = text_run_node_id(widget_id);
        assert_eq!(run_node_id, NodeId(widget_id.to_bits() | (1_u64 << 63)));
        assert_eq!(run_node_id.0 & TEXT_RUN_NODE_ID_BIT, TEXT_RUN_NODE_ID_BIT);
        assert_ne!(input_node_id, run_node_id);
        assert_eq!(tree.focus(), input_node_id);
        assert_eq!(tree.node_count(), 3);

        let input_node = tree.node(input_node_id).unwrap();
        assert_eq!(input_node.role(), Role::TextInput);
        assert_eq!(input_node.label(), Some("Expression"));
        assert_eq!(input_node.value(), Some(text));
        assert_eq!(input_node.children(), &[run_node_id]);
        assert_eq!(
            input_node.text_selection(),
            Some(&TextSelection {
                anchor: TextPosition {
                    node: run_node_id,
                    character_index: 3,
                },
                focus: TextPosition {
                    node: run_node_id,
                    character_index: 1,
                },
            })
        );

        let run_node = tree.node(run_node_id).unwrap();
        assert_eq!(run_node.role(), Role::TextRun);
        assert_eq!(run_node.value(), Some(text));
        assert_eq!(run_node.character_lengths(), &[1_u8, 2, 18, 1]);
        assert_eq!(run_node.bounds(), input_node.bounds());
        assert!(run_node.children().is_empty());
    }

    #[test]
    fn overlong_grapheme_clusters_split_into_u8_chunks_and_adjust_selection() {
        // Cluster 0: 'a' (1 byte)
        // Cluster 1: 'e' + 150 combining acute accents (1 + 300 = 301 bytes -> [255, 46])
        // Cluster 2: 'b' + 255 combining acute accents (1 + 510 = 511 bytes -> [255, 255, 1])
        // Cluster 3: 'z' (1 byte)
        let mut long_text = String::from("a");
        long_text.push('e');
        for _ in 0..150 {
            long_text.push('\u{0301}');
        }
        long_text.push('b');
        for _ in 0..255 {
            long_text.push('\u{0301}');
        }
        long_text.push('z');
        let grapheme_lengths = vec![1, 301, 511, 1];
        assert_eq!(grapheme_lengths.iter().sum::<usize>(), long_text.len());

        // Selection spans from grapheme 2 (after 301-byte cluster -> chunk index 3)
        // to grapheme 3 (after 511-byte cluster -> chunk index 6).
        let mut app = TestApp {
            view: View::new(Key::new(0), Part::Window).child(
                View::new(
                    Key::new(1),
                    Part::Input {
                        label: "Long",
                        run: Some(TextRunA11y::new(long_text.clone(), grapheme_lengths, 2, 3)),
                    },
                )
                .focused(),
            ),
        };
        let mut fonts = fonts();
        let mut runtime = Runtime::new();

        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        let tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
        let widget_id = find_input_widget(&runtime);
        let input_node = tree.node(NodeId(widget_id.to_bits())).unwrap();
        let run_node_id = text_run_node_id(widget_id);
        let run_node = tree.node(run_node_id).unwrap();

        assert_eq!(run_node.value(), Some(long_text.as_str()));
        assert_eq!(
            run_node.character_lengths(),
            &[1_u8, 255, 46, 255, 254, 2, 1]
        );
        let mut offset = 0usize;
        for &len in run_node.character_lengths() {
            offset += usize::from(len);
            assert!(
                long_text.is_char_boundary(offset),
                "chunk ended at non-UTF-8 boundary {offset}"
            );
        }
        assert_eq!(offset, long_text.len());
        assert_eq!(
            input_node.text_selection(),
            Some(&TextSelection {
                anchor: TextPosition {
                    node: run_node_id,
                    character_index: 3,
                },
                focus: TextPosition {
                    node: run_node_id,
                    character_index: 6,
                },
            })
        );

        // 3-byte combining marks (`U+20D0`, 100 copies -> 301 bytes) split at 253 + 48
        // on UTF-8 char boundaries rather than cutting mid-codepoint at 255.
        let mut three_byte = String::from("a");
        for _ in 0..100 {
            three_byte.push('\u{20D0}');
        }
        assert_eq!(three_byte.len(), 301);
        app.view = View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "ThreeByte",
                    run: Some(TextRunA11y::new(three_byte.clone(), vec![301], 0, 1)),
                },
            )
            .focused(),
        );
        runtime.mark_view_dirty();
        let mut tree = tree;
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        tree.apply(updates.into_iter().next().unwrap()).unwrap();
        let run_node = tree.node(run_node_id).unwrap();
        assert_eq!(run_node.character_lengths(), &[253_u8, 48]);
        let mut offset = 0usize;
        for &len in run_node.character_lengths() {
            offset += usize::from(len);
            assert!(three_byte.is_char_boundary(offset));
        }
        assert_eq!(offset, three_byte.len());

        // Mismatched or mid-codepoint grapheme lengths fall back safely to per-char
        // UTF-8 lengths without panicking and clamp selection to the fallback range.
        let fallback_text = "e\u{0301}x";
        app.view = View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Fallback",
                    run: Some(TextRunA11y::new(fallback_text, vec![2, 2], 1, 9)),
                },
            )
            .focused(),
        );
        runtime.mark_view_dirty();
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        tree.apply(updates.into_iter().next().unwrap()).unwrap();
        let run_node = tree.node(run_node_id).unwrap();
        assert_eq!(run_node.character_lengths(), &[1_u8, 2, 1]);
        let input_node = tree.node(NodeId(widget_id.to_bits())).unwrap();
        assert_eq!(
            input_node.text_selection(),
            Some(&TextSelection {
                anchor: TextPosition {
                    node: run_node_id,
                    character_index: 1,
                },
                focus: TextPosition {
                    node: run_node_id,
                    character_index: 3,
                },
            })
        );

        // Out-of-range selection indices clamp cleanly to the end without panicking.
        app.view = View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Long",
                    run: Some(TextRunA11y::new("x", vec![1], 42, 99)),
                },
            )
            .focused(),
        );
        runtime.mark_view_dirty();
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        tree.apply(updates.into_iter().next().unwrap()).unwrap();
        let input_node = tree.node(NodeId(widget_id.to_bits())).unwrap();
        assert_eq!(
            input_node.text_selection(),
            Some(&TextSelection {
                anchor: TextPosition {
                    node: run_node_id,
                    character_index: 1,
                },
                focus: TextPosition {
                    node: run_node_id,
                    character_index: 1,
                },
            })
        );
    }

    #[test]
    fn text_run_updates_incrementally_and_cleans_up_on_removal() {
        let mut app = TestApp {
            view: View::new(Key::new(0), Part::Window).child(
                View::new(
                    Key::new(1),
                    Part::Input {
                        label: "Input",
                        run: Some(TextRunA11y::new("abc", vec![1, 1, 1], 3, 3)),
                    },
                )
                .focused(),
            ),
        };
        let mut fonts = fonts();
        let mut runtime = Runtime::new();

        // Round 1: initial full tree.
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        let mut tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
        let widget_id = find_input_widget(&runtime);
        let input_id = NodeId(widget_id.to_bits());
        let run_id = text_run_node_id(widget_id);
        assert_eq!(tree.node_count(), 3);

        // Round 2: only selection moves -> incremental update contains only TextInput, not TextRun.
        app.view = View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Input",
                    run: Some(TextRunA11y::new("abc", vec![1, 1, 1], 1, 2)),
                },
            )
            .focused(),
        );
        runtime.mark_view_dirty();
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        let update = updates.into_iter().next().unwrap();
        assert!(update.tree.is_none());
        let updated_ids: Vec<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(updated_ids, vec![input_id]);
        tree.apply(update).unwrap();
        assert_eq!(
            tree.node(input_id).unwrap().text_selection(),
            Some(&TextSelection {
                anchor: TextPosition {
                    node: run_id,
                    character_index: 1,
                },
                focus: TextPosition {
                    node: run_id,
                    character_index: 2,
                },
            })
        );

        // Round 3: text changes -> incremental update updates both TextInput value and TextRun.
        app.view = View::new(Key::new(0), Part::Window).child(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "Input",
                    run: Some(TextRunA11y::new("abcd", vec![1, 1, 1, 1], 1, 2)),
                },
            )
            .focused(),
        );
        runtime.mark_view_dirty();
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        let update = updates.into_iter().next().unwrap();
        assert!(update.tree.is_none());
        let updated_ids: Vec<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(updated_ids, vec![input_id, run_id]);
        tree.apply(update).unwrap();
        assert_eq!(tree.node(run_id).unwrap().value(), Some("abcd"));
        assert_eq!(
            tree.node(run_id).unwrap().character_lengths(),
            &[1_u8, 1, 1, 1]
        );

        // Round 4: no change -> no update emitted.
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert!(updates.is_empty());

        // Round 5: TextInput removed -> both TextInput and synthetic TextRun disappear.
        app.view = View::new(Key::new(0), Part::Window);
        runtime.mark_view_dirty();
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        tree.apply(updates.into_iter().next().unwrap()).unwrap();
        assert_eq!(tree.node_count(), 1);
        assert!(tree.node(input_id).is_none());
        assert!(tree.node(run_id).is_none());
    }

    fn build_large_view(total_controls: usize) -> View<Part> {
        assert!((2..=MAX_WIDGETS).contains(&total_controls));
        let mut root = View::new(Key::new(0), Part::Window);
        root.push(
            View::new(
                Key::new(1),
                Part::Input {
                    label: "CapTest",
                    run: Some(TextRunA11y::new("hi", vec![1, 1], 0, 2)),
                },
            )
            .focused(),
        );
        for key in 2..total_controls as u64 {
            root.push(View::new(Key::new(key), Part::Spacer));
        }
        root
    }

    #[test]
    fn synthetic_text_run_respects_max_a11y_nodes_cap() {
        let mut fonts = fonts();
        let mut runtime = Runtime::new();

        // 4095 controls + 1 synthetic TextRun = 4096 == MAX_A11Y_NODES: synthetic child is emitted.
        let mut app = TestApp {
            view: build_large_view(MAX_A11Y_NODES - 1),
        };
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        let mut tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
        assert_eq!(tree.node_count(), MAX_A11Y_NODES);

        let widget_id = find_input_widget(&runtime);
        let input_id = NodeId(widget_id.to_bits());
        let run_id = text_run_node_id(widget_id);
        assert_eq!(tree.node(input_id).unwrap().children(), &[run_id]);
        assert!(tree.node(input_id).unwrap().text_selection().is_some());
        assert!(tree.node(run_id).is_some());

        // Growing to 4096 controls (at the cap) omits the synthetic TextRun and
        // clears text_selection incrementally so total nodes stay <= MAX_A11Y_NODES.
        app.view = build_large_view(MAX_A11Y_NODES);
        runtime.mark_view_dirty();
        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        assert_eq!(updates.len(), 1);
        tree.apply(updates.into_iter().next().unwrap()).unwrap();
        assert_eq!(tree.node_count(), MAX_A11Y_NODES);
        assert!(tree.node(input_id).unwrap().children().is_empty());
        assert!(tree.node(input_id).unwrap().text_selection().is_none());
        assert!(tree.node(run_id).is_none());
    }

    #[test]
    fn non_text_input_role_does_not_emit_synthetic_text_run() {
        let mut app = TestApp {
            view: View::new(Key::new(0), Part::Window).child(View::new(
                Key::new(1),
                Part::LabelWithRun(TextRunA11y::new("label", vec![1, 1, 1, 1, 1], 0, 5)),
            )),
        };
        let mut fonts = fonts();
        let mut runtime = Runtime::new();

        let updates = run_a11y_round(&mut runtime, &mut app, &mut fonts);
        let tree = AccessibilityTree::new(updates.into_iter().next().unwrap()).unwrap();
        assert_eq!(tree.node_count(), 2);
        for (id, node) in tree.nodes() {
            assert_eq!(id.0 & TEXT_RUN_NODE_ID_BIT, 0);
            assert_ne!(node.role(), Role::TextRun);
        }
    }
}
