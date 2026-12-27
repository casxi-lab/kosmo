//! Commands, binding tables and the minimal key map.

use std::fmt;

use kosmo_types::{KeyAction, KeyEvent, KeyMeaning, ModSet, NamedKey};

/// The identity of a command: a constant name in a namespace, with whether
/// the command repeats. The framework's shared commands are in the
/// namespace `kosmo`; an application's own commands carry the
/// application's namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommandId {
    namespace: &'static str,
    name: &'static str,
    repeats: bool,
}

impl CommandId {
    /// The command `name` of `namespace`. A command that `repeats` is
    /// triggered by repeat events too; moves and deletions repeat,
    /// submitting and cancelling do not.
    pub const fn new(namespace: &'static str, name: &'static str, repeats: bool) -> CommandId {
        CommandId {
            namespace,
            name,
            repeats,
        }
    }

    /// The namespace.
    pub const fn namespace(self) -> &'static str {
        self.namespace
    }

    /// The name.
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// Whether repeat events trigger the command.
    pub const fn repeats(self) -> bool {
        self.repeats
    }
}

impl fmt::Display for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.namespace, self.name)
    }
}

/// Move the cursor left.
pub const MOVE_LEFT: CommandId = CommandId::new("kosmo", "MoveLeft", true);
/// Move the cursor right.
pub const MOVE_RIGHT: CommandId = CommandId::new("kosmo", "MoveRight", true);
/// Move the cursor up to the closest place above it.
pub const MOVE_UP: CommandId = CommandId::new("kosmo", "MoveUp", true);
/// Move the cursor down to the closest place below it.
pub const MOVE_DOWN: CommandId = CommandId::new("kosmo", "MoveDown", true);
/// Move the cursor to the start of the line.
pub const MOVE_TO_START: CommandId = CommandId::new("kosmo", "MoveToStart", true);
/// Move the cursor to the end of the line.
pub const MOVE_TO_END: CommandId = CommandId::new("kosmo", "MoveToEnd", true);
/// Move the end of the selection that moves to the left.
pub const EXTEND_LEFT: CommandId = CommandId::new("kosmo", "ExtendLeft", true);
/// Move the end of the selection that moves to the right.
pub const EXTEND_RIGHT: CommandId = CommandId::new("kosmo", "ExtendRight", true);
/// Select the whole line.
pub const SELECT_ALL: CommandId = CommandId::new("kosmo", "SelectAll", false);
/// Move the cursor to the nearest hole before it.
pub const PREVIOUS_HOLE: CommandId = CommandId::new("kosmo", "PreviousHole", true);
/// Move the cursor to the nearest hole after it.
pub const NEXT_HOLE: CommandId = CommandId::new("kosmo", "NextHole", true);
/// Delete backwards.
pub const DELETE_BACKWARD: CommandId = CommandId::new("kosmo", "DeleteBackward", true);
/// Submit the current line.
pub const EVALUATE_SELECTION: CommandId = CommandId::new("kosmo", "EvaluateSelection", false);
/// Cancel the current job.
pub const CANCEL_JOB: CommandId = CommandId::new("kosmo", "CancelJob", false);
/// Insert the character that the command carries.
pub const INSERT_TEXT: CommandId = CommandId::new("kosmo", "InsertText", true);
/// Undo the last local edit.
pub const UNDO: CommandId = CommandId::new("kosmo", "Undo", false);
/// Redo the last undone local edit.
pub const REDO: CommandId = CommandId::new("kosmo", "Redo", false);
/// Move focus to the next focusable control in Tab order.
pub const FOCUS_NEXT: CommandId = CommandId::new("kosmo", "FocusNext", true);
/// Move focus to the previous focusable control in Tab order.
pub const FOCUS_PREV: CommandId = CommandId::new("kosmo", "FocusPrev", true);
/// Move focus spatially upward.
pub const FOCUS_UP: CommandId = CommandId::new("kosmo", "FocusUp", true);
/// Move focus spatially downward.
pub const FOCUS_DOWN: CommandId = CommandId::new("kosmo", "FocusDown", true);
/// Move focus spatially leftward.
pub const FOCUS_LEFT: CommandId = CommandId::new("kosmo", "FocusLeft", true);
/// Move focus spatially rightward.
pub const FOCUS_RIGHT: CommandId = CommandId::new("kosmo", "FocusRight", true);
/// Dismiss the currently active popup, dialog, or overlay layer.
pub const DISMISS_OVERLAY: CommandId = CommandId::new("kosmo", "DismissOverlay", false);
/// Activate the focused primary button inside an active modal dialog.
pub const DIALOG_ACTIVATE: CommandId = CommandId::new("kosmo", "DialogActivate", false);
/// Scroll the active scroll viewport upward by one line step.
pub const SCROLL_UP: CommandId = CommandId::new("kosmo", "ScrollUp", true);
/// Scroll the active scroll viewport downward by one line step.
pub const SCROLL_DOWN: CommandId = CommandId::new("kosmo", "ScrollDown", true);
/// Scroll the active scroll viewport upward by one page step.
pub const SCROLL_PAGE_UP: CommandId = CommandId::new("kosmo", "ScrollPageUp", true);
/// Scroll the active scroll viewport downward by one page step.
pub const SCROLL_PAGE_DOWN: CommandId = CommandId::new("kosmo", "ScrollPageDown", true);
/// Open the context menu for the currently focused region or control.
pub const OPEN_CONTEXT_MENU: CommandId = CommandId::new("kosmo", "OpenContextMenu", false);
/// Move highlight to the previous entry inside an open menu or submenu.
pub const MENU_PREV: CommandId = CommandId::new("kosmo", "MenuPrev", true);
/// Move highlight to the next entry inside an open menu or submenu.
pub const MENU_NEXT: CommandId = CommandId::new("kosmo", "MenuNext", true);
/// Open the submenu attached to the highlighted menu trigger.
pub const MENU_OPEN_SUBMENU: CommandId = CommandId::new("kosmo", "MenuOpenSubmenu", false);
/// Close the open submenu and return highlight to its parent trigger.
pub const MENU_CLOSE_SUBMENU: CommandId = CommandId::new("kosmo", "MenuCloseSubmenu", false);
/// Activate the highlighted menu item.
pub const MENU_ACTIVATE: CommandId = CommandId::new("kosmo", "MenuActivate", false);
/// Open the command palette for the active application or shell.
pub const OPEN_COMMAND_PALETTE: CommandId = CommandId::new("kosmo", "OpenCommandPalette", false);
/// Open the panel of templates for the formula of the active application.
pub const OPEN_TEMPLATES: CommandId = CommandId::new("kosmo", "OpenTemplates", false);
/// Open the panel of functions, constants and operations for the formula of the
/// active application.
pub const OPEN_FUNCTIONS: CommandId = CommandId::new("kosmo", "OpenFunctions", false);
/// Toggle between standard and high-contrast appearance tokens.
pub const TOGGLE_HIGH_CONTRAST: CommandId = CommandId::new("kosmo", "ToggleHighContrast", false);
/// Advance the font-size scaling tier through [`FontTier::ALL`](crate::FontTier::ALL).
pub const CYCLE_FONT_TIER: CommandId = CommandId::new("kosmo", "CycleFontTier", false);
/// Copy the focused control's active selection or value to the clipboard.
pub const COPY: CommandId = CommandId::new("kosmo", "Copy", false);
/// Cut the focused editable control's active selection or content to the clipboard.
pub const CUT: CommandId = CommandId::new("kosmo", "Cut", false);
/// Paste the negotiated clipboard content into the focused editable control.
pub const PASTE: CommandId = CommandId::new("kosmo", "Paste", false);

/// A command: its identity and its parameter, the character of a binding
/// for any character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Command {
    /// The command's identity.
    pub id: CommandId,
    /// The character that a binding for any character passes on.
    pub text: Option<char>,
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.text {
            Some(text) => write!(f, "{} {text:?}", self.id),
            None => write!(f, "{}", self.id),
        }
    }
}

/// The key meaning that a binding names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// A named key.
    Named(NamedKey),
    /// One character.
    Char(char),
    /// Any character, which becomes the command's parameter.
    AnyChar,
}

/// The modifiers that a binding needs: Shift, Ctrl, Alt and GUI, without
/// telling left and right apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(u8);

impl Mods {
    /// No modifier.
    pub const NONE: Mods = Mods(0);
    /// Shift.
    pub const SHIFT: Mods = Mods(1);
    /// Ctrl.
    pub const CTRL: Mods = Mods(2);
    /// Alt.
    pub const ALT: Mods = Mods(4);
    /// GUI, such as the Windows or Command key.
    pub const GUI: Mods = Mods(8);

    /// The modifiers of both sets.
    pub const fn union(self, other: Mods) -> Mods {
        Mods(self.0 | other.0)
    }

    /// The modifiers of a key event: its HID modifier byte, the low 8 bits
    /// of `mods`, with left and right folded together. The high 8 bits, the
    /// layer state, take no part.
    pub const fn of(mods: ModSet) -> Mods {
        // Bits 0 to 3 of the HID byte are the left Ctrl, Shift, Alt and GUI
        // keys, bits 4 to 7 the right ones.
        let byte = mods.hid_modifiers();
        let folded = (byte | (byte >> 4)) & 0x0f;
        let ctrl = folded & 1;
        let shift = (folded >> 1) & 1;
        let alt = (folded >> 2) & 1;
        let gui = (folded >> 3) & 1;
        Mods(shift | (ctrl << 1) | (alt << 2) | (gui << 3))
    }

    const fn without_shift(self) -> Mods {
        Mods(self.0 & !Mods::SHIFT.0)
    }
}

/// A binding: a key meaning with the modifiers it needs, and the command
/// it gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Binding {
    /// The key meaning.
    pub trigger: Trigger,
    /// The modifiers, which must equal those of the event; a binding of a
    /// character ignores Shift, which the display server has already
    /// applied to the character.
    pub mods: Mods,
    /// The command.
    pub command: CommandId,
}

impl Binding {
    /// The command parameter if `meaning` with `mods` matches the binding:
    /// `Some(None)` for a match without a character, `Some(Some(c))` for a
    /// binding of any character, `None` for no match.
    fn matches(&self, meaning: KeyMeaning, mods: Mods) -> Option<Option<char>> {
        let same_mods = self.mods == mods;
        let same_mods_but_shift = self.mods.without_shift() == mods.without_shift();
        match (self.trigger, meaning) {
            (Trigger::Named(named), KeyMeaning::Named(key)) if named == key && same_mods => {
                Some(None)
            }
            (Trigger::Char(c), KeyMeaning::Char(key)) if c == key && same_mods_but_shift => {
                Some(None)
            }
            (Trigger::AnyChar, KeyMeaning::Char(key)) if same_mods_but_shift => Some(Some(key)),
            _ => None,
        }
    }

    /// Whether some key meaning with some modifiers matches both bindings.
    fn overlaps(&self, other: &Binding) -> bool {
        match (self.trigger, other.trigger) {
            (Trigger::Named(a), Trigger::Named(b)) => a == b && self.mods == other.mods,
            (Trigger::Char(a), Trigger::Char(b)) => {
                a == b && self.mods.without_shift() == other.mods.without_shift()
            }
            (Trigger::Char(_) | Trigger::AnyChar, Trigger::Char(_) | Trigger::AnyChar) => {
                self.mods.without_shift() == other.mods.without_shift()
            }
            _ => false,
        }
    }
}

/// The minimal core key map retained for reference and standalone
/// compatibility. [`Runtime`](crate::Runtime) defaults to
/// [`KeyMapProfile::Host`] ([`HOST_KEY_MAP`]) as its outermost binding table.
pub const MINIMAL_KEY_MAP: &[Binding] = &[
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
        trigger: Trigger::Named(NamedKey::DELETE),
        mods: Mods::NONE,
        command: DELETE_BACKWARD,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::NONE,
        command: EVALUATE_SELECTION,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::CANCEL),
        mods: Mods::NONE,
        command: CANCEL_JOB,
    },
    Binding {
        trigger: Trigger::Char('z'),
        mods: Mods::CTRL,
        command: UNDO,
    },
    Binding {
        trigger: Trigger::Char('y'),
        mods: Mods::CTRL,
        command: REDO,
    },
    Binding {
        trigger: Trigger::Char('Z'),
        mods: Mods::CTRL.union(Mods::SHIFT),
        command: REDO,
    },
    Binding {
        trigger: Trigger::AnyChar,
        mods: Mods::NONE,
        command: INSERT_TEXT,
    },
];

/// Framework focus navigation bindings: Tab-order traversal (`Ctrl+]` /
/// `Ctrl+[`) and cardinal spatial navigation (`Alt` + arrow keys).
///
/// This table is conflict-free both on its own and when combined with
/// [`MINIMAL_KEY_MAP`].
pub const FOCUS_NAV_BINDINGS: &[Binding] = &[
    Binding {
        trigger: Trigger::Char(']'),
        mods: Mods::CTRL,
        command: FOCUS_NEXT,
    },
    Binding {
        trigger: Trigger::Char('['),
        mods: Mods::CTRL,
        command: FOCUS_PREV,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::ALT,
        command: FOCUS_UP,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DOWN),
        mods: Mods::ALT,
        command: FOCUS_DOWN,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::LEFT),
        mods: Mods::ALT,
        command: FOCUS_LEFT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::RIGHT),
        mods: Mods::ALT,
        command: FOCUS_RIGHT,
    },
];

/// Device-profile focus navigation bindings (`Alt+]` / `Alt+[` cycle and
/// `Alt+Arrow` directional movement), matching the `FOCUS_*` subset of
/// [`DEVICE_KEY_MAP`].
pub const DEVICE_FOCUS_NAV_BINDINGS: &[Binding] = &[
    Binding {
        trigger: Trigger::Char(']'),
        mods: Mods::ALT,
        command: FOCUS_NEXT,
    },
    Binding {
        trigger: Trigger::Char('['),
        mods: Mods::ALT,
        command: FOCUS_PREV,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::UP),
        mods: Mods::ALT,
        command: FOCUS_UP,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DOWN),
        mods: Mods::ALT,
        command: FOCUS_DOWN,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::LEFT),
        mods: Mods::ALT,
        command: FOCUS_LEFT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::RIGHT),
        mods: Mods::ALT,
        command: FOCUS_RIGHT,
    },
];

/// Inner-scope binding table active when a transient popup, dialog, or
/// overlay holds focus, shadowing `Cancel` to dismiss the overlay layer.
pub const OVERLAY_BINDINGS: &[Binding] = &[Binding {
    trigger: Trigger::Named(NamedKey::CANCEL),
    mods: Mods::NONE,
    command: DISMISS_OVERLAY,
}];

/// Inner-scope binding table mounted by modal dialogs (`Enter` ->
/// [`DIALOG_ACTIVATE`], `Esc` -> [`DISMISS_OVERLAY`]) so keyboard activation
/// and dismissal stay scoped to the dialog instead of reaching background
/// application commands.
pub const DIALOG_BINDINGS: &[Binding] = &[
    bind(
        Trigger::Named(NamedKey::EXECUTE),
        Mods::NONE,
        DIALOG_ACTIVATE,
    ),
    bind(
        Trigger::Named(NamedKey::CANCEL),
        Mods::NONE,
        DISMISS_OVERLAY,
    ),
];

const fn bind(trigger: Trigger, mods: Mods, command: CommandId) -> Binding {
    Binding {
        trigger,
        mods,
        command,
    }
}

/// Standard viewport scroll bindings (`Up`, `Down`, `PageUp`, `PageDown`
/// without modifiers), conflict-free with [`MINIMAL_KEY_MAP`] and
/// [`FOCUS_NAV_BINDINGS`].
pub const SCROLL_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, SCROLL_UP),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, SCROLL_DOWN),
    bind(
        Trigger::Named(NamedKey::PAGE_UP),
        Mods::NONE,
        SCROLL_PAGE_UP,
    ),
    bind(
        Trigger::Named(NamedKey::PAGE_DOWN),
        Mods::NONE,
        SCROLL_PAGE_DOWN,
    ),
];

/// The table of a control whose cursor moves up and down, which binds `Up` and
/// `Down`. It shadows the scrolling of [`SCROLL_BINDINGS`] while the control has
/// focus. Where the cursor can go no further, the control leaves the command to
/// the controls around it and to the application, which can then scroll.
pub const CURSOR_LINE_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, MOVE_UP),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, MOVE_DOWN),
];

/// Inner-scope binding table active while a menu or submenu holds focus,
/// shadowing arrow, Execute, and Cancel keys so navigation stays inside the
/// open menu and never leaks to background controls.
pub const MENU_NAV_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, MENU_PREV),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, MENU_NEXT),
    bind(
        Trigger::Named(NamedKey::RIGHT),
        Mods::NONE,
        MENU_OPEN_SUBMENU,
    ),
    bind(
        Trigger::Named(NamedKey::LEFT),
        Mods::NONE,
        MENU_CLOSE_SUBMENU,
    ),
    bind(Trigger::Named(NamedKey::EXECUTE), Mods::NONE, MENU_ACTIVATE),
    bind(
        Trigger::Named(NamedKey::CANCEL),
        Mods::NONE,
        DISMISS_OVERLAY,
    ),
];

/// Inner-scope binding table active while a command palette holds focus,
/// shadowing only vertical list movement, Execute, and Cancel so horizontal
/// cursor movement, deletion, undo/redo, and character entry stay scoped to
/// the palette's query input via [`KeyMapProfile::text_edit_bindings`].
pub const PALETTE_NAV_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, MENU_PREV),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, MENU_NEXT),
    bind(Trigger::Named(NamedKey::EXECUTE), Mods::NONE, MENU_ACTIVATE),
    bind(
        Trigger::Named(NamedKey::CANCEL),
        Mods::NONE,
        DISMISS_OVERLAY,
    ),
];

/// The table of a command palette whose list scrolls: that of
/// [`PALETTE_NAV_BINDINGS`], and `PageUp` and `PageDown` for several entries at a
/// time, which are also `Shift+Up` and `Shift+Down` for a keyboard without them.
pub const PALETTE_PAGE_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, MENU_PREV),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, MENU_NEXT),
    bind(
        Trigger::Named(NamedKey::PAGE_UP),
        Mods::NONE,
        SCROLL_PAGE_UP,
    ),
    bind(
        Trigger::Named(NamedKey::PAGE_DOWN),
        Mods::NONE,
        SCROLL_PAGE_DOWN,
    ),
    bind(Trigger::Named(NamedKey::UP), Mods::SHIFT, SCROLL_PAGE_UP),
    bind(
        Trigger::Named(NamedKey::DOWN),
        Mods::SHIFT,
        SCROLL_PAGE_DOWN,
    ),
    bind(Trigger::Named(NamedKey::EXECUTE), Mods::NONE, MENU_ACTIVATE),
    bind(
        Trigger::Named(NamedKey::CANCEL),
        Mods::NONE,
        DISMISS_OVERLAY,
    ),
];

/// Host-profile text-editing binding subset for focused single-line text
/// inputs (`Left`, `Right`, `Delete`, `Ctrl+Z`, `Ctrl+Y`, `Ctrl+Shift+Z`,
/// `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, and unmodified character input).
///
/// Conflict-free on its own and when combined with [`PALETTE_NAV_BINDINGS`] or
/// [`OVERLAY_BINDINGS`], allowing focused inputs inside isolated overlays such
/// as a command palette to receive local edit and clipboard commands without
/// leaking background application bindings.
pub const HOST_TEXT_EDIT_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::LEFT), Mods::NONE, MOVE_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::NONE, MOVE_RIGHT),
    bind(
        Trigger::Named(NamedKey::DELETE),
        Mods::NONE,
        DELETE_BACKWARD,
    ),
    bind(Trigger::Char('z'), Mods::CTRL, UNDO),
    bind(Trigger::Char('y'), Mods::CTRL, REDO),
    bind(Trigger::Char('Z'), Mods::CTRL.union(Mods::SHIFT), REDO),
    bind(Trigger::Char('c'), Mods::CTRL, COPY),
    bind(Trigger::Char('x'), Mods::CTRL, CUT),
    bind(Trigger::Char('v'), Mods::CTRL, PASTE),
    bind(Trigger::AnyChar, Mods::NONE, INSERT_TEXT),
];

/// Device-profile text-editing binding subset for focused single-line text
/// inputs (`Left`, `Right`, `Delete`, `Alt+Z`, `Alt+Y`, `Alt+C`, `Alt+X`,
/// `Alt+V`, and unmodified character input), matching the edit and clipboard
/// bindings of [`DEVICE_KEY_MAP`].
///
/// Conflict-free on its own and when combined with [`PALETTE_NAV_BINDINGS`] or
/// [`OVERLAY_BINDINGS`].
pub const DEVICE_TEXT_EDIT_BINDINGS: &[Binding] = &[
    bind(Trigger::Named(NamedKey::LEFT), Mods::NONE, MOVE_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::NONE, MOVE_RIGHT),
    bind(
        Trigger::Named(NamedKey::DELETE),
        Mods::NONE,
        DELETE_BACKWARD,
    ),
    bind(Trigger::Char('z'), Mods::ALT, UNDO),
    bind(Trigger::Char('y'), Mods::ALT, REDO),
    bind(Trigger::Char('c'), Mods::ALT, COPY),
    bind(Trigger::Char('x'), Mods::ALT, CUT),
    bind(Trigger::Char('v'), Mods::ALT, PASTE),
    bind(Trigger::AnyChar, Mods::NONE, INSERT_TEXT),
];

/// Active key-map profile selecting between host desktop chords and handheld
/// device chords over the same shared [`CommandId`] set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyMapProfile {
    /// Host PC/desktop key bindings (`Ctrl` primary modifier).
    #[default]
    Host,
    /// Handheld device key bindings (`Alt` chord shortcuts and `Shift`+Arrow
    /// page scrolling alongside `PageUp`/`PageDown`).
    Device,
}

impl KeyMapProfile {
    /// Returns the outermost binding table for this profile.
    pub const fn bindings(self) -> &'static [Binding] {
        match self {
            KeyMapProfile::Host => HOST_KEY_MAP,
            KeyMapProfile::Device => DEVICE_KEY_MAP,
        }
    }

    /// Returns the focus-navigation binding subset for this profile, used as
    /// the modal-dialog fallback table so keyboard focus cycling follows the
    /// active profile without leaking background bindings.
    pub const fn focus_nav_bindings(self) -> &'static [Binding] {
        match self {
            KeyMapProfile::Host => FOCUS_NAV_BINDINGS,
            KeyMapProfile::Device => DEVICE_FOCUS_NAV_BINDINGS,
        }
    }

    /// Returns the single-line text-editing binding subset for this profile
    /// ([`HOST_TEXT_EDIT_BINDINGS`] or [`DEVICE_TEXT_EDIT_BINDINGS`]), mounted
    /// by focused text inputs so editing and local undo/redo stay available
    /// inside isolated overlays such as command palettes.
    pub const fn text_edit_bindings(self) -> &'static [Binding] {
        match self {
            KeyMapProfile::Host => HOST_TEXT_EDIT_BINDINGS,
            KeyMapProfile::Device => DEVICE_TEXT_EDIT_BINDINGS,
        }
    }

    /// Returns the stable human-readable profile name (`"Host"` or `"Device"`).
    pub const fn name(self) -> &'static str {
        match self {
            KeyMapProfile::Host => "Host",
            KeyMapProfile::Device => "Device",
        }
    }
}

/// Complete host-profile binding table sharing the exact [`CommandId`] set
/// with [`DEVICE_KEY_MAP`].
pub const HOST_KEY_MAP: &[Binding] = &[
    bind(Trigger::Named(NamedKey::LEFT), Mods::NONE, MOVE_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::NONE, MOVE_RIGHT),
    bind(
        Trigger::Named(NamedKey::DELETE),
        Mods::NONE,
        DELETE_BACKWARD,
    ),
    bind(
        Trigger::Named(NamedKey::EXECUTE),
        Mods::NONE,
        EVALUATE_SELECTION,
    ),
    bind(Trigger::Named(NamedKey::CANCEL), Mods::NONE, CANCEL_JOB),
    bind(Trigger::Char('z'), Mods::CTRL, UNDO),
    bind(Trigger::Char('y'), Mods::CTRL, REDO),
    bind(Trigger::Char('Z'), Mods::CTRL.union(Mods::SHIFT), REDO),
    bind(Trigger::Char('c'), Mods::CTRL, COPY),
    bind(Trigger::Char('x'), Mods::CTRL, CUT),
    bind(Trigger::Char('v'), Mods::CTRL, PASTE),
    bind(Trigger::Named(NamedKey::LEFT), Mods::SHIFT, EXTEND_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::SHIFT, EXTEND_RIGHT),
    bind(Trigger::Char('a'), Mods::CTRL, SELECT_ALL),
    bind(Trigger::Named(NamedKey::LEFT), Mods::CTRL, MOVE_TO_START),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::CTRL, MOVE_TO_END),
    // A host can keep `Ctrl` with an arrow key for itself, as macOS does to
    // change the desktop.
    bind(Trigger::Named(NamedKey::LEFT), Mods::GUI, MOVE_TO_START),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::GUI, MOVE_TO_END),
    bind(Trigger::Char(','), Mods::CTRL, PREVIOUS_HOLE),
    bind(Trigger::Char('.'), Mods::CTRL, NEXT_HOLE),
    bind(Trigger::Char(']'), Mods::CTRL, FOCUS_NEXT),
    bind(Trigger::Char('['), Mods::CTRL, FOCUS_PREV),
    bind(Trigger::Named(NamedKey::UP), Mods::ALT, FOCUS_UP),
    bind(Trigger::Named(NamedKey::DOWN), Mods::ALT, FOCUS_DOWN),
    bind(Trigger::Named(NamedKey::LEFT), Mods::ALT, FOCUS_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::ALT, FOCUS_RIGHT),
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, SCROLL_UP),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, SCROLL_DOWN),
    bind(
        Trigger::Named(NamedKey::PAGE_UP),
        Mods::NONE,
        SCROLL_PAGE_UP,
    ),
    bind(
        Trigger::Named(NamedKey::PAGE_DOWN),
        Mods::NONE,
        SCROLL_PAGE_DOWN,
    ),
    bind(Trigger::Char('m'), Mods::CTRL, OPEN_CONTEXT_MENU),
    bind(Trigger::Char('p'), Mods::CTRL, OPEN_COMMAND_PALETTE),
    bind(Trigger::Char('t'), Mods::CTRL, OPEN_TEMPLATES),
    bind(Trigger::Char('f'), Mods::CTRL, OPEN_FUNCTIONS),
    bind(Trigger::AnyChar, Mods::NONE, INSERT_TEXT),
];

/// Complete device-profile binding table sharing the exact [`CommandId`] set
/// with [`HOST_KEY_MAP`] using device-friendly `Alt` chords and `Shift`+Arrow
/// page-scroll bindings alongside `PageUp`/`PageDown`.
pub const DEVICE_KEY_MAP: &[Binding] = &[
    bind(Trigger::Named(NamedKey::LEFT), Mods::NONE, MOVE_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::NONE, MOVE_RIGHT),
    bind(
        Trigger::Named(NamedKey::DELETE),
        Mods::NONE,
        DELETE_BACKWARD,
    ),
    bind(
        Trigger::Named(NamedKey::EXECUTE),
        Mods::NONE,
        EVALUATE_SELECTION,
    ),
    bind(Trigger::Named(NamedKey::CANCEL), Mods::NONE, CANCEL_JOB),
    bind(Trigger::Char('z'), Mods::ALT, UNDO),
    bind(Trigger::Char('y'), Mods::ALT, REDO),
    bind(Trigger::Char('c'), Mods::ALT, COPY),
    bind(Trigger::Char('x'), Mods::ALT, CUT),
    bind(Trigger::Char('v'), Mods::ALT, PASTE),
    bind(Trigger::Named(NamedKey::LEFT), Mods::SHIFT, EXTEND_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::SHIFT, EXTEND_RIGHT),
    bind(Trigger::Char('a'), Mods::ALT, SELECT_ALL),
    bind(Trigger::Named(NamedKey::LEFT), Mods::CTRL, MOVE_TO_START),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::CTRL, MOVE_TO_END),
    bind(Trigger::Char(','), Mods::ALT, PREVIOUS_HOLE),
    bind(Trigger::Char('.'), Mods::ALT, NEXT_HOLE),
    bind(Trigger::Char(']'), Mods::ALT, FOCUS_NEXT),
    bind(Trigger::Char('['), Mods::ALT, FOCUS_PREV),
    bind(Trigger::Named(NamedKey::UP), Mods::ALT, FOCUS_UP),
    bind(Trigger::Named(NamedKey::DOWN), Mods::ALT, FOCUS_DOWN),
    bind(Trigger::Named(NamedKey::LEFT), Mods::ALT, FOCUS_LEFT),
    bind(Trigger::Named(NamedKey::RIGHT), Mods::ALT, FOCUS_RIGHT),
    bind(Trigger::Named(NamedKey::UP), Mods::NONE, SCROLL_UP),
    bind(Trigger::Named(NamedKey::DOWN), Mods::NONE, SCROLL_DOWN),
    bind(
        Trigger::Named(NamedKey::PAGE_UP),
        Mods::NONE,
        SCROLL_PAGE_UP,
    ),
    bind(
        Trigger::Named(NamedKey::PAGE_DOWN),
        Mods::NONE,
        SCROLL_PAGE_DOWN,
    ),
    bind(Trigger::Named(NamedKey::UP), Mods::SHIFT, SCROLL_PAGE_UP),
    bind(
        Trigger::Named(NamedKey::DOWN),
        Mods::SHIFT,
        SCROLL_PAGE_DOWN,
    ),
    bind(Trigger::Char('m'), Mods::ALT, OPEN_CONTEXT_MENU),
    bind(Trigger::Char('p'), Mods::ALT, OPEN_COMMAND_PALETTE),
    bind(Trigger::Char('t'), Mods::ALT, OPEN_TEMPLATES),
    bind(Trigger::Char('f'), Mods::ALT, OPEN_FUNCTIONS),
    bind(Trigger::AnyChar, Mods::NONE, INSERT_TEXT),
];

/// Formats a single [`Binding`] into a canonical human-readable shortcut
/// label (for example `"Ctrl+Z"`, `"Alt+M"`, `"Enter"`, `"Esc"`, `"PageUp"`),
/// returning `None` for [`Trigger::AnyChar`].
pub fn format_binding(binding: &Binding) -> Option<String> {
    let key = match binding.trigger {
        Trigger::AnyChar => return None,
        Trigger::Char(ch) if ch.is_ascii_lowercase() => ch.to_ascii_uppercase().to_string(),
        Trigger::Char(ch) => ch.to_string(),
        Trigger::Named(named) => match named {
            NamedKey::EXECUTE => "Enter".to_string(),
            NamedKey::CANCEL => "Esc".to_string(),
            NamedKey::DELETE => "Backspace".to_string(),
            NamedKey::LEFT => "Left".to_string(),
            NamedKey::RIGHT => "Right".to_string(),
            NamedKey::UP => "Up".to_string(),
            NamedKey::DOWN => "Down".to_string(),
            NamedKey::PAGE_UP => "PageUp".to_string(),
            NamedKey::PAGE_DOWN => "PageDown".to_string(),
            NamedKey::MOD_SHIFT => "Shift".to_string(),
            NamedKey::MOD_CTRL => "Ctrl".to_string(),
            NamedKey::MOD_ALT => "Alt".to_string(),
            NamedKey::MOD_GUI => "Gui".to_string(),
            other => format!("Key{}", other.number()),
        },
    };
    let mut parts = Vec::new();
    for (bit, label) in [
        (Mods::CTRL.0, "Ctrl"),
        (Mods::ALT.0, "Alt"),
        (Mods::SHIFT.0, "Shift"),
        (Mods::GUI.0, "Gui"),
    ] {
        if binding.mods.0 & bit != 0 {
            parts.push(label);
        }
    }
    if parts.is_empty() {
        Some(key)
    } else {
        Some(format!("{}+{key}", parts.join("+")))
    }
}

/// Derives the primary shortcut label for `command` from the first matching
/// binding across `tables` in precedence order.
pub fn shortcut_for(command: CommandId, tables: &[&[Binding]]) -> Option<String> {
    tables
        .iter()
        .flat_map(|t| t.iter())
        .find(|b| b.command == command)
        .and_then(format_binding)
}

/// Derives the primary shortcut label for `command` under `profile` with
/// optional higher-precedence `extra` (application or control) bindings.
pub fn shortcut_for_profile(
    command: CommandId,
    profile: KeyMapProfile,
    extra: &[Binding],
) -> Option<String> {
    shortcut_for(command, &[extra, profile.bindings()])
}

/// Resolves a key event to a command with the binding tables of `tables`,
/// from the innermost to the outermost.
///
/// The first binding whose key meaning and modifiers match gives the
/// command. A press triggers it; a repeat triggers it only if the command
/// repeats; a release, synthetic or not, and a long press trigger nothing.
/// The result is `None` when no binding matches or the action does not
/// trigger the command.
pub fn resolve<'t>(
    event: &KeyEvent,
    tables: impl IntoIterator<Item = &'t [Binding]>,
) -> Option<Command> {
    let mods = Mods::of(event.mods);
    let (binding, text) = tables.into_iter().find_map(|table| {
        table.iter().find_map(|binding| {
            binding
                .matches(event.meaning, mods)
                .map(|text| (binding, text))
        })
    })?;
    let triggers = match event.action {
        KeyAction::Press => true,
        KeyAction::Repeat => binding.command.repeats(),
        _ => false,
    };
    triggers.then_some(Command {
        id: binding.command,
        text,
    })
}

/// Two bindings of one table that map a key meaning with the same
/// modifiers to different commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Conflict {
    /// The earlier binding.
    pub first: Binding,
    /// The later binding.
    pub second: Binding,
}

/// Checks that no key meaning with any modifiers maps to two commands in
/// `table`, as a unit test of each table does, and gives the first
/// conflict.
pub fn check_table(table: &[Binding]) -> Result<(), Conflict> {
    for (index, first) in table.iter().enumerate() {
        for second in table.iter().skip(index + 1) {
            if first.command != second.command && first.overlaps(second) {
                return Err(Conflict {
                    first: *first,
                    second: *second,
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kosmo_types::{HidUsage, MonoTime};

    fn key(meaning: KeyMeaning, mods: u16, action: KeyAction) -> KeyEvent {
        KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning,
            mods: ModSet::from_bits(mods),
            action,
            time: MonoTime::ZERO,
            synthetic: false,
        }
    }

    #[test]
    fn the_minimal_key_map_has_no_conflict() {
        assert_eq!(check_table(MINIMAL_KEY_MAP), Ok(()));
        assert_eq!(check_table(FOCUS_NAV_BINDINGS), Ok(()));
        assert_eq!(check_table(OVERLAY_BINDINGS), Ok(()));
        assert_eq!(check_table(PALETTE_NAV_BINDINGS), Ok(()));
        assert_eq!(check_table(PALETTE_PAGE_BINDINGS), Ok(()));
        assert_eq!(check_table(HOST_TEXT_EDIT_BINDINGS), Ok(()));
        assert_eq!(check_table(DEVICE_TEXT_EDIT_BINDINGS), Ok(()));
        let mut combined = MINIMAL_KEY_MAP.to_vec();
        combined.extend_from_slice(FOCUS_NAV_BINDINGS);
        assert_eq!(check_table(&combined), Ok(()));
        for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
            for palette in [PALETTE_NAV_BINDINGS, PALETTE_PAGE_BINDINGS] {
                let combined = [profile.text_edit_bindings(), palette].concat();
                assert_eq!(check_table(&combined), Ok(()));
            }
        }
    }

    #[test]
    fn a_table_that_maps_one_key_to_two_commands_is_reported() {
        let left = Binding {
            trigger: Trigger::Named(NamedKey::LEFT),
            mods: Mods::CTRL,
            command: MOVE_LEFT,
        };
        let conflicting = Binding {
            command: DELETE_BACKWARD,
            ..left
        };
        let other_mods = Binding {
            mods: Mods::NONE,
            ..conflicting
        };
        let table = [left, other_mods, conflicting];
        assert_eq!(
            check_table(&table),
            Err(Conflict {
                first: left,
                second: conflicting
            })
        );
        assert_eq!(check_table(&[left, other_mods, left]), Ok(()));

        let any = Binding {
            trigger: Trigger::AnyChar,
            mods: Mods::NONE,
            command: INSERT_TEXT,
        };
        let shifted_a = Binding {
            trigger: Trigger::Char('a'),
            mods: Mods::SHIFT,
            command: MOVE_LEFT,
        };
        assert!(check_table(&[any, shifted_a]).is_err());
    }

    #[test]
    fn modifiers_fold_left_and_right_and_ignore_the_layer_state() {
        assert_eq!(Mods::of(ModSet::from_bits(0x01)), Mods::CTRL);
        assert_eq!(Mods::of(ModSet::from_bits(0x10)), Mods::CTRL);
        assert_eq!(Mods::of(ModSet::from_bits(0x22)), Mods::SHIFT);
        assert_eq!(Mods::of(ModSet::from_bits(0x04)), Mods::ALT);
        assert_eq!(Mods::of(ModSet::from_bits(0x80)), Mods::GUI);
        assert_eq!(Mods::of(ModSet::from_bits(0xff00)), Mods::NONE);
        assert_eq!(
            Mods::of(ModSet::from_bits(0x0f)),
            Mods::SHIFT
                .union(Mods::CTRL)
                .union(Mods::ALT)
                .union(Mods::GUI)
        );
    }

    #[test]
    fn modifiers_must_equal_and_the_layer_state_takes_no_part() {
        let left = KeyMeaning::Named(NamedKey::LEFT);
        let tables = || [MINIMAL_KEY_MAP];
        assert_eq!(resolve(&key(left, 0x01, KeyAction::Press), tables()), None);
        assert_eq!(
            resolve(&key(left, 0xab00, KeyAction::Press), tables()),
            Some(Command {
                id: MOVE_LEFT,
                text: None
            })
        );
    }

    #[test]
    fn long_press_and_synthetic_releases_trigger_nothing() {
        let left = KeyMeaning::Named(NamedKey::LEFT);
        assert_eq!(
            resolve(&key(left, 0, KeyAction::LongPress), [MINIMAL_KEY_MAP]),
            None
        );
        let mut release = key(left, 0, KeyAction::Release);
        release.synthetic = true;
        assert_eq!(resolve(&release, [MINIMAL_KEY_MAP]), None);
    }

    #[test]
    fn the_first_table_with_a_match_gives_the_command() {
        const INNER: &[Binding] = &[Binding {
            trigger: Trigger::Char('x'),
            mods: Mods::NONE,
            command: CANCEL_JOB,
        }];
        let x = key(KeyMeaning::Char('x'), 0, KeyAction::Press);
        let y = key(KeyMeaning::Char('y'), 0, KeyAction::Press);
        let tables = || [INNER, MINIMAL_KEY_MAP];
        assert_eq!(resolve(&x, tables()).map(|c| c.id), Some(CANCEL_JOB));
        assert_eq!(
            resolve(&y, tables()),
            Some(Command {
                id: INSERT_TEXT,
                text: Some('y')
            })
        );
        assert_eq!(check_table(INNER), Ok(()));
    }
}
