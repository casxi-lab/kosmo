//! The scenes of the integration tests: an application whose controls are
//! the twelve basic controls of the crate, to which every entry is delegated,
//! a scene of each control, one round that lays a scene out and draws it
//! with the table of design tokens and the font set of the bundled
//! fonts, and the drawing of its frame by vello_cpu. The module `golden`
//! holds the goldens of the scenes.
//!
//! The scenes, each the view of a surface of [`WIDTH`] × [`HEIGHT`]
//! pixels unless it names another size:
//!
//! - `button`: on 180 × 84 pixels, two rows exercising focused default "OK",
//!   cancel "Cancel", standard "Reset" and disabled "Clear" buttons;
//! - `fixed-box`: a column of "History" and a 2-line fixed-height box
//!   wrapping a vertical scroll view over six items;
//! - `flex`: a vertical flex container with fixed "History" and a weighted
//!   scroll view over six items;
//! - `grid`: a two-column weighted grid named "History" with four labels;
//! - `group-box`: on 140 × 80 pixels, a group box "Options" containing two
//!   labels;
//! - `label`: the label "1+2 = 3", in Fira Sans at `FontSize::Body` in
//!   `ColorToken::Text`;
//! - `list`: the list "History" with the spacing `Space::S` of the items
//!   "1+2 = 3" and "2*3 = 6";
//! - `list-item`: the list "History" with the one item "1+2 = 3", which
//!   draws the pixels of the scene `label`, since the list draws nothing;
//! - `progress-indicator`: on 140 × 60 pixels, a column of a 60% determinate
//!   progress indicator and a phase-50 indeterminate indicator;
//! - `scroll`: on a surface of 100 × 50 pixels, the vertical scroll view
//!   "History", asking for 30 pixels, over the list "History" with the
//!   spacing `Space::S` of six items;
//! - `separator`: a column of "Input", a horizontal separator and "Result";
//! - `stack`: a row with the spacing `Space::S` of the labels "1+2" and
//!   "= 3".

#![allow(dead_code, reason = "each test file uses part of the support")]

pub mod golden;

use kosmo_controls::{
    Button, CommandPalette, Dialog, FixedBox, Flex, Grid, GroupBox, Label, List, ListItem, Menu,
    MenuRow, PaletteList, PaletteOption, ProgressIndicator, ScrollView, Separator, Stack, State,
    Submenu, TextInput,
};
use kosmo_platform::{
    PixelSize, PlatformError, SurfacePort, SurfaceRequest, SurfaceRole, accesskit,
};
use kosmo_render::{Command, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer};
use kosmo_text::FontSet;
use kosmo_types::{BufferDesc, Fx, MonoTime, PixelFormat, Point, Rect, Size};
use kosmo_ui::{
    App, Appearance, Axis, Binding, CANCEL_JOB, CYCLE_FONT_TIER, Catalog, ColorToken,
    Command as UiCommand, CommandId, CommandPaletteModel, CommandState, Context, ContrastMode,
    Control, DrawContext, EVALUATE_SELECTION, Event, FontSize, FontTier, Handling, Input, JobPort,
    Key, KeyMapProfile, Kind, LayoutInput, LayoutTree, Locale, Message, MessageId, Node, Out,
    Output, Phase, REDO, Runtime, Space, SurfaceId, SurfaceManager, SystemDialogCap,
    TOGGLE_HIGH_CONTRAST, TOKENS, TextRunA11y, TimerLabel, Tokens, UNDO, View, WidgetId,
};

/// The result of a helper; the error says what went wrong.
pub type Checked<T = ()> = Result<T, String>;

/// `error` as the error of a helper.
pub fn failed(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

/// The bytes of Fira Sans from the asset directory of `kosmo-text`.
pub const SANS_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firasans/FiraSans-Regular.ttf");

/// The bytes of Fira Mono from the asset directory of `kosmo-text`.
pub const MONO_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firamono/FiraMono-Regular.ttf");

/// The bytes of Fira Math from the asset directory of `kosmo-text`.
pub const MATH_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firamath/FiraMath-Regular.otf");

/// A font set of the bundled fonts.
pub fn font_set() -> Checked<FontSet> {
    FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).map_err(failed)
}

/// The width of the surface of a scene, in pixels.
pub const WIDTH: u32 = 120;

/// The height of the surface of a scene, in pixels.
pub const HEIGHT: u32 = 80;

/// The surface of the scenes.
pub const SURFACE: SurfaceId = SurfaceId::new(1);

/// `pixels` in 1/64 pixel.
pub const fn px(pixels: i32) -> Fx {
    Fx::from_units(pixels * 64)
}

/// A control of the scenes: one of the basic controls of the crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Button(Button),
    CommandPalette(CommandPalette),
    Dialog(Dialog),
    Label(Label),
    List(List),
    Item(ListItem),
    Menu(Menu),
    MenuRow(MenuRow),
    PaletteList(PaletteList),
    PaletteOption(PaletteOption),
    Submenu(Submenu),
    Scroll(ScrollView),
    Separator(Separator),
    Stack(Stack),
    Grid(Grid),
    GroupBox(GroupBox),
    Flex(Flex),
    FixedBox(FixedBox),
    Progress(ProgressIndicator),
    TextInput(TextInput),
}

/// Evaluates `$call` with the control that `$piece` holds bound to
/// `$control`.
macro_rules! each {
    ($piece:expr, $control:ident => $call:expr) => {
        match $piece {
            Piece::Button($control) => $call,
            Piece::CommandPalette($control) => $call,
            Piece::Dialog($control) => $call,
            Piece::Label($control) => $call,
            Piece::List($control) => $call,
            Piece::Item($control) => $call,
            Piece::Menu($control) => $call,
            Piece::MenuRow($control) => $call,
            Piece::PaletteList($control) => $call,
            Piece::PaletteOption($control) => $call,
            Piece::Submenu($control) => $call,
            Piece::Scroll($control) => $call,
            Piece::Separator($control) => $call,
            Piece::Stack($control) => $call,
            Piece::Grid($control) => $call,
            Piece::GroupBox($control) => $call,
            Piece::Flex($control) => $call,
            Piece::FixedBox($control) => $call,
            Piece::Progress($control) => $call,
            Piece::TextInput($control) => $call,
        }
    };
}

impl<A: App> Control<A> for Piece {
    type State = State;

    fn kind(&self) -> Kind {
        each!(self, control => Control::<A>::kind(control))
    }

    fn bindings(&self) -> &'static [Binding] {
        each!(self, control => Control::<A>::bindings(control))
    }

    fn handle(
        &self,
        phase: Phase,
        command: &UiCommand,
        cx: &mut Context<'_, A, State>,
    ) -> Handling {
        each!(self, control => Control::<A>::handle(control, phase, command, cx))
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, A, State>) {
        each!(self, control => Control::<A>::focus(control, holds, cx))
    }

    fn receives_focused_notifications(&self) -> bool {
        each!(self, control => Control::<A>::receives_focused_notifications(control))
    }

    fn accepts_text_input(&self) -> bool {
        each!(self, control => Control::<A>::accepts_text_input(control))
    }

    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, A, State>) {
        each!(self, control => Control::<A>::timer(control, label, cx))
    }

    fn layout(&self, state: &State) -> Node<'_> {
        each!(self, control => Control::<A>::layout(control, state))
    }

    fn scrolled(&self, offset: Fx, state: &mut State) {
        each!(self, control => Control::<A>::scrolled(control, offset, state))
    }

    fn scrolled_metrics(&self, offset: Fx, viewport: Fx, range: Fx, state: &mut State) {
        each!(self, control => Control::<A>::scrolled_metrics(control, offset, viewport, range, state))
    }

    fn authorized_surface(&self) -> Option<SurfaceId> {
        each!(self, control => Control::<A>::authorized_surface(control))
    }

    fn isolates_background_commands(&self) -> bool {
        each!(self, control => Control::<A>::isolates_background_commands(control))
    }

    fn accessibility(&self, state: &State, node: &mut accesskit::Node) {
        each!(self, control => Control::<A>::accessibility(control, state, node))
    }

    fn accessibility_text_run(&self, state: &State) -> Option<TextRunA11y> {
        each!(self, control => Control::<A>::accessibility_text_run(control, state))
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        each!(self, control => Control::<A>::draw(control, cx))
    }
}

/// A port that takes no request: the application submits no job.
pub struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = ();
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<(), ()> {
        Err(())
    }

    fn cancel(&mut self, _: &()) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

/// The application whose view is a scene. It handles no message and no
/// command.
pub struct Scene {
    pub view: View<Piece>,
}

impl App for Scene {
    type Message = ();
    type Control = Piece;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Piece> {
        self.view.clone()
    }
}

/// A view node with `key` of `piece`.
pub fn node(key: u64, piece: Piece) -> View<Piece> {
    View::new(Key::new(key), piece)
}

/// The list "History" with the spacing `S` of the items `texts`.
pub fn history(texts: &[&str]) -> View<Piece> {
    let mut list = node(0, Piece::List(List::new("History").spacing(Space::S)));
    for (key, text) in (0..).zip(texts) {
        list.push(node(key, Piece::Item(ListItem::new(*text))));
    }
    list
}

/// The six items of the list of the scroll view.
pub const SIX: [&str; 6] = [
    "1+2 = 3", "2*3 = 6", "4-1 = 3", "8/2 = 4", "2^3 = 8", "9-4 = 5",
];

/// The vertical scroll view "History" asking for `request`, over the
/// list of the six items.
pub fn scrolled_history(request: Fx) -> View<Piece> {
    let scroll = ScrollView::new(Axis::Y, "History").request(request);
    node(0, Piece::Scroll(scroll)).child(history(&SIX))
}

/// A scene: the name of the kind of its control, the size of its surface
/// and its view.
pub struct Case {
    pub kind: &'static str,
    pub width: u32,
    pub height: u32,
    pub appearance: Appearance,
    pub view: fn() -> View<Piece>,
}

/// The scene of each control, in the order of the kinds.
pub const SCENES: [Case; 20] = [
    Case {
        kind: "button",
        width: 180,
        height: 84,
        appearance: Appearance::STANDARD,
        view: button_scene,
    },
    Case {
        kind: "command-palette",
        width: 340,
        height: 480,
        appearance: Appearance::STANDARD,
        view: command_palette_scene,
    },
    Case {
        kind: "command-palette-high-contrast",
        width: 340,
        height: 480,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Large),
        view: command_palette_scene,
    },
    Case {
        kind: "dialog-app",
        width: 240,
        height: 150,
        appearance: Appearance::STANDARD,
        view: dialog_app_scene,
    },
    Case {
        kind: "dialog-system",
        width: 240,
        height: 150,
        appearance: Appearance::STANDARD,
        view: dialog_system_scene,
    },
    Case {
        kind: "fixed-box",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: fixed_box_scene,
    },
    Case {
        kind: "flex",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: flex_scene,
    },
    Case {
        kind: "grid",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: grid_scene,
    },
    Case {
        kind: "group-box",
        width: 140,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: group_box_scene,
    },
    Case {
        kind: "label",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: label_scene,
    },
    Case {
        kind: "list",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: list_scene,
    },
    Case {
        kind: "list-item",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: list_item_scene,
    },
    Case {
        kind: "menu",
        width: 200,
        height: 220,
        appearance: Appearance::STANDARD,
        view: menu_scene,
    },
    Case {
        kind: "progress-indicator",
        width: 140,
        height: 60,
        appearance: Appearance::STANDARD,
        view: progress_indicator_scene,
    },
    Case {
        kind: "scroll",
        width: 100,
        height: 50,
        appearance: Appearance::STANDARD,
        view: scroll_scene,
    },
    Case {
        kind: "separator",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: separator_scene,
    },
    Case {
        kind: "stack",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        view: stack_scene,
    },
    Case {
        kind: "submenu",
        width: 260,
        height: 150,
        appearance: Appearance::STANDARD,
        view: submenu_scene,
    },
    Case {
        kind: "text-input-caret",
        width: 180,
        height: 48,
        appearance: Appearance::STANDARD,
        view: text_input_caret_scene,
    },
    Case {
        kind: "text-input-selection",
        width: 200,
        height: 48,
        appearance: Appearance::STANDARD,
        view: text_input_selection_scene,
    },
];

/// Mints a live `(SurfaceManager, SystemDialogCap)` fixture bound to
/// [`SURFACE`] for `kosmo-controls` golden and control-level unit scenes
/// (where `kosmo-controls` intentionally carries no backend crate dependency;
/// real `HeadlessBackend` and display-server privilege checks live in the
/// desktop integration tests).
#[allow(
    clippy::expect_used,
    reason = "golden scene fixture opens a fixed non-zero overlay surface"
)]
pub fn system_dialog_fixture() -> (SurfaceManager, SystemDialogCap) {
    struct GoldenOverlayPort;
    impl SurfacePort for GoldenOverlayPort {
        fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            if matches!(req.role, SurfaceRole::Overlay) {
                Ok(SURFACE)
            } else {
                Err(PlatformError::Unsupported)
            }
        }
        fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
            Ok(())
        }
    }
    let out = PixelSize::new(640, 480).expect("non-zero output");
    let sz = PixelSize::new(240, 150).expect("non-zero dialog");
    let mut sm = SurfaceManager::new(out);
    let mut port = GoldenOverlayPort;
    let id = sm
        .open_overlay(&mut port, (0, 0), sz, PixelFormat::Rgba8Premul)
        .expect("overlay opens in golden fixture");
    let cap = sm
        .request_system_dialog_cap(id)
        .expect("verified overlay mints cap");
    (sm, cap)
}

/// Builds a [`View`] for `row` wrapping a weighted horizontal [`Flex`] of its
/// title and optional shortcut child labels inside `row`'s painted frame so
/// rows stretch to the menu's inner width and right-align shortcuts. The reason
/// of a disabled row is a second line under them.
pub fn menu_row_view(key: u64, row: MenuRow) -> View<Piece> {
    let title = row.title_label();
    let shortcut = row.shortcut_label();
    let inner = match shortcut {
        Some(sc) => node(
            0,
            Piece::Flex(Flex::row().weights([1, 0]).spacing(Space::M)),
        )
        .child(node(0, Piece::Label(title)))
        .child(node(1, Piece::Label(sc))),
        None => node(0, Piece::Flex(Flex::row().weights([1]))).child(node(0, Piece::Label(title))),
    };
    let inner = match row.reason_label() {
        Some(reason) => node(0, Piece::Flex(Flex::column()))
            .child(inner)
            .child(node(1, Piece::Label(reason))),
        None => inner,
    };
    node(key, Piece::MenuRow(row)).child(inner)
}

/// Builds a [`View`] for one [`PaletteOption`] row, as [`menu_row_view`] does
/// for a menu row.
pub fn palette_option_view(key: u64, option: PaletteOption) -> View<Piece> {
    let title = option.title_label();
    let shortcut = option.shortcut_label();
    let inner = match shortcut {
        Some(sc) => node(
            0,
            Piece::Flex(Flex::row().weights([1, 0]).spacing(Space::M)),
        )
        .child(node(0, Piece::Label(title)))
        .child(node(1, Piece::Label(sc))),
        None => node(0, Piece::Flex(Flex::row().weights([1]))).child(node(0, Piece::Label(title))),
    };
    let inner = match option.reason_label() {
        Some(reason) => node(0, Piece::Flex(Flex::column()))
            .child(inner)
            .child(node(1, Piece::Label(reason))),
        None => inner,
    };
    node(key, Piece::PaletteOption(option)).child(inner)
}

/// Focused single-line [`TextInput`] scene holding `"x^2+1"` with the caret
/// placed immediately after `'^'` (byte offset 2).
#[allow(
    clippy::expect_used,
    reason = "golden scene reads built-in English catalog messages"
)]
pub fn text_input_caret_scene() -> View<Piece> {
    let cat = Catalog::builtin(Locale::En).expect("en catalog");
    let name = cat
        .format(MessageId::PaletteQueryPlaceholder, &[])
        .expect("placeholder message");
    node(
        0,
        Piece::TextInput(TextInput::new(name, "x^2+1").caret(2).focused(true)),
    )
    .region()
    .focused()
}

/// Focused single-line [`TextInput`] scene holding `"a+e\u{0301}+\u{1F600}"`
/// with selection covering the combining cluster and emoji (`2..10`).
///
/// The bundled Fira Sans / Fira Mono fonts contain no color-emoji glyph for
/// `U+1F600`, so the rasterized golden renders `U+1F600` as `.notdef` while
/// preserving full grapheme-cluster selection geometry and AccessKit run data.
#[allow(
    clippy::expect_used,
    reason = "golden scene reads built-in English catalog messages"
)]
pub fn text_input_selection_scene() -> View<Piece> {
    let cat = Catalog::builtin(Locale::En).expect("en catalog");
    let name = cat
        .format(MessageId::PaletteQueryPlaceholder, &[])
        .expect("placeholder message");
    node(
        0,
        Piece::TextInput(
            TextInput::new(name, "a+e\u{0301}+\u{1F600}")
                .selection(2, 10)
                .focused(true),
        ),
    )
    .region()
    .focused()
}

/// Returns the exact filtered [`CommandState`] entries rendered by
/// [`command_palette_scene`] in display order, so accessibility and golden
/// tests assert every option's `disabled`, `toggled`, and `shortcut` fields.
#[allow(
    clippy::expect_used,
    reason = "golden scene reads built-in English catalog messages"
)]
pub fn command_palette_scene_matches() -> Vec<CommandState> {
    let cat = Catalog::builtin(Locale::En).expect("en catalog");
    let title = cat
        .format(MessageId::PaletteTitle, &[])
        .expect("palette title");
    let hc_label = cat
        .format(MessageId::CmdToggleHighContrast, &[])
        .expect("toggle high contrast label");
    let ft_label = cat
        .format(MessageId::CmdCycleFontTier, &[])
        .expect("cycle font tier label");

    let switch_op = CommandId::new("calc", "SwitchOperation", false);
    let clear_line = CommandId::new("calc", "ClearLine", false);
    let op_eval = CommandId::new("calc", "OpEval", false);
    let op_diff = CommandId::new("calc", "OpDiff", false);
    let calc_bindings = [Binding {
        trigger: kosmo_ui::Trigger::Char('d'),
        mods: kosmo_ui::Mods::CTRL,
        command: switch_op,
    }];
    let with_sc = |st: CommandState| st.with_profile_shortcut(KeyMapProfile::Host, &calc_bindings);

    let commands = vec![
        with_sc(CommandState::new(EVALUATE_SELECTION, "Evaluate").enabled(false)),
        with_sc(CommandState::new(CANCEL_JOB, "Cancel").enabled(false)),
        with_sc(CommandState::new(UNDO, "Undo").enabled(false)),
        with_sc(CommandState::new(REDO, "Redo").enabled(false)),
        with_sc(CommandState::new(switch_op, "Switch Operation").enabled(true)),
        with_sc(CommandState::new(clear_line, "Clear Line").enabled(false)),
        with_sc(
            CommandState::new(op_eval, "Evaluate")
                .enabled(true)
                .checked(true),
        ),
        with_sc(
            CommandState::new(op_diff, "Differentiate x")
                .enabled(true)
                .checked(false),
        ),
        with_sc(
            CommandState::new(TOGGLE_HIGH_CONTRAST, hc_label)
                .enabled(true)
                .checked(false),
        ),
        with_sc(CommandState::new(CYCLE_FONT_TIER, ft_label).enabled(true)),
    ];
    let model = CommandPaletteModel::new(title, commands);
    model.filter("e").into_iter().map(|m| m.state).collect()
}

/// Command palette scene open with query `"e"` over the idle empty-line
/// calculator command set (both checked `calc:OpEval` and disabled
/// `calc:ClearLine` appear among the listed matches).
#[allow(
    clippy::expect_used,
    reason = "golden scene reads built-in English catalog messages"
)]
pub fn command_palette_scene() -> View<Piece> {
    let cat = Catalog::builtin(Locale::En).expect("en catalog");
    let title = cat
        .format(MessageId::PaletteTitle, &[])
        .expect("palette title");
    let query_name = cat
        .format(MessageId::PaletteQueryPlaceholder, &[])
        .expect("palette query placeholder");
    let matches = command_palette_scene_matches();

    let query = node(
        0,
        Piece::TextInput(TextInput::new(query_name, "e").caret(1).focused(true)),
    )
    .focused();
    let mut list = node(1, Piece::PaletteList(PaletteList::new(title.clone())));
    for (i, state) in matches.iter().enumerate() {
        let opt = PaletteOption::from_command_state(state).highlighted(i == 0);
        list.push(palette_option_view(i as u64, opt));
    }
    node(0, Piece::CommandPalette(CommandPalette::new(title)))
        .child(query)
        .child(list)
        .region()
}

/// The view of the scene `menu`, exercising highlighted action, disabled
/// action, checked checkbox item, separator, submenu trigger, and shortcut.
pub fn menu_scene() -> View<Piece> {
    node(0, Piece::Menu(Menu::new("Edit")))
        .child(menu_row_view(
            0,
            MenuRow::new("Evaluate")
                .shortcut(Some("Enter".to_string()))
                .highlighted(true),
        ))
        .child(menu_row_view(
            1,
            MenuRow::new("Cancel")
                .shortcut(Some("Esc".to_string()))
                .disabled(true),
        ))
        .child(menu_row_view(2, MenuRow::new("Eval").checked(Some(true))))
        .child(node(3, Piece::Separator(Separator::horizontal())))
        .child(menu_row_view(
            4,
            MenuRow::submenu_trigger("Operation", true),
        ))
        .child(menu_row_view(
            5,
            MenuRow::new("Undo").shortcut(Some("Ctrl+Z".to_string())),
        ))
}

/// The view of the scene `submenu`, showing a parent menu beside an open
/// single-level cascading submenu.
pub fn submenu_scene() -> View<Piece> {
    let parent = node(0, Piece::Menu(Menu::new("Edit")))
        .child(menu_row_view(
            0,
            MenuRow::submenu_trigger("Operation", true).highlighted(true),
        ))
        .child(menu_row_view(
            1,
            MenuRow::new("Undo").shortcut(Some("Ctrl+Z".to_string())),
        ));
    let sub = node(1, Piece::Submenu(Submenu::new("Operation")))
        .child(menu_row_view(
            0,
            MenuRow::new("Eval").checked(Some(true)).highlighted(true),
        ))
        .child(menu_row_view(
            1,
            MenuRow::new("Diff x").checked(Some(false)),
        ));
    node(
        0,
        Piece::Flex(
            Flex::row()
                .weights([1, 1])
                .spacing(Space::S)
                .padding(Space::S),
        ),
    )
    .child(parent)
    .child(sub)
}

/// Shared modal dialog content composing GroupBox, Separator, and Buttons.
fn dialog_body(primary_label: &str, detail: &str) -> (View<Piece>, View<Piece>, View<Piece>) {
    let group = node(0, Piece::GroupBox(GroupBox::new("Details")))
        .child(node(0, Piece::Label(Label::new(detail))));
    let sep = node(1, Piece::Separator(Separator::horizontal()));
    let actions = node(2, Piece::Stack(Stack::row().spacing(Space::S)))
        .child(node(
            0,
            Piece::Button(Button::new(primary_label).default_action().focused(true)),
        ))
        .child(node(1, Piece::Button(Button::new("Cancel").cancel())));
    (group, sep, actions)
}

/// The view of the scene `dialog-app`, an application modal dialog.
pub fn dialog_app_scene() -> View<Piece> {
    let (group, sep, actions) = dialog_body("Reset", "Clear current line?");
    node(0, Piece::Dialog(Dialog::application("Confirm Reset")))
        .child(group)
        .child(sep)
        .child(actions)
}

/// The view of the scene `dialog-system`, a capability-gated system dialog.
#[allow(
    clippy::expect_used,
    reason = "golden scene validates its live overlay mount"
)]
pub fn dialog_system_scene() -> View<Piece> {
    let (sm, cap) = system_dialog_fixture();
    let dialog = Dialog::system(&cap, "System Notice");
    dialog
        .validate_mount(SURFACE, &sm, Some(&cap))
        .expect("system dialog validates against live overlay cap");
    let (group, sep, actions) = dialog_body("Restart", "Restart session now?");
    node(0, Piece::Dialog(dialog))
        .child(group)
        .child(sep)
        .child(actions)
}

/// The view of the scene `button`, exercising default+focused, cancel,
/// standard and disabled states.
fn button_scene() -> View<Piece> {
    node(
        0,
        Piece::Stack(Stack::column().spacing(Space::S).padding(Space::S)),
    )
    .child(
        node(0, Piece::Stack(Stack::row().spacing(Space::S)))
            .child(node(
                0,
                Piece::Button(Button::new("OK").default_action().focused(true)),
            ))
            .child(node(1, Piece::Button(Button::new("Cancel").cancel()))),
    )
    .child(
        node(1, Piece::Stack(Stack::row().spacing(Space::S)))
            .child(node(0, Piece::Button(Button::new("Reset"))))
            .child(node(1, Piece::Button(Button::new("Clear").disabled(true)))),
    )
}

/// The view of the scene `group-box`.
fn group_box_scene() -> View<Piece> {
    node(0, Piece::GroupBox(GroupBox::new("Options")))
        .child(node(0, Piece::Label(Label::new("Exact"))))
        .child(node(1, Piece::Label(Label::new("Auto"))))
}

/// The view of the scene `progress-indicator`.
fn progress_indicator_scene() -> View<Piece> {
    node(
        0,
        Piece::Stack(Stack::column().spacing(Space::S).padding(Space::S)),
    )
    .child(node(
        0,
        Piece::Progress(ProgressIndicator::determinate("Evaluating", 60)),
    ))
    .child(node(
        1,
        Piece::Progress(ProgressIndicator::indeterminate("Working", 50)),
    ))
}

/// The view of the scene `separator`.
fn separator_scene() -> View<Piece> {
    node(
        0,
        Piece::Stack(Stack::column().spacing(Space::S).padding(Space::S)),
    )
    .child(node(0, Piece::Label(Label::new("Input"))))
    .child(node(1, Piece::Separator(Separator::horizontal())))
    .child(node(2, Piece::Label(Label::new("Result"))))
}

/// The view of the scene `fixed-box`.
fn fixed_box_scene() -> View<Piece> {
    node(0, Piece::Stack(Stack::column().spacing(Space::S)))
        .child(node(0, Piece::Label(Label::new("History"))))
        .child(
            node(1, Piece::FixedBox(FixedBox::lines(FontSize::Body, 2)))
                .child(scrolled_history(px(16))),
        )
}

/// The view of the scene `flex`.
fn flex_scene() -> View<Piece> {
    let scroll = ScrollView::new(Axis::Y, "History").request(px(24));
    node(
        0,
        Piece::Flex(Flex::column().weights([0, 1]).spacing(Space::S)),
    )
    .child(node(0, Piece::Label(Label::new("History"))))
    .child(node(1, Piece::Scroll(scroll)).child(history(&SIX)))
}

/// The view of the scene `grid`.
fn grid_scene() -> View<Piece> {
    node(
        0,
        Piece::Grid(
            Grid::weighted(&[1, 1])
                .with_name("History")
                .col_gap(Space::S)
                .row_gap(Space::Xs),
        ),
    )
    .child(node(0, Piece::Label(Label::new("1+2"))))
    .child(node(1, Piece::Label(Label::new("3"))))
    .child(node(2, Piece::Label(Label::new("2*3"))))
    .child(node(3, Piece::Label(Label::new("6"))))
}

/// The view of the scene `label`.
fn label_scene() -> View<Piece> {
    node(0, Piece::Label(Label::new("1+2 = 3")))
}

/// The view of the scene `list`.
fn list_scene() -> View<Piece> {
    history(&["1+2 = 3", "2*3 = 6"])
}

/// The view of the scene `list-item`.
fn list_item_scene() -> View<Piece> {
    history(&["1+2 = 3"])
}

/// The view of the scene `scroll`.
fn scroll_scene() -> View<Piece> {
    scrolled_history(px(30))
}

/// The view of the scene `stack`.
fn stack_scene() -> View<Piece> {
    node(0, Piece::Stack(Stack::row().spacing(Space::S)))
        .child(node(0, Piece::Label(Label::new("1+2"))))
        .child(node(1, Piece::Label(Label::new("= 3"))))
}

/// The scene of the kind `kind`.
pub fn scene(kind: &str) -> Checked<&'static Case> {
    SCENES
        .iter()
        .find(|case| case.kind == kind)
        .ok_or_else(|| format!("no scene is of the kind {kind}"))
}

/// A runtime after its rounds, with the application.
pub struct Ran {
    pub runtime: Runtime<Scene>,
    pub app: Scene,
}

impl Ran {
    /// The first round of a new runtime over `view`, with `events`, that
    /// lays a surface of `width` × `height` pixels out with `fonts` and
    /// `TOKENS` and draws it, and the round's output.
    pub fn first(
        view: View<Piece>,
        width: u32,
        height: u32,
        events: Vec<Event>,
        fonts: &mut FontSet,
    ) -> Checked<(Ran, Output)> {
        let mut ran = Ran {
            runtime: Runtime::new(),
            app: Scene { view },
        };
        let output = ran.round(width, height, events, fonts)?;
        Ok((ran, output))
    }

    /// The first round of a new runtime over `view`, with `events` and
    /// explicit `tokens`.
    pub fn first_with_tokens(
        view: View<Piece>,
        width: u32,
        height: u32,
        tokens: Tokens,
        events: Vec<Event>,
        fonts: &mut FontSet,
    ) -> Checked<(Ran, Output)> {
        let mut ran = Ran {
            runtime: Runtime::new(),
            app: Scene { view },
        };
        let output = ran.round_with_tokens(width, height, tokens, events, fonts)?;
        Ok((ran, output))
    }

    /// One more round with `events` that lays the surface out at `width`
    /// × `height` pixels and draws it.
    pub fn round(
        &mut self,
        width: u32,
        height: u32,
        events: Vec<Event>,
        fonts: &mut FontSet,
    ) -> Checked<Output> {
        self.round_with_tokens(width, height, TOKENS, events, fonts)
    }

    /// One more round with `events` and explicit `tokens`.
    pub fn round_with_tokens(
        &mut self,
        width: u32,
        height: u32,
        tokens: Tokens,
        events: Vec<Event>,
        fonts: &mut FontSet,
    ) -> Checked<Output> {
        let size = PixelSize::new(width, height).ok_or("no surface size")?;
        let layout = LayoutInput::new(fonts, 0, tokens).surface(SURFACE, size);
        let mut input = Input::new(MonoTime::ZERO);
        input.events = events;
        Ok(self
            .runtime
            .round(&mut self.app, input)
            .finish_with(&self.app, layout))
    }

    /// The layout tree of the surface from the latest layout pass.
    pub fn laid(&self) -> Checked<&LayoutTree> {
        self.runtime
            .layout(SURFACE)
            .ok_or_else(|| "the surface has no layout".to_string())
    }

    /// The control at `path` of child indices from the root.
    pub fn control(&self, path: &[usize]) -> Checked<WidgetId> {
        let tree = self.runtime.tree();
        let root = tree.root().ok_or("the tree has no root")?;
        path.iter().try_fold(root, |id, &index| {
            tree.children(id)
                .get(index)
                .copied()
                .ok_or_else(|| format!("no child {index} in the path {path:?}"))
        })
    }
}

/// The scene `case`, laid out and drawn by the first round of a new
/// runtime with `fonts`: the layout tree of the round's layout pass and
/// the encoding of its canvas.
pub fn lay_out_and_draw(case: &Case, fonts: &mut FontSet) -> Checked<(LayoutTree, Vec<u8>)> {
    let tokens = Tokens::for_appearance(case.appearance);
    let (ran, output) = Ran::first_with_tokens(
        (case.view)(),
        case.width,
        case.height,
        tokens,
        Vec::new(),
        fonts,
    )?;
    let laid = ran.laid()?.clone();
    let drawn = draw_with_tokens(&output, case.width, case.height, tokens, fonts)?;
    Ok((laid, drawn))
}

/// The bytes of the encoded description of a buffer.
pub const HEADER: usize = 16;

/// The format code of `Rgba8Premul` in the encoding.
const RGBA8_PREMUL: u32 = 1;

/// The one frame of `output`, drawn by vello_cpu from the coverage masks of
/// the glyph cache of `fonts` over a rectangle of the canvas of `width` ×
/// `height` pixels in `ColorToken::Background`, into a tightly packed
/// `Rgba8Premul` canvas, encoded as the pixel goldens of `kosmo-render`
/// are: the description of the buffer in 16 bytes, its width, height,
/// stride and format code 1 as little-endian `u32`s, followed by the bytes
/// of the buffer.
pub fn draw(output: &Output, width: u32, height: u32, fonts: &mut FontSet) -> Checked<Vec<u8>> {
    draw_with_tokens(output, width, height, TOKENS, fonts)
}

/// Like [`draw`], filling the background with `tokens.color(ColorToken::Background)`.
pub fn draw_with_tokens(
    output: &Output,
    width: u32,
    height: u32,
    tokens: Tokens,
    fonts: &mut FontSet,
) -> Checked<Vec<u8>> {
    let [(_, frame, _)] = output.frames.as_slice() else {
        return Err(format!(
            "the scene was not drawn as one frame: {:?}",
            output.record.lines()
        ));
    };
    let canvas = Rect::new(
        Point::default(),
        Size::new(in_units(width)?, in_units(height)?).ok_or("no canvas size")?,
    );
    let mut list = ListBuilder::new();
    list.push(Command::FillRect {
        rect: canvas,
        color: tokens.color(ColorToken::Background),
    })
    .map_err(failed)?;
    for command in frame.commands() {
        list.push(command.clone()).map_err(failed)?;
    }
    let list = list.finish().map_err(failed)?;
    let mut rasterizer = VelloRasterizer::new();
    fonts.prepare(&list, &mut rasterizer).map_err(failed)?;
    let desc =
        BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut target = RenderTarget::new(desc).ok_or("no canvas")?;
    let whole = target.whole();
    rasterizer
        .render(
            &list,
            &whole,
            fonts.glyphs(),
            &ImageStore::EMPTY,
            &mut target,
        )
        .map_err(failed)?;
    let desc = target.desc();
    let mut bytes = Vec::with_capacity(HEADER + target.bytes().len());
    for field in [desc.width(), desc.height(), desc.stride(), RGBA8_PREMUL] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(target.bytes());
    Ok(bytes)
}

/// `pixels` as an `Fx`.
fn in_units(pixels: u32) -> Checked<Fx> {
    i32::try_from(pixels)
        .ok()
        .and_then(Fx::from_pixels)
        .ok_or_else(|| format!("{pixels} pixels do not fit"))
}
