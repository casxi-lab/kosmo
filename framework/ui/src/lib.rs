//! The core of kosmo's framework: the control tree with its passes, the
//! round function of the single-threaded event loop and its shell,
//! versioned result slots, timers, the dispatch of key events with focus
//! checks, command tables with the minimal key map, layout with its design
//! tokens, hit testing and the drawing pass.
//!
//! An application is a model that implements [`App`]: `update` handles
//! [`Message`]s one at a time and is the only place that changes the model;
//! it outputs [`Effect`]s and timer requests. `view` reads the model and
//! returns a [`View`] tree. Neither reaches the platform, the execution
//! port or the control tree. The framework keeps the control [`Tree`]: it
//! compares each view tree with the tree by key and kind and applies only
//! additions, removals and changes, so a control keeps its [`WidgetId`]
//! while its parent, key and kind stay the same. Controls implement
//! [`Control`] and hold only presentation state.
//!
//! The [`Runtime`] runs one round at a time in two steps, without reading a
//! clock, waiting or calling a port: [`Runtime::round`] takes the round's
//! [`Input`] (its time, receipts, platform events and job reports) and runs
//! the event and update passes, and [`Round::finish`] runs the view pass
//! and gives the next deadline and the event handling [`Record`] of the
//! round. [`Round::finish_with`] runs the layout and drawing passes after
//! the view pass, with the font set, the table of design tokens and the
//! surface sizes of its [`LayoutInput`]: it lays out each surface under its
//! size against the layout that the runtime kept from the round before,
//! laying out again only dirty subtrees, and [`Runtime::layout`] gives each
//! surface's [`LayoutTree`]; then it builds the display list of each surface
//! whose layout tree changed, of every surface after a view rebuilt the tree
//! or a handler of a control took its presentation state through
//! [`Context::state_mut`], and of each surface with a pending region, and
//! compares it with the surface's latest one, and the [`Output`] holds a
//! frame of each surface with something to show, its whole display list with
//! the damage region of what changed or waited. Last, its accessibility pass
//! builds the AccessKit tree of each surface that has a layout: one node for
//! each control, which [`Control::accessibility`] describes, and below the
//! node of a text input one for the text run that
//! [`Control::accessibility_text_run`] gives. The output holds the update of
//! each surface whose tree changed. Between the two steps, whoever drives the
//! rounds hands the effects to the execution port, a [`JobPort`], for example
//! with [`execute`], and passes the receipts to the next round.
//!
//! ```
//! use kosmo_types::{Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};
//! use kosmo_ui::{
//!     App, Command, Context, Control, DrawContext, EVALUATE_SELECTION, Event, Input, JobPort,
//!     Key, Kind, Message, Out, Receipt, Runtime, Stamp, SurfaceId, View, execute,
//! };
//!
//! // A port that accepts every submission and numbers it.
//! #[derive(Default)]
//! struct Port { next: u64 }
//! impl JobPort for Port {
//!     type Request = &'static str;
//!     type Submission = u64;
//!     type Rejection = ();
//!     type CancelAnswer = ();
//!     type Report = (u64, &'static str);
//!     fn submit(&mut self, _: &'static str) -> Result<u64, ()> { self.next += 1; Ok(self.next) }
//!     fn cancel(&mut self, _: &u64) {}
//!     fn take_reports(&mut self, _: &mut Vec<(u64, &'static str)>) -> usize { 0 }
//! }
//!
//! #[derive(Clone, PartialEq, Debug)]
//! struct Line;
//! impl Control<Calc> for Line {
//!     type State = ();
//!     fn kind(&self) -> Kind { Kind::new("line") }
//!     fn draw(&self, _: &mut DrawContext<'_, ()>) {}
//! }
//!
//! // The application submits a job on Execute and keeps the identity it gets.
//! #[derive(Default)]
//! struct Calc { submitted: Option<u64> }
//! impl App for Calc {
//!     type Message = ();
//!     type Control = Line;
//!     type Port = Port;
//!     fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
//!         match message {
//!             Message::Own(()) => out.submit("2*x"),
//!             Message::Accepted(id) => self.submitted = Some(id),
//!             _ => {}
//!         }
//!     }
//!     fn view(&self) -> View<Line> { View::new(Key::new(0), Line).focused() }
//!     fn command(&self, command: &Command) -> Option<()> {
//!         (command.id == EVALUATE_SELECTION).then_some(())
//!     }
//! }
//!
//! let surface = SurfaceId::new(1);
//! let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
//! let execute_key = KeyEvent {
//!     usage: HidUsage::new(0x07, 0x28),
//!     meaning: KeyMeaning::Named(kosmo_types::NamedKey::EXECUTE),
//!     mods: ModSet::EMPTY,
//!     action: KeyAction::Press,
//!     time: MonoTime::from_nanos(5),
//!     synthetic: false,
//! };
//! let (mut runtime, mut app, mut port) = (Runtime::new(), Calc::default(), Port::default());
//!
//! // Round 1: focus comes in and Execute is pressed; the effect goes to the port.
//! let mut input = Input::new(MonoTime::from_nanos(5));
//! input.events.push(Event::FocusIn { surface, stamp });
//! input.events.push(Event::Key { surface, stamp, event: execute_key });
//! let mut round = runtime.round(&mut app, input);
//! let receipts: Vec<Receipt<Port>> = execute(&mut port, round.take_effects());
//! let first = round.finish(&app);
//! assert!(first.record.text().contains("handled kosmo.EvaluateSelection by app"));
//!
//! // Round 2: the receipt comes back as the first message of the round.
//! let mut input = Input::new(MonoTime::from_nanos(6));
//! input.receipts = receipts;
//! let second = runtime.round(&mut app, input).finish(&app);
//! assert_eq!(app.submitted, Some(1));
//! assert_eq!(second.record.lines()[1], "receipt accepted 1");
//! ```
//!
//! The [`Shell`] drives rounds through the platform interface of
//! `kosmo-platform`. Before its first round it fetches the three fonts of
//! `kosmo-text` through `ResourceProvider` and builds its font set from
//! them. [`Shell::run_round`], the single-round entry, waits once for
//! platform events, reads the clock, takes job reports, runs both steps
//! with the execution port between them, handing its font set, the table
//! of design tokens and the size of each configured surface to the layout
//! and drawing passes, and pushes the round's accessibility updates and
//! presents its frames, keeping the region of a frame for a surface whose
//! buffer is still presented for the round after its release;
//! [`Shell::present`] prepares the coverage masks of a display list's glyph
//! runs in the glyph cache of the font set, draws the list into a surface's
//! previous frame and presents its damage.
//! [`run`] runs rounds until the platform disconnects and returns an
//! [`ExitStatus`]. With the feature `call-probes`, off by default and
//! turned on only from the command line, entries of this crate record call
//! probes of `kosmo-testkit` for tests of call relations:
//! `kosmo-ui::run_round`, `kosmo-ui::deliver`, `kosmo-ui::finish_with`,
//! `kosmo-ui::grid`, `kosmo-ui::measured_leaf`, `kosmo-ui::frame_clock`,
//! `kosmo-ui::request_frame`, `kosmo-ui::timer_fire`,
//! `kosmo-ui::appearance_switch`, `kosmo-ui::discard_caches`,
//! `kosmo-ui::undo`, `kosmo-ui::redo`, `kosmo-ui::surface_open`,
//! `kosmo-ui::focus_check`, `kosmo-ui::focus_nav`,
//! `kosmo-ui::disabled_because`, `kosmo-ui::menu_execute`,
//! `kosmo-ui::palette_execute`, `kosmo-ui::l10n_format` and
//! `kosmo-ui::clipboard_negotiate`. With it, `Runtime::layout_visits` also
//! counts the controls that the layout passes of a runtime visit,
//! `MeasureContext::count_parts` and `Runtime::leaf_parts` total the sub-parts
//! reported by measured leaves (with `Runtime::set_skip_leaf_reuse` for reuse
//! counterexample tests), `Shell::render_work` and `Shell::surface_render_work`
//! total presented rasterization work (`RenderWork`), `Shell::glyph_counts`
//! totals glyph masks filled and evicted during frame preparation (`GlyphCounts`;
//! clearing the cache on a font-size change via `clear_glyphs` does not count
//! as `evicted`), and `Shell::layout_counts` gives how often the font set of
//! the shell shaped text and broke it into lines. Ordinary builds and tests
//! compile neither the probes nor the counts.
//!
//! The control tree holds at most [`MAX_WIDGETS`] controls and is at most
//! [`MAX_DEPTH`] deep; a view beyond either leaves the tree as it was and
//! the round reports a [`RebuildError`]. The timer table holds at most
//! [`TIMER_CAPACITY`] timers. [`hit_test`] finds the control at a point of
//! a [`LayoutResult`], [`paint`] builds the display list of a damage region
//! from one, as each round does from the layout of each surface, and
//! [`ResultSlot`] holds the current result of a region against the
//! versions of `kosmo-math-model`.
//!
//! [`layout()`] lays a control tree out under the [`Constraint`] of its
//! root into a [`LayoutTree`], a pure function of the controls with their
//! presentation states, the constraint, a table of design tokens and the
//! text metrics of a font set. Each control gives a [`Node`] through
//! [`Control::layout`]: a [`Row`], a [`Column`], a [`Grid`], a [`Flex`], a
//! [`FixedHeight`], a [`Scroll`] or a [`Frame`] container, which lays out the
//! control's children, a [`ScrollList`], which lays out those of them that are in
//! view, a [`Band`], a [`Text`] leaf, a leaf that measures
//! itself, a fixed-size leaf, or by default an empty leaf. The content of a
//! leaf that measures itself is a [`Measure`] value in a [`Leaf`]: the
//! layout keeps the boxes that it gives, the control draws from them, and a
//! key handler reads them through [`Context::measured`] or puts its key off
//! with [`Context::defer`] while they may be out of date. A key that is put
//! off comes first in the next round, which [`Output::next_deadline`] then
//! asks for at once.
//!
//! A parent passes each child the smallest and the largest size it may take,
//! the child reports its size and an optional baseline, and the parent
//! places it; rows can align their children by baseline. A box whose
//! natural size exceeds its largest size takes the largest size and marks
//! the overflow of that axis, and a scroll container brings the offset that
//! its control requests into the range of its content. Coordinates are `Fx`
//! values; an input beyond [`MAX_LAYOUT_INPUT`] gives
//! [`LayoutError::InputOutOfRange`], except for what a measured leaf
//! measures, which is cut, and a length beyond the numeric representation
//! gives [`LayoutError::Overflow`], for the whole layout.
//! [`LayoutTree::result`] gives the [`LayoutResult`] of the tree, and
//! [`LayoutTree::text`] writes the tree as text, one line for each box.
//! After the layout pass of a round, the control of each scroll container
//! learns its offset through [`Control::scrolled`]; a control that keeps
//! its request in its presentation state writes the offset back there,
//! and by default a control writes nothing. The control of each scroll list
//! learns its [`ListPlace`] through [`Control::listed`] in the same way. When a
//! measured leaf has another place to [bring into view](Measure::reveal) than before, the scroll
//! containers around it that have to move are told so through
//! [`Control::reveal`].
//!
//! Containers take their spacing and padding only as [`Space`] tokens,
//! fixed-height containers take a [`HeightSpec`] derived from [`FontSize`]
//! or [`SizeToken`], and text leaves take their size as a [`FontSize`]
//! token and their colour as a [`ColorToken`], so raw pixel lengths do not
//! compile in their place. [`Tokens::for_appearance`] builds a [`Tokens`]
//! table for any [`Appearance`] ([`ContrastMode`] × [`FontTier`]), with
//! [`TOKENS`] as the standard 100% default: four spacings, three font sizes
//! across four discrete tiers, five component size tokens and eleven opaque
//! colours meeting WCAG 2.2 contrast thresholds, one of them
//! [`ColorToken::Selection`], the background of selected content. The
//! content of a measured leaf also has two smaller sizes for each font size,
//! the steps of a [`Reduction`], which [`MeasureContext::reduced_size`]
//! gives. Controls draw with token values from [`DrawContext`], and the
//! drawing pass refuses any colour or glyph size outside the round's token
//! table with [`PaintError::Untokened`]; the reduced sizes pass only in a
//! measured leaf.
//!
//! Static shell localization lives alongside layout and tokens: [`Catalog`]
//! parses compiled-in `.msg` catalogs addressed by [`MessageId`], validates
//! key and placeholder parity across locales, generates deterministic
//! pseudo-localized (`qps-ploc`) strings via [`pseudo_localize`], and pairs
//! each [`Locale`] with compiled-in [`LocaleData`] without runtime file I/O.

#![forbid(unsafe_code)]

mod access;
mod app;
mod clipboard;
mod command;
mod focus;
mod frame_clock;
mod hit;
mod l10n;
mod layout;
mod measure;
mod menu;
mod meter;
mod nav;
mod paint;
mod palette;
mod port;
mod record;
mod round;
mod shell;
mod slot;
mod surfaces;
mod text_model;
mod timer;
mod tokens;
mod tree;
mod undo;

#[cfg(test)]
mod random;
#[cfg(test)]
mod testing;

pub use access::{TEXT_RUN_NODE_ID_BIT, TextRunA11y, text_run_node_id};
pub use app::{App, Context, Control, DrawContext, Handling, Message, Out, Phase};
pub use clipboard::{
    ClipboardOfferState, CopyError, MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN, PasteError,
    commit_text_model_cut, copy_text_model, cut_text_model, negotiate_paste_type, paste_text_model,
    text_model_copy_snapshot,
};
pub use command::{
    Binding, CANCEL_JOB, COPY, CURSOR_LINE_BINDINGS, CUT, CYCLE_FONT_TIER, Command, CommandId,
    Conflict, DELETE_BACKWARD, DEVICE_FOCUS_NAV_BINDINGS, DEVICE_KEY_MAP,
    DEVICE_TEXT_EDIT_BINDINGS, DIALOG_ACTIVATE, DIALOG_BINDINGS, DISMISS_OVERLAY,
    EVALUATE_SELECTION, EXTEND_LEFT, EXTEND_RIGHT, FOCUS_DOWN, FOCUS_LEFT, FOCUS_NAV_BINDINGS,
    FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT, FOCUS_UP, HOST_KEY_MAP, HOST_TEXT_EDIT_BINDINGS,
    INSERT_TEXT, KeyMapProfile, MENU_ACTIVATE, MENU_CLOSE_SUBMENU, MENU_NAV_BINDINGS, MENU_NEXT,
    MENU_OPEN_SUBMENU, MENU_PREV, MINIMAL_KEY_MAP, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_TO_END,
    MOVE_TO_START, MOVE_UP, Mods, NEXT_HOLE, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU,
    OPEN_FUNCTIONS, OPEN_TEMPLATES, OVERLAY_BINDINGS, PALETTE_NAV_BINDINGS, PALETTE_PAGE_BINDINGS,
    PASTE, PREVIOUS_HOLE, REDO, SCROLL_BINDINGS, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP,
    SCROLL_UP, SELECT_ALL, TOGGLE_HIGH_CONTRAST, Trigger, UNDO, check_table, format_binding,
    resolve, shortcut_for, shortcut_for_profile,
};
pub use focus::{EffectiveGen, Event, FocusEvent, RegionGen, Stamp, SurfaceId};
pub use frame_clock::{
    AnimationId, AnimationSample, AnimationSpec, DEFAULT_FRAME_INTERVAL_NS, FrameClock,
    FrameClockConfig, FrameClockError, FrameDecision, FrameMetrics, FrameTick, MAX_ANIMATIONS,
    PROGRESS_COMPLETE_PPM,
};
pub use hit::{LayoutBox, LayoutError, LayoutResult, hit_test};
pub use kosmo_text::{
    GraphemeSegmenter, IcuGraphemeSegmenter, Line, MONO, Paragraph, SANS, StringBuffer, TextBuffer,
    TextBufferError, TextError, TextShaper, TextStyle,
};
pub use l10n::{
    Catalog, CompiledL10nSize, L10nError, Locale, LocaleData, MessageId, PluralCategory,
    PluralRule, compiled_l10n_size, pseudo_localize,
};
pub use layout::{
    Align, Axis, Band, Column, Constraint, FixedHeight, Flex, Font, Frame, Grid, HeightSpec,
    LaidText, LayoutTree, ListAnchor, ListPlace, MAX_GRID_COLUMNS, MAX_LAYOUT_INPUT, Node,
    Overflow, Row, RowAlign, Scroll, ScrollList, Text, TreeBox, layout,
};
pub use measure::{Leaf, Measure, MeasureContext, Measured, Reveal};
pub use menu::{
    CommandState, MenuExecError, MenuItem, MenuModel, MenuModelError, MenuNavOutcome, MenuPath,
    MenuTarget, OpenMenu,
};
pub use meter::{Reading, Readings, STORES, Store, StoreClass};
pub use nav::{
    FocusError, FocusManager, FocusNode, FocusTransition, FocusTree, ModalFocusTrap, NavDirection,
    NavPolicy, PageId, RegionId, ScopeId, ScopeWrap, check_focus_transfer, filter_focus_chain,
    spatial_navigate, tab_next, tab_prev,
};
pub use paint::{PaintError, paint};
pub use palette::{
    CommandPaletteModel, OpenPalette, PaletteMatch, PaletteNavOutcome, score_command,
};
pub use port::{Effect, JobPort, Receipt, execute};
pub use record::Record;
pub use round::{Counts, Input, LayoutInput, MAX_LAYOUT_BYTES, Output, Round, Runtime, ViewPass};
pub use shell::{ExitReason, ExitStatus, RoundEnd, Shell, ShellError, run};
#[cfg(feature = "call-probes")]
pub use shell::{GlyphCounts, RenderWork};
pub use slot::{Delivered, ResultSlot, Shown, Tagged};
pub use surfaces::{
    ManagedSurface, SurfaceError, SurfaceManager, SystemDialogCap, position_dialog,
    position_overlay, position_popup,
};
pub use text_model::{
    TextModel, TextSelection, TextSnapshot, TextVersion, filter_single_line, is_line_break_char,
};
pub use timer::{TIMER_CAPACITY, TimerLabel};
pub use tokens::{
    Appearance, ColorToken, ContrastMode, DEFAULT_SCROLL_LINE_STEP, DEFAULT_SCROLL_PAGE_STEP,
    FontSize, FontTier, Reduction, SizeToken, Space, TOKENS, Tokens, contrast_ratio,
    relative_luminance,
};
pub use tree::{Key, Kind, MAX_DEPTH, MAX_WIDGETS, RebuildError, Tree, View, WidgetId};
pub use undo::{
    DEFAULT_UNDO_BYTES, DEFAULT_UNDO_DEPTH, EditKind, UNDO_GROUP_WINDOW_NS, UndoEntry, UndoOutcome,
    UndoStack,
};

/// The longest that the event loop waits while jobs that it submitted have
/// not ended, in nanoseconds: 16 ms, one frame at 60 Hz rounded down. While
/// the execution port reports such jobs, the next deadline of a round is at
/// most its time plus this interval.
pub const JOB_POLL_INTERVAL: u64 = 16_000_000;
