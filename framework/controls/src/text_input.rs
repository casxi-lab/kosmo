//! Token-driven single-line text input control with caret, selection,
//! replaceable segmentation/shaping seams, AccessKit `Role::TextRun` support,
//! and timer-driven caret blink.

use kosmo_platform::accesskit::{self, Role};
use kosmo_types::{Fx, MonoTime, Point, Rect, Size};
use kosmo_ui::{
    App, COPY, CUT, ColorToken, Command, Context, Control, DELETE_BACKWARD, DrawContext, Font,
    FontSize, Frame, GraphemeSegmenter, Handling, INSERT_TEXT, IcuGraphemeSegmenter, Kind, MONO,
    MOVE_LEFT, MOVE_RIGHT, Node, PASTE, Paragraph, Phase, REDO, SANS, SizeToken, Space, Text,
    TextBuffer, TextError, TextModel, TextRunA11y, TextSelection, TextShaper, TextStyle,
    TimerLabel, Tokens, UNDO, UndoOutcome, filter_single_line,
};

use crate::State;

/// Interval between caret visibility toggles when a [`TextInput`] holds focus:
/// 500 ms (500,000,000 ns).
pub const CARET_BLINK_PERIOD_NS: u64 = 500_000_000;

/// Single-line editing action derived from a semantic framework command.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEdit {
    /// Inserts one character at the caret (or replaces the active selection).
    InsertChar(char),
    /// Deletes the active selection or the grapheme cluster before the caret.
    DeleteBackward,
    /// Moves the caret one grapheme cluster left (or collapses selection left).
    MoveLeft,
    /// Moves the caret one grapheme cluster right (or collapses selection right).
    MoveRight,
    /// Undoes the most recent local edit group.
    Undo,
    /// Redoes the most recently undone local edit group.
    Redo,
    /// Requests copying the active selection (or full text) to the clipboard.
    Copy,
    /// Requests cutting the active selection (or full text) to the clipboard.
    Cut,
    /// Requests pasting negotiated `text/plain` clipboard content at the caret/selection.
    Paste,
}

impl TextEdit {
    /// Maps a semantic framework command to a single-line [`TextEdit`].
    pub fn of(command: &Command) -> Option<TextEdit> {
        match command.id {
            INSERT_TEXT => command.text.map(TextEdit::InsertChar),
            DELETE_BACKWARD => Some(TextEdit::DeleteBackward),
            MOVE_LEFT => Some(TextEdit::MoveLeft),
            MOVE_RIGHT => Some(TextEdit::MoveRight),
            UNDO => Some(TextEdit::Undo),
            REDO => Some(TextEdit::Redo),
            COPY => Some(TextEdit::Copy),
            CUT => Some(TextEdit::Cut),
            PASTE => Some(TextEdit::Paste),
            _ => None,
        }
    }

    /// Applies this edit to any [`TextModel`] generic over [`TextBuffer`] and
    /// [`GraphemeSegmenter`], returning whether the model state changed.
    ///
    /// Clipboard variants (`Copy`, `Cut`, `Paste`) require platform clipboard
    /// mediation and return `false` here; callers handle them via the clipboard
    /// helpers in `kosmo_ui`.
    pub fn apply<B: TextBuffer, G: GraphemeSegmenter>(
        self,
        model: &mut TextModel<B, G>,
        time: MonoTime,
    ) -> bool {
        match self {
            TextEdit::InsertChar(ch) => {
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf);
                model.insert(s, time)
            }
            TextEdit::DeleteBackward => model.delete_backward(time),
            TextEdit::MoveLeft => {
                let before = model.selection();
                model.move_left();
                model.selection() != before
            }
            TextEdit::MoveRight => {
                let before = model.selection();
                model.move_right();
                model.selection() != before
            }
            TextEdit::Undo => model.undo() == UndoOutcome::Applied,
            TextEdit::Redo => model.redo() == UndoOutcome::Applied,
            TextEdit::Copy | TextEdit::Cut | TextEdit::Paste => false,
        }
    }
}

/// Shaped paragraph and caret/selection horizontal coordinates produced by
/// [`TextInput::measure_with_shaper`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextInputMetrics {
    /// Unwrapped single-line shaped paragraph (`max_width = None`).
    pub paragraph: Paragraph,
    /// Horizontal offset of the selection anchor in paragraph coordinates.
    pub anchor_x: Fx,
    /// Horizontal offset of the selection focus (caret) in paragraph coordinates.
    pub focus_x: Fx,
}

/// A token-driven single-line text input control.
///
/// Renders text (or placeholder when empty), selection highlight using
/// [`ColorToken::Accent`] / [`ColorToken::AccentText`], a focus ring using
/// [`ColorToken::FocusRing`], and a caret using [`ColorToken::Text`] sized by
/// [`SizeToken::FocusRingWidth`].
///
/// Accessibility exposes `Role::TextInput` with value equal to the stored text
/// and provides [`TextRunA11y`] so the framework accessibility pass emits the
/// synthetic `Role::TextRun` child and `text_selection` using grapheme cluster
/// indices.
///
/// When focused and notified via [`Control::focus`], schedules one timer at
/// [`CARET_BLINK_PERIOD_NS`] through the framework timer table and requests one
/// frame per blink toggle via `Context::request_frame`; losing focus hides the
/// caret immediately and suppresses any already-queued timer without mutating
/// state or requesting a frame.
///
/// [`Control::accepts_text_input`] returns `true` so [`Runtime`](kosmo_ui::Runtime)
/// keeps edit bindings synchronized with [`Runtime::set_keymap_profile`](kosmo_ui::Runtime::set_keymap_profile)
/// even inside isolated overlays such as [`CommandPalette`](crate::CommandPalette).
/// Application wrapper controls should delegate `Control::handle` through
/// [`TextInput::handle_with`] to forward every [`TextEdit`] directly to
/// `App::update` via `Context::message` and return [`Handling::Handled`] so
/// local query edits and undo/redo never leak to background handlers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextInput {
    name: String,
    text: String,
    placeholder: Option<String>,
    selection: TextSelection,
    boundaries: Vec<usize>,
    grapheme_byte_lengths: Vec<usize>,
    selection_graphemes: (usize, usize),
    focused: bool,
    font: Font,
}

/// Builds monotonic byte-offset boundary positions from per-grapheme byte
/// lengths.
fn boundaries_from_lengths(lengths: &[usize]) -> Vec<usize> {
    let mut boundaries = Vec::with_capacity(lengths.len() + 1);
    boundaries.push(0);
    let mut offset = 0usize;
    for &len in lengths {
        offset = offset.saturating_add(len);
        boundaries.push(offset);
    }
    boundaries
}

/// Snaps `byte_offset` down to the nearest boundary in `boundaries`, returning
/// `(snapped_byte_offset, grapheme_index)`.
fn floor_in_boundaries(boundaries: &[usize], byte_offset: usize) -> (usize, usize) {
    let mut best_idx = 0usize;
    let mut best_byte = 0usize;
    for (idx, &bound) in boundaries.iter().enumerate() {
        if bound <= byte_offset {
            best_idx = idx;
            best_byte = bound;
        } else {
            break;
        }
    }
    (best_byte, best_idx)
}

impl TextInput {
    /// Creates an unfocused [`TextInput`] named `name` holding single-line
    /// `text` with the caret at the end, segmented with
    /// [`IcuGraphemeSegmenter`].
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> TextInput {
        let filtered = filter_single_line(&text.into());
        let end = filtered.len();
        let segmenter = IcuGraphemeSegmenter::new();
        Self::with_segmenter(name, filtered, TextSelection::collapsed(end), &segmenter)
    }

    /// Creates a [`TextInput`] using an explicit [`GraphemeSegmenter`], snapping
    /// `selection` to grapheme cluster boundaries and computing accessibility
    /// grapheme metrics with `segmenter`.
    pub fn with_segmenter<G: GraphemeSegmenter>(
        name: impl Into<String>,
        text: impl Into<String>,
        selection: TextSelection,
        segmenter: &G,
    ) -> TextInput {
        let filtered = filter_single_line(&text.into());
        let grapheme_byte_lengths = segmenter.grapheme_byte_lengths(&filtered);
        let boundaries = boundaries_from_lengths(&grapheme_byte_lengths);
        let (anchor, anchor_g) = floor_in_boundaries(&boundaries, selection.anchor);
        let (focus, focus_g) = floor_in_boundaries(&boundaries, selection.focus);
        TextInput {
            name: name.into(),
            text: filtered,
            placeholder: None,
            selection: TextSelection::new(anchor, focus),
            boundaries,
            grapheme_byte_lengths,
            selection_graphemes: (anchor_g, focus_g),
            focused: false,
            font: Font::Sans,
        }
    }

    /// Builds a [`TextInput`] directly from any [`TextModel`] generic over
    /// [`TextBuffer`] and [`GraphemeSegmenter`].
    pub fn from_model<B: TextBuffer, G: GraphemeSegmenter>(
        name: impl Into<String>,
        model: &TextModel<B, G>,
    ) -> TextInput {
        let text = model.text().into_owned();
        let selection = model.selection();
        let grapheme_byte_lengths = model.grapheme_byte_lengths();
        let boundaries = boundaries_from_lengths(&grapheme_byte_lengths);
        let selection_graphemes = model.selection_graphemes();
        TextInput {
            name: name.into(),
            text,
            placeholder: None,
            selection,
            boundaries,
            grapheme_byte_lengths,
            selection_graphemes,
            focused: false,
            font: Font::Sans,
        }
    }

    /// Sets placeholder text rendered in [`ColorToken::TextSecondary`] when the
    /// input text is empty.
    pub fn placeholder(self, placeholder: impl Into<String>) -> TextInput {
        TextInput {
            placeholder: Some(filter_single_line(&placeholder.into())),
            ..self
        }
    }

    /// Sets the caret to a collapsed selection at `byte_offset`, snapped to the
    /// preceding boundary from this control's configured segmenter.
    pub fn caret(self, byte_offset: usize) -> TextInput {
        self.selection(byte_offset, byte_offset)
    }

    /// Sets selection `(anchor, focus)` byte offsets, snapped to preceding
    /// boundaries from this control's configured segmenter (preserving any
    /// segmenter injected via [`TextInput::with_segmenter`] or
    /// [`TextInput::from_model`]).
    pub fn selection(mut self, anchor: usize, focus: usize) -> TextInput {
        let (snapped_anchor, anchor_g) = floor_in_boundaries(&self.boundaries, anchor);
        let (snapped_focus, focus_g) = floor_in_boundaries(&self.boundaries, focus);
        self.selection = TextSelection::new(snapped_anchor, snapped_focus);
        self.selection_graphemes = (anchor_g, focus_g);
        self
    }

    /// Sets selection `(anchor, focus)` byte offsets using an explicit
    /// [`GraphemeSegmenter`], replacing the stored boundary table.
    pub fn selection_with_segmenter<G: GraphemeSegmenter>(
        mut self,
        anchor: usize,
        focus: usize,
        segmenter: &G,
    ) -> TextInput {
        self.grapheme_byte_lengths = segmenter.grapheme_byte_lengths(&self.text);
        self.boundaries = boundaries_from_lengths(&self.grapheme_byte_lengths);
        let (snapped_anchor, anchor_g) = floor_in_boundaries(&self.boundaries, anchor);
        let (snapped_focus, focus_g) = floor_in_boundaries(&self.boundaries, focus);
        self.selection = TextSelection::new(snapped_anchor, snapped_focus);
        self.selection_graphemes = (anchor_g, focus_g);
        self
    }

    /// Sets whether this text input is visually and interactively focused.
    pub fn focused(self, focused: bool) -> TextInput {
        TextInput { focused, ..self }
    }

    /// Sets the font family (`Font::Sans` by default).
    pub fn font(self, font: Font) -> TextInput {
        TextInput { font, ..self }
    }

    /// Handles a semantic editing command for this [`TextInput`] by mapping
    /// any recognized [`TextEdit`] into an application message via `map`,
    /// waking caret visibility, emitting `cx.message(map(edit))`, and
    /// returning [`Handling::Handled`] so local edits and undo/redo never
    /// bubble to background handlers.
    pub fn handle_with<A: App>(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, A, State>,
        map: impl FnOnce(TextEdit) -> A::Message,
    ) -> Handling {
        if phase == Phase::Target
            && let Some(edit) = TextEdit::of(command)
        {
            cx.state_mut().wake_caret_on_edit();
            cx.message(map(edit));
            return Handling::Handled;
        }
        Handling::Unhandled
    }

    /// Accessible name of the control.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Current single-line text value.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Current selection endpoints in UTF-8 bytes.
    pub const fn current_selection(&self) -> TextSelection {
        self.selection
    }

    /// Current selection `(anchor, focus)` as grapheme cluster indices.
    pub const fn selection_graphemes(&self) -> (usize, usize) {
        self.selection_graphemes
    }

    /// Per-grapheme UTF-8 byte lengths computed by the configured segmenter.
    pub fn grapheme_byte_lengths(&self) -> &[usize] {
        &self.grapheme_byte_lengths
    }

    /// Whether this control is marked focused.
    pub const fn is_focused(&self) -> bool {
        self.focused
    }

    /// Measures this single-line text input through any injected [`TextShaper`],
    /// always passing `max_width = None` (single-line, no wrap).
    pub fn measure_with_shaper<S: TextShaper>(
        &self,
        shaper: &mut S,
        tokens: &Tokens,
    ) -> Result<TextInputMetrics, TextError> {
        let font_id = match self.font {
            Font::Sans => SANS,
            Font::Mono => MONO,
        };
        let style = TextStyle::new(font_id, tokens.font_size(FontSize::Body))?;
        let paragraph = shaper.shape_paragraph(&self.text, style, None)?;
        let anchor_x = shaper.caret_x(&self.text, style, self.selection.anchor)?;
        let focus_x = if self.selection.focus == self.selection.anchor {
            anchor_x
        } else {
            shaper.caret_x(&self.text, style, self.selection.focus)?
        };
        Ok(TextInputMetrics {
            paragraph,
            anchor_x,
            focus_x,
        })
    }
}

impl<A: App> Control<A> for TextInput {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("text-input")
    }

    fn accepts_text_input(&self) -> bool {
        true
    }

    fn handle(&self, phase: Phase, command: &Command, cx: &mut Context<'_, A, State>) -> Handling {
        if phase == Phase::Target && TextEdit::of(command).is_some() {
            cx.state_mut().wake_caret_on_edit();
        }
        Handling::Unhandled
    }

    fn receives_focused_notifications(&self) -> bool {
        true
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, A, State>) {
        if holds {
            let blink_gen = cx.state_mut().arm_caret_blink();
            cx.timer(
                cx.time().saturating_add_nanos(CARET_BLINK_PERIOD_NS),
                TimerLabel::new(blink_gen),
            );
        } else {
            cx.state_mut().disarm_caret_blink();
        }
    }

    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, A, State>) {
        if !self.focused || !cx.state().matches_caret_blink(label.get()) {
            return;
        }
        let next_gen = cx.state_mut().toggle_caret_blink();
        cx.timer(
            cx.time().saturating_add_nanos(CARET_BLINK_PERIOD_NS),
            TimerLabel::new(next_gen),
        );
        cx.request_frame();
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let title = if self.text.is_empty()
            && let Some(ref placeholder) = self.placeholder
        {
            Text::new(placeholder, self.font, FontSize::Body)
                .color(ColorToken::TextSecondary)
                .single_line_selection(0, 0)
        } else {
            Text::new(&self.text, self.font, FontSize::Body)
                .color(ColorToken::Text)
                .single_line_selection(self.selection.anchor, self.selection.focus)
        };
        Node::Frame(Frame::new().title(title).padding(Space::S).fill_width())
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::TextInput);
        node.set_label(self.name.as_str());
        node.set_value(self.text.as_str());
    }

    fn accessibility_text_run(&self, _: &State) -> Option<TextRunA11y> {
        Some(TextRunA11y::new(
            self.text.clone(),
            self.grapheme_byte_lengths.clone(),
            self.selection_graphemes.0,
            self.selection_graphemes.1,
        ))
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::text_input");
        let rect = Rect::new(Point::default(), cx.size());
        cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Background);
        if self.focused {
            cx.stroke_rounded_rect(
                rect,
                SizeToken::CornerRadius,
                SizeToken::FocusRingWidth,
                ColorToken::FocusRing,
            );
        } else {
            cx.stroke_rounded_rect(
                rect,
                SizeToken::CornerRadius,
                SizeToken::BorderWidth,
                ColorToken::Border,
            );
        }

        let pad = cx.space(Space::S);
        let both_pad = pad.checked_add(pad).unwrap_or(Fx::ZERO);
        let inner_w = cx
            .size()
            .width()
            .checked_sub(both_pad)
            .unwrap_or(Fx::ZERO)
            .max(Fx::ZERO);
        let inset_y = cx.size_token(if self.focused {
            SizeToken::FocusRingWidth
        } else {
            SizeToken::BorderWidth
        });
        let both_inset_y = inset_y.checked_add(inset_y).unwrap_or(Fx::ZERO);
        let clip_h = cx
            .size()
            .height()
            .checked_sub(both_inset_y)
            .unwrap_or(Fx::ZERO)
            .max(Fx::ZERO);
        let Some(clip_size) = Size::new(inner_w, clip_h) else {
            return;
        };
        let clip_rect = Rect::new(Point::new(pad, inset_y), clip_size);
        let Some(text) = cx.text() else {
            return;
        };
        let line_h = text.paragraph.height().max(cx.line_height(FontSize::Body));
        let (anchor_x, focus_x) = text.selection_x.unwrap_or((Fx::ZERO, Fx::ZERO));
        let caret_w = cx.size_token(SizeToken::FocusRingWidth);
        let caret_end = focus_x.checked_add(caret_w).unwrap_or(focus_x);
        let content_w = text.paragraph.width().max(caret_end);
        let max_scroll = content_w
            .checked_sub(inner_w)
            .unwrap_or(Fx::ZERO)
            .max(Fx::ZERO);
        let scroll_x = if caret_end > inner_w {
            caret_end
                .checked_sub(inner_w)
                .unwrap_or(Fx::ZERO)
                .max(Fx::ZERO)
                .min(max_scroll)
        } else {
            Fx::ZERO
        };
        let text_origin = Point::new(pad.checked_sub(scroll_x).unwrap_or(pad), pad);

        cx.push_clip(clip_rect);
        let base_color = cx.color(text.color);
        if let Ok(run) = text.paragraph.run(text_origin, base_color) {
            cx.draw(run);
        }

        let inner_right = pad.checked_add(inner_w).unwrap_or(cx.size().width());
        if !self.text.is_empty() && !self.selection.is_empty() {
            let raw_left = text_origin
                .x
                .checked_add(anchor_x.min(focus_x))
                .unwrap_or(pad);
            let raw_right = text_origin
                .x
                .checked_add(anchor_x.max(focus_x))
                .unwrap_or(inner_right);
            let sel_left = raw_left.clamp(pad, inner_right);
            let sel_right = raw_right.clamp(sel_left, inner_right);
            if let Some(sel_w) = sel_right.checked_sub(sel_left)
                && sel_w > Fx::ZERO
                && let Some(sel_size) = Size::new(sel_w, line_h)
            {
                let sel_rect = Rect::new(Point::new(sel_left, pad), sel_size);
                cx.fill_rect(sel_rect, ColorToken::Accent);
                cx.push_clip(sel_rect);
                let accent_text = cx.color(ColorToken::AccentText);
                if let Ok(run) = text.paragraph.run(text_origin, accent_text) {
                    cx.draw(run);
                }
                cx.pop_clip();
            }
        }

        if self.focused && !(cx.state().blink_active() && cx.state().caret_hidden()) {
            let max_caret_x = inner_right.checked_sub(caret_w).unwrap_or(pad).max(pad);
            let caret_x = text_origin
                .x
                .checked_add(focus_x)
                .unwrap_or(max_caret_x)
                .clamp(pad, max_caret_x);
            if let Some(caret_size) = Size::new(caret_w, line_h) {
                cx.fill_rect(
                    Rect::new(Point::new(caret_x, pad), caret_size),
                    ColorToken::Text,
                );
            }
        }
        cx.pop_clip();
    }
}
