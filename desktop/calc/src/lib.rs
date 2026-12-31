//! The one-line calculator of kosmo: an application of the framework that
//! the `desktop/` workspace builds through the SDK facade `kosmo-sdk`, as
//! any application does.
//!
//! The calculator shows one window, a vertical flex column whose lower two
//! regions scroll the result and the history, each on its own, with these
//! controls from top to bottom:
//!
//! | Control | Accessibility node |
//! | --- | --- |
//! | The flex column, the region's root | `Role::Window`, named [`WINDOW_NAME`] |
//! | The input line, the formula editing control and the focused control | `Role::TextInput`, named [`INPUT_NAME`], with the line as its value and the place of the cursor as its description |
//! | Below the input line, when there is something to say: why the line rejected an edit, which conditions a value left out, the operation that came back with an input or was chosen in the panel of functions, what is wrong with the line, or else which argument of a function is written at the cursor | `Role::Label`, named by its text |
//! | The result scroll viewport | `Role::ScrollView`, named [`RESULT_SCROLL_NAME`] |
//! | The result view inside the scroll viewport | `Role::Status`, named [`RESULT_NAME`], with the shown result as its value |
//! | The line of the display settings, which is not shown when there is no room for it | `Role::Status`, named by the message `display.settings`, with the settings as its value |
//! | The history, a scroll list | `Role::List`, named [`HISTORY_NAME`], with one `Role::ListItem` for each entry, named by its text, in which its formulas are `Role::Math` |
//!
//! The model is a [`Calculator`]: the Scratchpad of `kosmo-scratchpad`,
//! which holds the line, its versions, its local undo/redo stack and the
//! history, the result slot of `kosmo-ui` beside it, and the operation that
//! Execute submits. The keys of the minimal key map edit the line, undo and
//! redo local edits (`Ctrl+Z`, `Ctrl+Y`, `Ctrl+Shift+Z`); the line is a formula
//! in two dimensions, in which `/` makes a fraction, `^` a superscript and the
//! names `sqrt`, `rootn`, `abs` and `piecewise` with a `(` their templates, and
//! `Up` and `Down` move through it before `Down` selects an entry of the
//! history. Execute submits it and Cancel cancels the latest submission while a
//! job of it runs, or else the back-computation that runs with those that wait, or
//! else the newest of the older submissions that still run; the
//! application's binding table adds `Ctrl+D`, which switches from evaluating the
//! line to differentiating it with respect to `x`, and from any other operation
//! back to evaluating, `Ctrl+E`, which writes numbers in the next notation, the keys
//! that scroll the result, `Shift+Enter`, which brings back the input of the selected entry, and `Ctrl+Shift+Backspace`, which clears
//! the history. The menu and the command palette select every [`Operation`]. The
//! execution port [`Jobs`] submits, cancels and polls the jobs on a job layer of
//! `kosmo-jobs`, over any backend of the job layer, and never waits for one: the
//! program `kosmo` runs the calculator with the host stub and the kalyx runner, and
//! tests with the controllable backend.
//!
//! The crate is a core library: it reads no file, starts no thread and
//! reads no clock of the host; the only time it reads is the platform's.
//! It uses no standard stream, argument or exit code.
//! [`headless_backend`], [`main_surface`] and [`run_to_idle`] assemble and
//! run it on the headless backend, with the three fonts of `kosmo-text` as
//! the backend's resources:
//!
//! ```
//! use kosmo_calc::{
//!     CalcAuxSurfaces, Calculator, Jobs, headless_backend, main_surface, run_to_idle,
//! };
//! use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
//! use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
//! use kosmo_sdk::kosmo_platform::{Capabilities, SurfacePort};
//! use kosmo_sdk::kosmo_ui::Shell;
//!
//! struct Still;
//! impl JobClock for Still {
//!     fn now(&mut self) -> u64 { 0 }
//!     fn fork(&self) -> Box<dyn JobClock> { Box::new(Still) }
//! }
//!
//! let jobs = Jobs::new(JobLayer::new(ControllableBackend::new(), Box::new(Still)))?;
//! let mut shell = Shell::new(Calculator::new(jobs.session()), jobs);
//! let mut backend = headless_backend().ok_or("no backend")?;
//! let main = backend.create_surface(main_surface().ok_or("no surface")?)?;
//! let mut aux = CalcAuxSurfaces::new(backend.caps().output());
//! run_to_idle(&mut shell, &mut backend, main, &mut aux)?;
//! assert_eq!(
//!     shell.app().record(),
//!     ["operation eval", "input \u{25a1} cursor 0", "result -", "history 0"]
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`Calculator::record`] gives the view model record, the lines that say
//! what the calculator shows, from its own state alone:
//!
//! - `operation <name>`, what Execute submits, with the
//!   [name](Operation::name) of the operation, such as `eval` or `diff x`;
//! - `input <value> cursor <path>`, the value of the formula editing
//!   control, with U+25A1 for each hole, and the place of the cursor: its index
//!   in the line, or in a part of a template a path to it, such as
//!   `1.exponent.0`;
//! - `display <notation> <digits>`, how numbers are written, such as `display decimal
//!   6`, unless that is as fractions of 10 digits as at the start;
//! - `result -` for an empty result view, or `result <text>` for each line
//!   of the text that it shows;
//! - `history <count>` with the number of entries of the history, and then
//!   for each of them, from the newest, `entry <k> <text>` with its place in
//!   the list from 1 for each line of its text;
//! - `selected <k>` with the place of the selected entry, if there is one, or
//!   `selected value <text>`, `selected condition <text>` or `selected assumptions
//!   <text>` with the selected part of the result while the focus is there.
//!
//! No line holds a line feed, a tab or another control character.
//!
//! The history list shows every entry of the Scratchpad, newest first: the name
//! of its operation unless that is an evaluation, its formula and its value in
//! two dimensions, with the conditions of the value, or a line of text that says
//! how it ended. Only the entries in view are laid out and drawn. An entry draws
//! at most [`MAX_ENTRY_ITEMS`] and [`MAX_ENTRY_COMMANDS`], so that the controls of
//! the largest model fit one display list. The selected entry has the focus.
//!
//! The text of an entry, which names it and stands in the record, reads
//! `job <n>: <operation> <input> => <outcome>`, its outcome written as the
//! history of the line-mode terminal of `kosmo` writes it, current for its
//! own versions, but with a number as the display settings say and the word
//! `approximately`, in the language of the interface, before a rounded one: the first
//! line of its result, with the lines of a condition
//! and of assumptions below it, or for a job that ended
//! without one an internal error with its versions and the reason; or
//! `pending` before its job has ended. It is
//! cut to [`MAX_ENTRY_BYTES`] bytes and then escaped but for that word, as the result
//! view bounds and escapes its result.
//!
//! The crate has two features, off by default, which only the command line
//! turns on: `call-probes` turns on the feature of the same name of the
//! facade, with the call probes, work counters, and test support of the
//! framework, and `test-hooks` that of the facade, with the test hooks of the
//! headless backend. The work-count golden tests in `tests/work_counts.rs`
//! need only `call-probes`; the other integration tests that run event
//! scripts on the headless backend and query its accessibility tree, its test
//! of call relations among them, need both, and compile empty without them;
//! this command runs every test of the crate:
//!
//! ```sh
//! cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes,test-hooks
//! ```

#![forbid(unsafe_code)]

mod app;
mod entry;
mod history;
mod part;
mod port;
mod run;

pub use app::{
    Action, ActiveDialog, ActiveMenu, ActivePalette, ActivePanel, Calculator,
    ClipboardPasteRequest, ClipboardReadRequest, ClipboardSourceGuard, ClipboardTarget,
    ClipboardWriteRequest, HistoryMove, Operation, PanelKind, ResultMove,
};
pub use entry::{
    LARGEST_FRAME, LARGEST_PARTS, MAX_ENTRY_BYTES, MAX_ENTRY_COMMANDS, MAX_ENTRY_ITEMS,
};
pub use history::{FocusPlace, HistoryEntry, HistoryList};
pub use part::Part;
pub use port::{JobReport, Jobs};
pub use run::{
    CalcAuxSurfaces, CalcProgressAnimation, ClipboardOfferSource, DEFAULT_DIALOG_SIZE,
    DEFAULT_PALETTE_SIZE, DEFAULT_POPUP_SIZE, MAX_ROUNDS, NotIdle, PROGRESS_CYCLE_NS,
    SURFACE_FORMAT, SURFACE_HEIGHT, SURFACE_WIDTH, headless_backend, main_surface,
    menu_popup_width, preferred_palette_size, preferred_popup_size, resources, run_animated,
    run_to_idle, step_animated_round, step_aux_surfaces,
};

use kosmo_sdk::kosmo_types::NamedKey;
use kosmo_sdk::kosmo_ui::{
    Binding, CommandId, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP, Mods, Trigger,
};

/// The name of the calculator's window, the column at the root of its
/// view.
pub const WINDOW_NAME: &str = "Calculator";

/// The name of the input line.
pub const INPUT_NAME: &str = "Input";

/// The name of the result view.
pub const RESULT_NAME: &str = "Result";

/// The name of the running-job progress indicator shown while frame-clock
/// animation ticks drive active computation feedback.
pub const PROGRESS_NAME: &str = "Calculating";

/// The name of the result scroll viewport.
pub const RESULT_SCROLL_NAME: &str = "Result scroll";

/// The name of the viewport in it that scrolls the result to the side.
pub const RESULT_SIDE_SCROLL_NAME: &str = "Result scroll to the side";

/// The name of the list of the history.
pub const HISTORY_NAME: &str = "History";

/// The calculator's own command, which [switches](Operation::switched) the
/// operation that Execute submits.
pub const SWITCH_OPERATION: CommandId = CommandId::new("calc", "SwitchOperation", false);
/// Clears the current input line.
pub const CLEAR_LINE: CommandId = CommandId::new("calc", "ClearLine", false);
/// Selects [`Operation::Eval`].
pub const OP_EVAL: CommandId = CommandId::new("calc", "OpEval", false);
/// Selects [`Operation::DiffX`].
pub const OP_DIFF: CommandId = CommandId::new("calc", "OpDiff", false);
/// Selects [`Operation::RootsX`].
pub const OP_ROOTS: CommandId = CommandId::new("calc", "OpRoots", false);
/// Selects [`Operation::FactorX`].
pub const OP_FACTOR: CommandId = CommandId::new("calc", "OpFactor", false);
/// Selects [`Operation::ExpandX`].
pub const OP_EXPAND: CommandId = CommandId::new("calc", "OpExpand", false);
/// Selects [`Operation::Fexpr`].
pub const OP_FEXPR: CommandId = CommandId::new("calc", "OpFexpr", false);
/// Selects [`Operation::IneqX`].
pub const OP_INEQ: CommandId = CommandId::new("calc", "OpIneq", false);
/// Scrolls the result up by one line step.
pub const SCROLL_RESULT_UP: CommandId = CommandId::new("calc", "ScrollResultUp", true);
/// Scrolls the result down by one line step.
pub const SCROLL_RESULT_DOWN: CommandId = CommandId::new("calc", "ScrollResultDown", true);
/// Scrolls the result up by the height that it is shown in.
pub const SCROLL_RESULT_PAGE_UP: CommandId = CommandId::new("calc", "ScrollResultPageUp", true);
/// Scrolls the result down by the height that it is shown in.
pub const SCROLL_RESULT_PAGE_DOWN: CommandId = CommandId::new("calc", "ScrollResultPageDown", true);
/// Scrolls the result to the left by one line step.
pub const SCROLL_RESULT_LEFT: CommandId = CommandId::new("calc", "ScrollResultLeft", true);
/// Scrolls the result to the right by one line step.
pub const SCROLL_RESULT_RIGHT: CommandId = CommandId::new("calc", "ScrollResultRight", true);
/// Selects the next place where parts of the result are left out.
pub const NEXT_OMISSION: CommandId = CommandId::new("calc", "NextOmission", true);
/// Selects the place before where parts of the result are left out.
pub const PREVIOUS_OMISSION: CommandId = CommandId::new("calc", "PreviousOmission", true);
/// Shows more at the selected place, or at the first one.
pub const SHOW_MORE: CommandId = CommandId::new("calc", "ShowMore", false);
/// Takes the last [`SHOW_MORE`] back.
pub const SHOW_LESS: CommandId = CommandId::new("calc", "ShowLess", false);
/// Writes numbers as fractions and integers.
pub const NOTATION_FRACTION: CommandId = CommandId::new("calc", "NotationFraction", false);
/// Writes numbers as decimals.
pub const NOTATION_DECIMAL: CommandId = CommandId::new("calc", "NotationDecimal", false);
/// Writes numbers with a power of ten behind one digit before the point.
pub const NOTATION_SCIENTIFIC: CommandId = CommandId::new("calc", "NotationScientific", false);
/// Writes numbers with a power of a thousand.
pub const NOTATION_ENGINEERING: CommandId = CommandId::new("calc", "NotationEngineering", false);
/// Writes numbers in the next notation: a fraction, a decimal, scientific,
/// engineering, and again a fraction.
pub const NEXT_NOTATION: CommandId = CommandId::new("calc", "NextNotation", false);
/// Writes numbers with 6 significant digits, as a decimal in place of a fraction.
pub const DIGITS_06: CommandId = CommandId::new("calc", "Digits06", false);
/// Writes numbers with 10 significant digits, as [`DIGITS_06`] does.
pub const DIGITS_10: CommandId = CommandId::new("calc", "Digits10", false);
/// Writes numbers with 12 significant digits, as [`DIGITS_06`] does.
pub const DIGITS_12: CommandId = CommandId::new("calc", "Digits12", false);
/// Writes numbers with 30 significant digits, as [`DIGITS_06`] does.
pub const DIGITS_30: CommandId = CommandId::new("calc", "Digits30", false);
/// Would show an approximate result below the exact one, which kalyx does not support
/// yet. As the five commands after it, it is always disabled.
pub const SHOW_EXACT_AND_APPROXIMATE: CommandId =
    CommandId::new("calc", "ShowExactAndApproximate", false);
/// Would show an approximate result alone.
pub const SHOW_APPROXIMATE_ONLY: CommandId = CommandId::new("calc", "ShowApproximateOnly", false);
/// Would show a complex number by its length and its angle.
pub const SHOW_POLAR: CommandId = CommandId::new("calc", "ShowPolar", false);
/// Would measure angles in degrees.
pub const USE_DEGREES: CommandId = CommandId::new("calc", "UseDegrees", false);
/// Would write integers with the base 16.
pub const USE_HEXADECIMAL: CommandId = CommandId::new("calc", "UseHexadecimal", false);
/// Would compute over the complex numbers.
pub const USE_COMPLEX_DOMAIN: CommandId = CommandId::new("calc", "UseComplexDomain", false);
/// Goes back to the calculation of the selected entry of the history: its input
/// replaces the line, and its operation is the current one again.
pub const REUSE_INPUT: CommandId = CommandId::new("calc", "ReuseInput", false);
/// Inserts the selected part of the result, or the result of the selected entry of
/// the history, at the cursor of the line, if it is a value that the line takes.
pub const REUSE_RESULT: CommandId = CommandId::new("calc", "ReuseResult", false);
/// Deletes the selected entry of the history.
pub const DELETE_ENTRY: CommandId = CommandId::new("calc", "DeleteEntry", false);
/// Deletes every entry of the history.
pub const CLEAR_HISTORY: CommandId = CommandId::new("calc", "ClearHistory", false);

/// The binding table of an entry of the history, which has the focus while it is
/// selected: `Up` and `Down` select another one, `Enter` gives [`REUSE_RESULT`]
/// and `Backspace` [`DELETE_ENTRY`]. [`BINDINGS`] has the keys of the history
/// that mean the same at the input line.
pub const HISTORY_ENTRY_BINDINGS: &[Binding] = &[
    Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::NONE,
        command: MOVE_UP,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DOWN),
        mods: Mods::NONE,
        command: MOVE_DOWN,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::NONE,
        command: REUSE_RESULT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DELETE),
        mods: Mods::NONE,
        command: DELETE_ENTRY,
    },
];

/// The binding table of the result, which has the focus while a part of it is
/// selected: `Down` goes to the first part inside, `Up` to the part around, `Left`
/// and `Right` to the ones beside it, and `Enter` gives [`REUSE_RESULT`].
pub const RESULT_BINDINGS: &[Binding] = &[
    Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::NONE,
        command: MOVE_UP,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DOWN),
        mods: Mods::NONE,
        command: MOVE_DOWN,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::LEFT),
        mods: Mods::NONE,
        command: MOVE_LEFT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::RIGHT),
        mods: Mods::NONE,
        command: MOVE_RIGHT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::NONE,
        command: REUSE_RESULT,
    },
];

/// The calculator's binding table: `Ctrl+D` gives [`SWITCH_OPERATION`], `Ctrl+E`
/// gives [`NEXT_NOTATION`],
/// `Alt+Shift+Up` and `Alt+Shift+Down` scroll the result by a line step,
/// `Alt+PageUp` and `Alt+PageDown` by a page, and `Alt+Shift+Left` and
/// `Alt+Shift+Right` to the side. In a result of which parts are left out,
/// `Alt+N` and `Alt+B` select the next place and the one before, `Alt+Enter`
/// shows more there, and `Alt+Shift+Enter` shows less again. `Shift+Enter` gives
/// [`REUSE_INPUT`] and `Ctrl+Shift+Backspace` [`CLEAR_HISTORY`].
/// The framework looks it up after the tables of the focused control and
/// its ancestors, and before the active profile key map
/// ([`HOST_KEY_MAP`](kosmo_sdk::kosmo_ui::HOST_KEY_MAP) by default).
pub const BINDINGS: &[Binding] = &[
    Binding {
        trigger: Trigger::Char('d'),
        mods: Mods::CTRL,
        command: SWITCH_OPERATION,
    },
    Binding {
        trigger: Trigger::Char('e'),
        mods: Mods::CTRL,
        command: NEXT_NOTATION,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::ALT.union(Mods::SHIFT),
        command: SCROLL_RESULT_UP,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DOWN),
        mods: Mods::ALT.union(Mods::SHIFT),
        command: SCROLL_RESULT_DOWN,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::PAGE_UP),
        mods: Mods::ALT,
        command: SCROLL_RESULT_PAGE_UP,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::PAGE_DOWN),
        mods: Mods::ALT,
        command: SCROLL_RESULT_PAGE_DOWN,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::LEFT),
        mods: Mods::ALT.union(Mods::SHIFT),
        command: SCROLL_RESULT_LEFT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::RIGHT),
        mods: Mods::ALT.union(Mods::SHIFT),
        command: SCROLL_RESULT_RIGHT,
    },
    Binding {
        trigger: Trigger::Char('n'),
        mods: Mods::ALT,
        command: NEXT_OMISSION,
    },
    Binding {
        trigger: Trigger::Char('b'),
        mods: Mods::ALT,
        command: PREVIOUS_OMISSION,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::ALT,
        command: SHOW_MORE,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::ALT.union(Mods::SHIFT),
        command: SHOW_LESS,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::SHIFT,
        command: REUSE_INPUT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DELETE),
        mods: Mods::CTRL.union(Mods::SHIFT),
        command: CLEAR_HISTORY,
    },
];
