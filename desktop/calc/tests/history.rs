//! The history in the window of the calculator, driven by keys and looked at
//! after every round: the selected entry is always in view, what is not in view
//! is neither laid out nor drawn, and entries that come or grow leave the others
//! where they are.

// The accessibility tree and the pixels need the test hooks; without them,
// which only the command line turns on, this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "integration test helpers construct known valid calculator states"
)]

use kosmo_calc::{
    CLEAR_HISTORY, CLEAR_LINE, CalcAuxSurfaces, Calculator, DELETE_ENTRY, FocusPlace, HISTORY_NAME,
    Jobs, NOTATION_DECIMAL, OP_DIFF, OP_EVAL, OP_EXPAND, OP_FACTOR, OP_FEXPR, OP_INEQ, OP_ROOTS,
    REUSE_INPUT, REUSE_RESULT, SURFACE_FORMAT, headless_backend, main_surface, resources,
    step_aux_surfaces,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, MAX_LIVE_JOBS, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::accesskit::{Node, Role};
use kosmo_sdk::kosmo_platform::{
    Capabilities, ClipboardPort, PixelSize, PlatformCaps, PlatformEvent, PlatformTestHooks,
    SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_sdk::kosmo_render::{Color, Command as Drawn, DisplayList};
use kosmo_sdk::kosmo_scratchpad::MAX_HISTORY_ENTRIES;
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat, Rect,
};
use kosmo_sdk::kosmo_ui::{
    Appearance, ColorToken, Command, CommandId, CommandState, ContrastMode, DISMISS_OVERLAY,
    EVALUATE_SELECTION, EffectiveGen, FontTier, KeyMapProfile, Locale, MENU_ACTIVATE, MENU_NEXT,
    MENU_OPEN_SUBMENU, MenuItem, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, REDO, RegionGen,
    RoundEnd, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Shell, Space, Stamp,
    SurfaceId, Tokens, UNDO,
};

/// A clock that always reads 0.
struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

/// A pixel in the units of positions.
const PIXEL: i32 = 64;

/// Ctrl and Alt, in the modifiers of a key.
const CTRL: u16 = 0x01;
const ALT: u16 = 0x04;

/// Shift, in the modifiers of a key.
const SHIFT: u16 = 0x02;

/// A key with its modifiers.
type Press = (KeyMeaning, u16);

const UP: Press = (KeyMeaning::Named(NamedKey::UP), 0);
const DOWN: Press = (KeyMeaning::Named(NamedKey::DOWN), 0);
const PAGE_UP: Press = (KeyMeaning::Named(NamedKey::PAGE_UP), 0);
const PAGE_DOWN: Press = (KeyMeaning::Named(NamedKey::PAGE_DOWN), 0);
const NEXT: Press = (KeyMeaning::Char(']'), CTRL);
const PREVIOUS: Press = (KeyMeaning::Char('['), CTRL);
const EXECUTE: Press = (KeyMeaning::Named(NamedKey::EXECUTE), 0);
const LEFT: Press = (KeyMeaning::Named(NamedKey::LEFT), 0);
const RIGHT: Press = (KeyMeaning::Named(NamedKey::RIGHT), 0);
const BACKSPACE: Press = (KeyMeaning::Named(NamedKey::DELETE), 0);
const ONE: Press = (KeyMeaning::Char('1'), 0);
const SELECT_ALL: Press = (KeyMeaning::Char('a'), CTRL);
const SWITCH: Press = (KeyMeaning::Char('d'), CTRL);
const MENU: Press = (KeyMeaning::Char('m'), CTRL);
const PALETTE: Press = (KeyMeaning::Char('p'), CTRL);
const CANCEL: Press = (KeyMeaning::Named(NamedKey::CANCEL), 0);
const COPY: Press = (KeyMeaning::Char('c'), CTRL);
const CUT: Press = (KeyMeaning::Char('x'), CTRL);
const SHIFT_EXECUTE: Press = (KeyMeaning::Named(NamedKey::EXECUTE), SHIFT);

/// An entry in view: its number, that of the first job of its group, and its top
/// and its height in the list, in 1/64 pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InView {
    entry: u64,
    top: i32,
    height: i32,
    /// Its box and those of its lines.
    boxes: usize,
}

impl InView {
    fn bottom(self) -> i32 {
        self.top + self.height
    }
}

/// What a round left in the window.
#[derive(Clone, Debug)]
struct Seen {
    selected: Option<u64>,
    in_view: Vec<InView>,
    /// The height of the list.
    viewport: i32,
    /// How many boxes the round laid out.
    laid: usize,
    /// How many of them it laid out only to see that there is no room for them: the
    /// line of the settings, when the window is too low for it.
    measured: usize,
}

impl Seen {
    fn entry(&self, entry: u64) -> Option<InView> {
        let mut in_view = self.in_view.iter().copied();
        in_view.find(|shown| shown.entry == entry)
    }
}

/// The calculator in its window, over jobs that report the lines that they are
/// given.
struct Window {
    shell: Shell<Calculator<ControllableBackend>>,
    backend: HeadlessBackend,
    main: SurfaceId,
    aux: CalcAuxSurfaces,
    /// The time of the last key, in nanoseconds.
    time: u64,
    /// How often the window has got the focus.
    focus: u64,
    /// The display list of the last frame.
    frame: Option<DisplayList>,
    /// What each round left since it was last taken.
    seen: Vec<Seen>,
}

impl Window {
    /// A window whose frames are display lists. Its buffer has only the pixels in
    /// the corner where a menu opens, because drawing all of them takes longer than
    /// everything else.
    fn new(tier: FontTier) -> Window {
        Window::with_buffer(tier, PixelSize::new(88, 16).unwrap())
    }

    /// A window that is drawn.
    fn with_pixels(tier: FontTier) -> Window {
        Window::with_buffer(tier, main_surface().unwrap().size)
    }

    fn with_buffer(tier: FontTier, buffer: PixelSize) -> Window {
        let layer = JobLayer::new(ControllableBackend::new(), Box::new(Still));
        let jobs = Jobs::new(layer).unwrap();
        let mut shell = Shell::new(Calculator::new(jobs.session()), jobs);
        let appearance = Appearance::new(ContrastMode::Standard, tier);
        shell.app_mut().set_appearance(appearance);
        let output = headless_backend().unwrap().caps().output();
        let caps = PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output);
        let mut backend = HeadlessBackend::new(caps, resources());
        let request = main_surface().unwrap();
        let (size, small) = (
            request.size,
            SurfaceRequest {
                size: buffer,
                ..request
            },
        );
        let main = backend.create_surface(small).unwrap();
        let event = PlatformEvent::Configure {
            surface: main,
            size,
        };
        backend.inject(event).unwrap();
        let mut window = Window {
            shell,
            backend,
            main,
            aux: CalcAuxSurfaces::new(output),
            time: 0,
            focus: 0,
            frame: None,
            seen: Vec::new(),
        };
        window.focus_in();
        window.settle();
        window
    }

    /// Where and when an event comes now.
    fn stamp(&self) -> Stamp {
        Stamp::new(Epoch::new(1), FocusGen::new(self.focus))
    }

    /// Gives the window the focus, before the next round.
    fn focus_in(&mut self) {
        self.focus += 1;
        let (surface, stamp) = (self.main, self.stamp());
        let event = PlatformEvent::FocusIn { surface, stamp };
        self.backend.inject(event).unwrap();
    }

    /// Takes the focus from the window, before the next round.
    fn focus_out(&mut self) {
        let (surface, stamp) = (self.main, self.stamp());
        let event = PlatformEvent::FocusOut { surface, stamp };
        self.backend.inject(event).unwrap();
    }

    /// Runs rounds until the calculator is idle, as `run_to_idle` does, and
    /// looks at the window after each of them.
    fn settle(&mut self) {
        loop {
            let deadline = self.shell.next_deadline();
            let is_due = |window: &Window| {
                let deadline = window.shell.next_deadline();
                deadline.is_some_and(|deadline| deadline <= MonoTime::from_nanos(window.time))
            };
            let quiet = !self.shell.has_receipts() && !is_due(self);
            let end = self.shell.run_round(&mut self.backend, deadline).unwrap();
            self.look(&end);
            let (shell, backend) = (&mut self.shell, &mut self.backend);
            let moved = step_aux_surfaces(&mut self.aux, shell, backend, self.main, &end);
            let is_done = !moved && !self.shell.has_receipts() && !is_due(self);
            if quiet && end.wait == WaitEnd::Idle && is_done {
                break;
            }
        }
        // The focus is where the selection is, also for assistive technology.
        let tree = self.backend.a11y_tree(self.main).unwrap().unwrap();
        let focused = tree.node(tree.focus()).unwrap();
        let selected = tree
            .nodes()
            .filter(|(_, node)| node.is_selected() == Some(true));
        let selected: Vec<_> = selected.map(|(id, _)| id).collect();
        let role = match self.shell.app().focused_place() {
            FocusPlace::Entry(_) => Role::ListItem,
            FocusPlace::Result => Role::Status,
            _ => Role::TextInput,
        };
        assert_eq!(focused.role(), role);
        if let Some(entry) = self.selected() {
            assert_eq!(selected, [tree.focus()]);
            let name = focused.label().unwrap();
            assert!(name.starts_with(&format!("job {entry}: ")), "{name}");
        } else {
            assert_eq!(selected, []);
        }
        // It learns the place of every entry too, whether it is in view or not: the
        // list has their number, and each entry its place from 0.
        let list = tree.node(find(tree, Role::List, HISTORY_NAME).unwrap());
        let list = list.unwrap();
        assert_eq!(list.size_of_set(), Some(list.children().len()));
        for (position, entry) in list.children().iter().enumerate() {
            let entry = tree.node(*entry).unwrap();
            let place = (entry.position_in_set(), entry.size_of_set());
            assert_eq!(place, (Some(position), None));
        }
    }

    /// Checks the window as the round `end` left it: only entries in view are
    /// laid out and drawn, and the selected one is in view.
    fn look(&mut self, end: &RoundEnd) {
        let Some(tree) = self.shell.runtime().layout(self.main) else {
            return;
        };
        let boxes = tree.boxes();
        let list = boxes.iter().position(|laid| laid.kind.name() == "history");
        let list = list.unwrap();
        let entry_of = |mut at: usize| loop {
            match boxes[at].parent? {
                parent if parent == list => return Some(at),
                parent => at = parent,
            }
        };
        let viewport = boxes[list].size.height().units();
        let mut seen = Seen {
            selected: self.selected(),
            in_view: Vec::new(),
            viewport,
            laid: 0,
            measured: 0,
        };
        for (at, laid) in boxes.iter().enumerate() {
            let Some(entry) = entry_of(at) else {
                continue;
            };
            assert_eq!(laid.skipped, boxes[entry].skipped);
            if laid.skipped {
                assert!(laid.text.is_none() && laid.size == Default::default());
                continue;
            }
            if at == entry {
                let (top, height) = (laid.position.y.units(), laid.size.height().units());
                assert!(top < viewport && top + height > 0, "{laid:?}");
                seen.in_view.push(InView {
                    entry: laid.key.get(),
                    top,
                    height,
                    boxes: 0,
                });
            }
            // The boxes are in preorder.
            seen.in_view.last_mut().unwrap().boxes += 1;
        }
        let record = end.output.record.lines();
        let laid = record.iter().find_map(|line| {
            let line = line.strip_prefix(&format!("layout surface {} ", self.main.get()))?;
            line.split(' ').nth(3)?.parse().ok()
        });
        seen.laid = laid.unwrap_or(0);
        let mut settings = boxes
            .iter()
            .filter(|laid| laid.kind.name() == "settings-line");
        if settings.any(|laid| laid.skipped) {
            seen.measured = seen.laid.min(1);
        }
        // An entry takes whole pixels, and the list moves by them.
        let whole = |length: i32| (length + PIXEL - 1).div_euclid(PIXEL) * PIXEL;
        let tokens = Tokens::for_appearance(self.shell.app().appearance());
        for pair in seen.in_view.windows(2) {
            let below = pair[1].top - pair[0].top - whole(pair[0].height);
            assert_eq!(below, whole(tokens.space(Space::Xs).units()), "{seen:?}");
        }
        // A selected entry is whole in the list, or it fills the list.
        if let Some(selected) = seen.selected {
            let entry = seen.entry(selected);
            let entry =
                entry.unwrap_or_else(|| panic!("the selected entry is not in view: {seen:?}"));
            let is_whole = entry.top >= 0 && entry.bottom() <= viewport;
            let end = entry.top + whole(entry.height);
            let fills = entry.top <= 0 && end > viewport - PIXEL;
            assert!(is_whole || fills, "{seen:?}");
        }
        // The list draws a group for an entry in view, unless only the margin of
        // the entry is, and nothing else.
        for (_, frame, _) in end.output.frames.iter().filter(|(on, ..)| *on == self.main) {
            self.frame = Some(frame.clone());
            let place = Rect::new(boxes[list].position, boxes[list].size);
            let mut depth = None;
            let mut groups = Vec::new();
            let mut grounds = Vec::new();
            let mut frames = Vec::new();
            for command in frame.commands() {
                match (command, &mut depth) {
                    (Drawn::PushClip { rect, .. }, None) if *rect == place => depth = Some(0),
                    (Drawn::PushClip { rect, .. }, Some(depth)) => {
                        if *depth == 0 {
                            groups.push(*rect);
                        }
                        *depth += 1;
                    }
                    (Drawn::FillRect { rect, color }, Some(1)) => {
                        assert_eq!(*color, tokens.color(ColorToken::Selection));
                        assert_eq!(rect.size(), groups.last().unwrap().size());
                        grounds.push(*groups.last().unwrap());
                    }
                    (Drawn::StrokePath { color, .. }, Some(1)) => {
                        assert_eq!(*color, tokens.color(ColorToken::FocusRing));
                        frames.push(*groups.last().unwrap());
                    }
                    (Drawn::PopClip, Some(0)) => break,
                    (Drawn::PopClip, Some(depth)) => *depth -= 1,
                    (_, Some(0)) => panic!("the list itself draws {command:?}"),
                    _ => {}
                }
            }
            assert!(depth.is_some() || seen.in_view.is_empty(), "{seen:?}");
            // What an entry draws itself is a group before that of its lines.
            let entries = groups.len() - grounds.len();
            assert!(entries <= seen.in_view.len(), "{groups:?} for {seen:?}");
            // The selected entry has the ground of what is selected, all of it, and
            // a frame, and no other entry has them.
            let selected = boxes
                .iter()
                .filter(|laid| laid.parent == Some(list) && Some(laid.key.get()) == seen.selected);
            let selected: Vec<_> = selected
                .map(|laid| Rect::new(laid.position, laid.size))
                .collect();
            assert_eq!(grounds, selected);
            assert_eq!(frames, selected);
        }
        // An entry is as high as its lines with a margin around them.
        for (at, laid) in boxes.iter().enumerate() {
            if laid.parent != Some(list) || laid.skipped {
                continue;
            }
            let lines = boxes.iter().filter(|line| line.parent == Some(at));
            let bottom = lines.map(|line| line.position.y.units() + line.size.height().units());
            let margin = 2 * PIXEL;
            assert_eq!(laid.size.height().units(), bottom.max().unwrap() + margin);
        }
        self.seen.push(seen);
    }

    fn selected(&self) -> Option<u64> {
        let selected = self.shell.app().focused_history_entry();
        selected.map(|id| id.first().get())
    }

    /// Gives the calculator all of `keys` in one round.
    fn together(&mut self, keys: &[Press]) {
        keys.iter().for_each(|key| self.key(*key, KeyAction::Press));
        self.settle();
    }

    /// Presses `key` and holds it for `times` repeats, each in a round of its own.
    fn hold(&mut self, key: Press, times: usize) {
        self.press(key);
        for _ in 0..times {
            self.key(key, KeyAction::Repeat);
            self.settle();
        }
        self.key(key, KeyAction::Release);
        self.settle();
    }

    /// Queues the event `action` of a key for the next round.
    fn key(&mut self, (meaning, mods): Press, action: KeyAction) {
        self.time += 1_000_000;
        // Backspace is another key than those before it, and can be held alone.
        let usage = match meaning {
            KeyMeaning::Named(NamedKey::DELETE) => 0x2a,
            _ => 0x51,
        };
        let event = KeyEvent {
            usage: HidUsage::new(0x07, usage),
            meaning,
            mods: ModSet::from_bits(mods),
            action,
            time: MonoTime::from_nanos(self.time),
            synthetic: false,
        };
        self.backend.advance_to(event.time).unwrap();
        let key = PlatformEvent::Key {
            surface: self.main,
            stamp: self.stamp(),
            event,
        };
        self.backend.inject(key).unwrap();
    }

    /// The text in the clipboard.
    fn clipboard(&mut self) -> String {
        let text = self.backend.get_clipboard(self.main, "text/plain");
        String::from_utf8(text.unwrap().unwrap().bytes).unwrap()
    }

    fn press(&mut self, key: Press) {
        self.together(&[key]);
    }

    /// Presses `key` until the selected entry is no longer selected. At the largest
    /// size one of two lines is higher than the list too, so that takes two steps.
    fn leave(&mut self, key: Press) {
        let entry = self.selected();
        for _ in 0..3 {
            self.press(key);
            if self.selected() != entry {
                return;
            }
        }
        panic!("{entry:?} stays selected");
    }

    /// Gives the calculator the command `id`, as a menu does.
    fn command(&mut self, id: CommandId) {
        let time = MonoTime::from_nanos(self.time);
        let command = Command { id, text: None };
        assert!(self.shell.dispatch_command(&command, time), "{id}");
        self.settle();
    }

    /// Opens the context menu and chooses the command `id` in it. The selected
    /// entry stays selected as long as the menu is open.
    fn choose(&mut self, id: CommandId) {
        let is_it = |item: &MenuItem| matches!(item, MenuItem::Action(state) if state.id == id);
        let has_it = |item: &MenuItem| match item {
            MenuItem::Submenu { items, .. } => items.iter().any(is_it),
            item => is_it(item),
        };
        let selected = self.selected();
        self.command(OPEN_CONTEXT_MENU);
        let menu = self.shell.app().active_menu().unwrap().open().model();
        let rows = menu.items().iter().filter(|item| !item.is_separator());
        let rows: Vec<_> = rows.cloned().collect();
        let row = rows.iter().position(has_it).unwrap();
        (0..row).for_each(|_| self.command(MENU_NEXT));
        if let MenuItem::Submenu { items, .. } = &rows[row] {
            self.command(MENU_OPEN_SUBMENU);
            let row = items.iter().position(is_it).unwrap();
            (0..row).for_each(|_| self.command(MENU_NEXT));
        }
        assert_eq!(self.selected(), selected);
        self.command(MENU_ACTIVATE);
        assert!(self.shell.app().active_menu().is_none(), "{id}");
    }

    /// Opens the command palette and chooses the command `id` in it, which has the
    /// same state there as in the menu. The selected entry stays selected as long as
    /// the palette is open.
    fn choose_in_palette(&mut self, id: CommandId) {
        let selected = self.selected();
        let of_menu = |window: &Window| {
            let states = window.shell.app().command_states(KeyMapProfile::Host);
            states.into_iter().find(|state| state.id == id)
        };
        let expected = of_menu(self);
        self.command(OPEN_COMMAND_PALETTE);
        let matches = self.shell.app().active_palette().unwrap().open().matches();
        let row = matches.iter().position(|found| found.state.id == id);
        let row = row.unwrap();
        assert_eq!(Some(&matches[row].state), expected.as_ref());
        (0..row).for_each(|_| self.command(MENU_NEXT));
        assert_eq!(self.selected(), selected);
        self.command(MENU_ACTIVATE);
        assert!(self.shell.app().active_palette().is_none(), "{id}");
    }

    /// Submits `line` in the place of the line before. Its job reports the
    /// output line of kind `head` with the fields `rest`.
    fn submit(&mut self, (line, head, rest): Case) {
        self.submit_gated((line, head, rest), None);
    }

    /// The same, but the job waits at `gate` until it is released.
    fn submit_gated(&mut self, case: Case, gate: Option<Gate>) {
        self.enter(case, gate);
        self.press(EXECUTE);
    }

    /// Types what [`submit_gated`](Window::submit_gated) submits.
    fn enter(&mut self, (line, head, rest): Case, gate: Option<Gate>) {
        let mut keys = vec![(KeyMeaning::Char('a'), CTRL)];
        keys.extend(line.chars().map(|char| (KeyMeaning::Char(char), 0)));
        // The backend holds only so many events.
        keys.chunks(500).for_each(|keys| self.together(keys));
        let source = self.shell.app().scratchpad().versions().source.get();
        let jobs = self.shell.port_mut().layer_mut().controllable();
        let mut plan = outcome(source, head, rest);
        if let Some(gate) = gate {
            plan = plan.gate(gate, Release::Manual);
        }
        jobs.plan(jobs.received(), plan);
    }

    /// The color of each run of glyphs that the list of the history drew in the
    /// last frame.
    fn colors(&self) -> Vec<Color> {
        let commands = self.list_commands();
        let colors = commands.filter_map(|command| match command {
            Drawn::Glyphs { color, .. } => Some(*color),
            _ => None,
        });
        colors.collect()
    }

    /// What was drawn in the last frame from the list of the history on.
    fn list_commands(&self) -> impl Iterator<Item = &Drawn> {
        let tree = self.shell.runtime().layout(self.main).unwrap();
        let list = tree
            .boxes()
            .iter()
            .find(|laid| laid.kind.name() == "history");
        let list = list.unwrap();
        let place = Rect::new(list.position, list.size);
        let commands = self.frame.as_ref().unwrap().commands().iter();
        commands.skip_while(
            move |command| !matches!(command, Drawn::PushClip { rect, .. } if *rect == place),
        )
    }

    /// What the list of the history drew in the last frame: the size of the font
    /// of each run of glyphs in it, in 1/64 pixel, with how many glyphs it has,
    /// and the lines of fractions.
    fn drawn(&self) -> (Vec<(i32, usize)>, usize) {
        let (mut runs, mut bars) = (Vec::new(), 0);
        for command in self.list_commands() {
            match command {
                Drawn::Glyphs { size, glyphs, .. } => runs.push((size.units(), glyphs.len())),
                Drawn::FillRect { rect, .. } if rect.size().height().units() < 2 * PIXEL => {
                    bars += 1;
                }
                _ => {}
            }
        }
        (runs, bars)
    }

    /// Lets the job of submission order `order` pass `gate`.
    fn release(&mut self, order: usize, gate: Gate) {
        let jobs = self.shell.port_mut().layer_mut().controllable();
        jobs.release(order, gate);
        self.settle();
    }

    /// The pixels of the window.
    fn pixels(&self) -> Vec<u8> {
        let shown = self.backend.read_back(self.main).unwrap().unwrap();
        shown.bytes.to_vec()
    }

    /// What the last round left.
    fn last(&self) -> Seen {
        self.seen.last().unwrap().clone()
    }

    /// What the window says below the input line, in the order of the window.
    fn notes(&self) -> Vec<String> {
        let tree = self.backend.a11y_tree(self.main).unwrap().unwrap();
        let window = tree.node(tree.root()).unwrap();
        let children = window.children().iter().filter_map(|id| tree.node(*id));
        let labels = children.filter(|node| node.role() == Role::Label);
        let text = |node: &Node| node.label().or(node.value()).unwrap().to_string();
        labels.map(text).collect()
    }

    /// The operation and the text that the input line holds.
    fn calculation(&self) -> [String; 2] {
        let [operation, line] = &self.shell.app().record()[..2] else {
            panic!("a record has two lines");
        };
        let (line, _) = line.split_once(" cursor ").unwrap();
        [operation.clone(), line.to_string()]
    }

    /// Shows the window in the language `locale`.
    fn speak(&mut self, locale: Locale) {
        self.shell.app_mut().set_locale(locale);
        self.shell.runtime_mut().mark_view_dirty();
        self.settle();
    }

    /// The numbers of the entries, the newest first.
    fn entries(&self) -> Vec<u64> {
        let history = self.shell.app().scratchpad().history();
        history
            .iter()
            .rev()
            .map(|entry| entry.id().first().get())
            .collect()
    }

    /// The items of the menu that a key opens now, without its submenus.
    fn menu(&self) -> Vec<CommandState> {
        let menu = self.shell.app().context_menu_model(KeyMapProfile::Host);
        actions(menu.items()).collect()
    }

    /// The name of the command `id` in that menu, or why it cannot run.
    fn item(&self, id: CommandId) -> String {
        let menu = self.menu();
        let state = menu.iter().find(|state| state.id == id).unwrap();
        let reason = state.reason.clone().unwrap_or_default();
        if state.enabled {
            state.label.clone()
        } else {
            reason
        }
    }

    /// The text that the input line holds, with its cursor.
    fn line(&self) -> String {
        self.shell.app().record()[1].clone()
    }
}

/// The plan of a job for the line of version `source` that ends with the outcome
/// `head` and `rest`.
fn outcome(source: u64, head: &str, rest: &str) -> Plan {
    let line = format!("{head}\t{source}\t0\t0\t{rest}\n");
    Plan::new().request(RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(line.into_bytes()),
        EchoedVersions::new(source, 0, 0),
    ))
}

/// The states of the commands among `items`, without those of submenus.
fn actions(items: &[MenuItem]) -> impl Iterator<Item = CommandState> {
    items.iter().filter_map(|item| match item {
        MenuItem::Action(state) => Some(state.clone()),
        _ => None,
    })
}

/// A line, and the kind and the fields of the output line that its job reports.
type Case = (&'static str, &'static str, &'static str);
/// The runs of glyphs of an entry: the size of the font and the number of glyphs.
type Runs<'a> = &'a [(i32, usize)];

/// Entries of different heights: of one line and of more, with fractions in the
/// formula, in the value and in neither, with conditions, and without a value.
const MIXED: [Case; 8] = [
    ("7", "value", "7"),
    ("1/2", "value", "1/2"),
    ("x^2/x", "answer", "function-value\tx\tx != 0\t-"),
    (
        "log(x)",
        "answer",
        "function-value\tlog(x)\tand(x > 0, x != 1, x != 2)\tx: real",
    ),
    ("1/0", "error", "DivisionByZero\t0..3\t-\t-\t-\t-\tm"),
    ("2^x", "value", "2^x"),
    ("sin(1)", "state", "Undecided"),
    ("1/x/x/x", "value", "1/(1 + 1/(1 + 1/(1 + x)))"),
];

/// A result with a condition of twelve parts, each of them on a line, which is
/// higher than the window at every font size.
const TALL: Case = (
    "log(x)",
    "answer",
    "function-value\tlog(x)\tand(a != 0, b != 0, c != 0, d != 0, f != 0, g != 0, h != 0, \
     k != 0, m != 0, n != 0, p != 0, q != 0)\t-",
);

/// The entries that are in view in `now` and were not in `before`, as the boxes
/// that they have together.
fn come_into_view(before: &Seen, now: &Seen) -> usize {
    let new = now.in_view.iter();
    let new = new.filter(|shown| before.entry(shown.entry).is_none());
    new.map(|shown| shown.boxes).sum()
}

#[test]
fn every_entry_can_be_selected_and_up_goes_back_to_the_line_as_it_was() {
    let mut window = Window::with_pixels(FontTier::Standard);
    let count = u64::try_from(MAX_HISTORY_ENTRIES).unwrap();
    for case in MIXED.iter().cycle().take(MAX_HISTORY_ENTRIES) {
        window.submit(*case);
    }
    let start = window.last();
    assert_eq!(start.selected, None);
    assert!(start.in_view.len() < MAX_HISTORY_ENTRIES / 4);
    let pixels = window.pixels();
    window.seen = vec![start.clone()];

    // Down selects them from the newest to the oldest, where it stays.
    let mut selected = Vec::new();
    while window.selected() != Some(1) || window.last().entry(1).unwrap().bottom() > start.viewport
    {
        window.press(DOWN);
        selected.push(window.selected());
    }
    selected.dedup();
    let order: Vec<_> = (1..=count).rev().map(Some).collect();
    assert_eq!(selected, order);
    let oldest = window.last();
    window.press(DOWN);
    assert_eq!(window.selected(), Some(1));
    assert_eq!(window.last().in_view, oldest.in_view);
    // Up selects them the other way around, and goes back to the line.
    let mut selected = Vec::new();
    while window.selected().is_some() {
        window.press(UP);
        selected.push(window.selected());
    }
    selected.dedup();
    let order: Vec<_> = (1..=count).map(Some).chain([None]).collect();
    assert_eq!(selected[..], order[usize::from(selected[0] != Some(1))..]);
    assert_eq!(window.last().in_view, start.in_view);
    assert!(window.pixels() == pixels, "the window is not as it was");

    // Each step laid out at most the list and the entries that it brought into
    // view, and the line of an error, which has another color when it is selected.
    for pair in window.seen.windows(2) {
        let new = come_into_view(&pair[0], &pair[1]);
        assert!(pair[1].laid - pair[1].measured <= new + 2, "{pair:#?}");
    }
    // Up in the line does nothing.
    window.press(UP);
    assert_eq!(window.selected(), None);
    assert_eq!(window.last().in_view, start.in_view);
}

#[test]
fn a_step_lays_out_no_more_entries_than_it_shows() {
    for tier in [FontTier::Standard, FontTier::Double] {
        let mut window = Window::new(tier);
        for case in MIXED {
            window.submit(case);
        }
        for step in [SCROLL_DOWN, SCROLL_UP, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP] {
            window.seen = vec![window.last()];
            let mut before = None;
            while before != Some(window.last().in_view) {
                before = Some(window.last().in_view);
                window.command(step);
            }
            for pair in window.seen.windows(2) {
                let new = come_into_view(&pair[0], &pair[1]);
                let laid = pair[1].laid - pair[1].measured;
                assert!(laid <= new + 1, "{tier:?}: {pair:#?}");
            }
            // It came to the other end of the history.
            let Seen {
                in_view, viewport, ..
            } = window.last();
            if let SCROLL_DOWN | SCROLL_PAGE_DOWN = step {
                let last = in_view.last().unwrap();
                assert!(last.entry == 1 && last.bottom() <= viewport, "{last:?}");
            } else {
                assert_eq!((in_view[0].entry, in_view[0].top), (8, 0));
            }
        }
    }
}

#[test]
fn an_entry_higher_than_the_list_scrolls_to_its_end_before_the_next_one() {
    for tier in FontTier::ALL {
        let mut window = Window::new(tier);
        window.submit(("1", "value", "1"));
        window.submit(TALL);
        window.submit(("3", "value", "3"));
        // From above its beginning comes first, and then the rest in steps.
        window.press(DOWN);
        assert_eq!(window.selected(), Some(3));
        window.leave(DOWN);
        let mut tops = Vec::new();
        while window.selected() == Some(2) {
            let Seen { viewport, .. } = window.last();
            let entry = window.last().entry(2).unwrap();
            assert!(entry.height > viewport, "{tier:?}: {entry:?} in {viewport}");
            tops.push((entry.top, entry.bottom() <= viewport));
            window.press(DOWN);
        }
        assert_eq!(window.selected(), Some(1), "{tier:?}");
        assert_eq!(tops[0], (0, false), "{tier:?}");
        assert!(tops.is_sorted_by(|a, b| a.0 > b.0), "{tier:?}: {tops:?}");
        // The key that shows its end is the last one before the next entry.
        let ends = tops.iter().filter(|(_, is_end)| *is_end).count();
        assert!(ends == 1 && tops.last().unwrap().1, "{tier:?}: {tops:?}");

        // From below its end comes first.
        window.leave(UP);
        let mut tops = Vec::new();
        while window.selected() == Some(2) {
            let entry = window.last().entry(2).unwrap();
            tops.push((entry.top, entry.bottom() <= window.last().viewport));
            window.press(UP);
        }
        assert_eq!(window.selected(), Some(3), "{tier:?}");
        assert!(tops[0].1, "{tier:?}: {tops:?}");
        assert!(tops.is_sorted_by(|a, b| a.0 < b.0), "{tier:?}: {tops:?}");
        assert_eq!(tops.last().unwrap().0, 0, "{tier:?}");

        // Without a selection the page keys reach its end as well.
        window.leave(UP);
        assert_eq!(window.selected(), None);
        window.command(SCROLL_PAGE_UP);
        assert_eq!(window.last().in_view[0].top, 0);
        let mut seen = 0;
        loop {
            if let Some(entry) = window.last().entry(2) {
                assert!(-entry.top <= seen, "{tier:?}: a part never was in view");
                seen = window.last().viewport - entry.top;
            }
            if window.last().entry(1).is_some() {
                break;
            }
            window.press(PAGE_DOWN);
            assert_eq!(window.selected(), None);
        }
    }
}

#[test]
fn a_new_entry_shows_at_the_top_and_leaves_the_others_in_place_when_scrolled() {
    let mut window = Window::new(FontTier::Standard);
    for case in MIXED {
        window.submit(case);
    }
    // At the top it comes into view, first while it waits and then with its
    // value, which is higher.
    window.submit_gated(MIXED[7], Some(Gate::Finished));
    let waiting = window.last().in_view[0];
    assert_eq!((waiting.entry, waiting.top), (9, 0));
    window.release(8, Gate::Finished);
    let ended = window.last().in_view[0];
    assert_eq!((ended.entry, ended.top), (9, 0));
    assert!(ended.height > waiting.height);

    // Below the top the first entry in view stays where it is.
    for _ in 0..4 {
        window.command(SCROLL_DOWN);
    }
    let first = window.last().in_view[0];
    assert!(first.top < 0 || first.entry < 9, "{first:?}");
    window.seen.clear();
    window.submit_gated(TALL, Some(Gate::Finished));
    window.release(9, Gate::Finished);
    window.submit(("5", "value", "5"));
    for seen in &window.seen {
        assert_eq!(seen.in_view[0], first);
    }
    // They are above it.
    while window.last().in_view[0].top != 0 || window.last().in_view[0].entry != 11 {
        window.press(PAGE_UP);
    }
}

#[test]
fn the_selected_entry_stays_in_view_when_others_grow_and_when_the_text_does() {
    let mut window = Window::new(FontTier::Standard);
    for case in &MIXED[..5] {
        window.submit(*case);
    }
    window.submit_gated(TALL, Some(Gate::Finished));
    window.submit_gated(MIXED[7], Some(Gate::Finished));
    for _ in 0..4 {
        window.press(DOWN);
    }
    assert_eq!(window.selected(), Some(4));
    // `look` checks after every round that it is in view.
    window.seen.clear();
    for job in [5, 6] {
        window.release(job, Gate::Finished);
    }
    for tier in FontTier::ALL.into_iter().chain([FontTier::Standard]) {
        for contrast in [ContrastMode::HighContrast, ContrastMode::Standard] {
            let appearance = Appearance::new(contrast, tier);
            window.shell.app_mut().set_appearance(appearance);
            window.shell.runtime_mut().mark_view_dirty();
            window.settle();
        }
    }
    assert!(window.seen.len() > 10);
    assert!(window.seen.iter().all(|seen| seen.selected == Some(4)));
}

/// What the accessibility tree says of the entry in view at the top: its name,
/// and the role and the text of each of its lines.
fn described(window: &Window) -> (String, Vec<(Role, String)>) {
    let tree = window.backend.a11y_tree(window.main).unwrap().unwrap();
    let list = find(tree, Role::List, HISTORY_NAME).unwrap();
    let entry = tree.node(list).unwrap().children()[0];
    let entry = tree.node(entry).unwrap();
    assert_eq!(entry.role(), Role::ListItem);
    let lines = entry.children().iter().map(|line| {
        let line = tree.node(*line).unwrap();
        let text = line.value().or(line.label()).unwrap();
        (line.role(), text.to_string())
    });
    (entry.label().unwrap().to_string(), lines.collect())
}

#[test]
fn assistive_technology_learns_what_every_entry_is_and_where() {
    let mut window = Window::new(FontTier::Standard);
    (0..MIXED.len()).for_each(|n| window.submit(MIXED[n]));
    // What is asked is too long for the name of its entry, then what comes back, and
    // then both. The name has the beginning of each of them all the same.
    let long: &str = vec!["x"; 300].join(" + ").leak();
    for (line, value) in [(long, "7"), ("7", long), (long, long)] {
        window.submit((line, "value", value));
    }
    window.press(DOWN);
    window.press(DOWN);

    let shown = window.shell.app().scratchpad().history();
    let ids: Vec<u64> = shown
        .iter()
        .rev()
        .map(|entry| entry.id().first().get())
        .collect();
    let tree = window.backend.a11y_tree(window.main).unwrap().unwrap();
    let list = find(tree, Role::List, HISTORY_NAME).unwrap();
    let entries = tree.node(list).unwrap().children();
    assert_eq!(entries.len(), ids.len());
    let mut without_place = 0;
    for ((position, id), entry) in ids.iter().enumerate().zip(entries) {
        let entry = tree.node(*entry).unwrap();
        let name = entry.label().unwrap();
        assert_eq!(entry.role(), Role::ListItem, "{name}");
        assert!(name.starts_with(&format!("job {id}: eval ")), "{name}");
        assert!(name.contains(" => "), "{name}");
        assert_eq!(entry.position_in_set(), Some(position), "{name}");
        assert_eq!(entry.is_selected(), Some(position == 1), "{name}");
        // An entry that is not in view is there too, but it has no place.
        let is_in_view = window.seen.last().unwrap().entry(*id).is_some();
        assert_eq!(entry.bounds().is_some(), is_in_view, "{name}");
        without_place += usize::from(!is_in_view);
        // Each formula, value and condition, and each line of text, has its own name.
        assert!(entry.children().len() >= 2, "{name}");
        for line in entry.children() {
            let line = tree.node(*line).unwrap();
            assert!(matches!(line.role(), Role::Math | Role::Label), "{name}");
            let text = line.value().or(line.label());
            assert!(text.is_some_and(|text| !text.is_empty()), "{name}");
        }
    }
    assert!(without_place > 0);

    let name = |position: usize| {
        let entry = tree.node(entries[position]).unwrap();
        let (asked, outcome) = entry.label().unwrap().split_once(" => ").unwrap();
        (asked.to_string(), outcome.to_string())
    };
    // The third from the top is the first of the three.
    let [both, value, line] = [0, 1, 2].map(name);
    let is_cut = |text: &str| text.contains(" + x") && text.ends_with(" bytes)");
    assert!(is_cut(&line.0) && line.1.ends_with("): 7"), "{line:?}");
    assert!(
        value.0.ends_with(": eval 7") && is_cut(&value.1),
        "{value:?}"
    );
    assert!(is_cut(&both.0) && is_cut(&both.1), "{both:?}");
    // The formula itself has its whole text.
    let entry = tree.node(entries[2]).unwrap();
    let formula = tree.node(entry.children()[0]).unwrap();
    assert_eq!(formula.value().or(formula.label()), Some(long));
}

#[test]
fn an_entry_shows_its_operation_its_formula_and_what_became_of_it() {
    // Each operation with a line, the name above its formula, and the value.
    // After the sign `=` stands only a value that equals the formula.
    type Shown = (CommandId, Case, &'static str, &'static str);
    let operations: [Shown; 7] = [
        (OP_EVAL, ("1/2", "value", "1/2"), "", "= 1/2"),
        (OP_DIFF, ("x^2", "value", "2*x"), "Differentiate x", "2*x"),
        (
            OP_ROOTS,
            ("x", "answer", "roots\troot(x, 0)\t-\t-"),
            "Find Roots in x",
            "root(x, 0)",
        ),
        (
            OP_FACTOR,
            ("2*x", "value", "2*(x + 1)"),
            "Factor in x",
            "= 2*(x + 1)",
        ),
        (OP_EXPAND, ("x*x", "value", "x^2"), "Expand in x", "= x^2"),
        (
            OP_FEXPR,
            ("x", "answer", "function-value\tx\t-\t-"),
            "Show Condition",
            "= x",
        ),
        (
            OP_INEQ,
            ("x>1", "answer", "real-set\tIoi(1)\t-\t-"),
            "Solve Inequality in x",
            "Ioi(1)",
        ),
    ];
    let mut window = Window::new(FontTier::Standard);
    let math = |text: &str| (Role::Math, text.to_string());
    let label = |text: &str| (Role::Label, text.to_string());
    for (operation, case, name, value) in operations {
        window.command(operation);
        window.submit(case);
        let (_, lines) = described(&window);
        // The roots are written as text, which has no two dimensions.
        let value = match operation {
            OP_ROOTS => label(value),
            _ => math(value),
        };
        match &lines[..] {
            [line, last] => assert_eq!((name, &value), ("", last), "{operation}: {line:?}"),
            [first, line, last] => {
                assert_eq!((first, last), (&label(name), &value), "{operation}");
                assert_eq!(line.0, Role::Math);
            }
            _ => panic!("{operation}: {lines:?}"),
        }
    }

    window.command(OP_EVAL);
    let outcomes: [(Case, &[(Role, String)]); 5] = [
        (MIXED[2], &[math("= x"), math("if x != 0")]),
        (
            MIXED[3],
            &[
                math("= log(x)"),
                math("if x > 0 and x != 1 and x != 2 assuming x: real"),
            ],
        ),
        (
            MIXED[4],
            &[label(
                "error (source 30, settings 0): DivisionByZero at items 0..3",
            )],
        ),
        (
            MIXED[6],
            &[label("state (source 36, settings 0): Undecided")],
        ),
        (MIXED[7], &[math("= 1/(1 + 1/(1 + 1/(1 + x)))")]),
    ];
    for (case, expected) in outcomes {
        window.submit(case);
        let (name, lines) = described(&window);
        assert_eq!(lines[1..], *expected, "{name}");
    }
    window.submit_gated(MIXED[1], Some(Gate::Finished));
    let (name, lines) = described(&window);
    assert_eq!(name, "job 13: eval 1/2 => pending");
    assert_eq!(lines, [math("1/2"), label("pending")]);
}

#[test]
fn the_formulas_of_an_entry_are_set_in_two_dimensions_and_not_written_as_text() {
    const SUM: &str = "x^9 + x^8 + x^7 + x^6 + x^5 + x^4 + x^3 + x^2 + x + 1";
    // The runs of glyphs, those of the formula first, each with the size of its
    // font, and the lines of the fractions. What is raised or is in a fraction in
    // a fraction is smaller.
    let [large, small, smaller] = [1024, 737, 594];
    let expected: [(Case, Runs<'_>, usize); 7] = [
        (("1", "value", "1"), &[(large, 1), (large, 2)], 0),
        (("1/2", "value", "1/2"), &[(large, 2), (large, 3)], 2),
        (
            ("x^2", "value", "x^2"),
            &[(large, 1), (small, 1), (large, 2), (small, 1)],
            0,
        ),
        (
            ("x^2", "value", "1/x^3 + 1/x^4"),
            &[(large, 1), (small, 1), (large, 6), (small, 2)],
            2,
        ),
        (
            MIXED[7],
            &[
                (large, 1),
                (small, 1),
                (smaller, 2),
                (large, 4),
                (small, 3),
                (smaller, 4),
            ],
            6,
        ),
        // Of sums as long as these nothing is left out.
        (
            ("1", "value", SUM),
            &[(large, 1), (large, 20), (small, 8)],
            0,
        ),
        (("1", "value", TWENTY), &[(large, 1), (large, 60)], 20),
    ];
    for (case, runs, lines) in expected {
        let mut window = Window::new(FontTier::Standard);
        window.submit(case);
        // Of the highest entry both formulas are in view, at least in part, two steps
        // down.
        if case == MIXED[7] {
            window.command(SCROLL_DOWN);
            window.command(SCROLL_DOWN);
        }
        assert_eq!(window.drawn(), (runs.to_vec(), lines), "{case:?}");
    }
}

/// A sum of twenty fractions.
const TWENTY: &str = "1/a + 1/b + 1/c + 1/d + 1/f + 1/g + 1/h + 1/k + 1/m + 1/n \
                      + 1/p + 1/q + 1/r + 1/s + 1/t + 1/u + 1/v + 1/w + 1/x + 1/y";

#[test]
fn what_an_entry_shows_follows_the_selection_and_the_language() {
    let mut window = Window::new(FontTier::Standard);
    let [text, error] = {
        let tokens = Tokens::for_appearance(window.shell.app().appearance());
        [ColorToken::Text, ColorToken::Error].map(|token| tokens.color(token))
    };
    window.submit(MIXED[4]);
    let colors = window.colors();
    assert!(colors.contains(&text) && colors.contains(&error));
    // The color of an error cannot be read on the ground of what is selected.
    window.press(DOWN);
    assert!(window.selected().is_some());
    assert_eq!(window.colors(), vec![text; colors.len()]);
    window.press(UP);
    assert_eq!(window.colors(), colors);

    window.submit(MIXED[2]);
    for (locale, condition) in [(Locale::De, "wenn x != 0"), (Locale::En, "if x != 0")] {
        window.speak(locale);
        let (_, lines) = described(&window);
        assert_eq!(lines.last().unwrap().1, condition);
    }
}

#[test]
fn a_page_leaves_the_selection_and_down_selects_the_first_entry_in_view() {
    let mut window = Window::new(FontTier::Standard);
    for case in MIXED {
        window.submit(case);
    }
    for pages in 0.. {
        window.together(&[PAGE_UP; 8]);
        (0..pages).for_each(|_| window.press(PAGE_DOWN));
        let Seen {
            in_view, viewport, ..
        } = window.last();
        // The first one can be in view in part, and comes into view as a whole.
        window.press(DOWN);
        assert_eq!(window.selected(), Some(in_view[0].entry));
        window.press(PAGE_DOWN);
        assert_eq!(window.selected(), None);
        let first = window.last().in_view[0].entry;
        window.press(DOWN);
        assert_eq!(window.selected(), Some(first));
        let last = in_view.last().unwrap();
        if last.entry == 1 && last.bottom() <= viewport {
            assert!(pages > 2 && in_view[0].entry < 6, "{pages} {in_view:?}");
            break;
        }
    }
}

#[test]
fn a_key_that_leads_to_an_entry_that_has_left_the_history_selects_none() {
    let mut window = Window::new(FontTier::Standard);
    for case in MIXED.iter().cycle().take(MAX_HISTORY_ENTRIES) {
        window.submit(*case);
    }
    // The oldest entry makes room for a new one in the round after the key that
    // submits it, in which the focus comes to it.
    window.enter(MIXED[0], None);
    window.together(&[EXECUTE, PREVIOUS]);
    assert_eq!(window.selected(), None);
    window.press(PREVIOUS);
    assert_eq!(window.selected(), Some(2));
}

#[test]
fn what_is_typed_with_an_entry_selected_goes_on_in_the_line() {
    let mut window = Window::new(FontTier::Standard);
    window.submit(MIXED[0]);
    let line = window.line();
    window.press(DOWN);
    assert!(window.selected().is_some());
    window.press((KeyMeaning::Char('1'), 0));
    assert_eq!(window.selected(), None);
    assert_ne!(window.line(), line);
    // It is one more edit of the line, which one step takes back.
    window.press((KeyMeaning::Char('z'), CTRL));
    assert_eq!(window.line(), line);
}

/// Two windows with the same history. One is given the keys of a step in one round,
/// and the other in rounds of their own, and both go on from there.
struct Twins([Window; 2]);

impl Twins {
    fn new() -> Twins {
        Twins([(); 2].map(|()| Window::new(FontTier::Standard)))
    }

    /// Submits `cases` when the history has fewer than `least` entries.
    fn fill(&mut self, least: usize, cases: &[Case]) {
        for window in &mut self.0 {
            if window.shell.app().scratchpad().history().len() < least {
                cases.iter().for_each(|case| window.submit(*case));
            }
        }
    }

    /// Gives every job that keys have submitted the value 7, which ends it. Only a
    /// few jobs can run, and while they do, what is submitted next is refused.
    fn end_jobs(&mut self) {
        for window in &mut self.0 {
            let jobs = window.shell.port_mut().layer_mut().controllable();
            for order in 0..jobs.received() {
                let source = jobs.request(order).unwrap().versions().source.get();
                jobs.plan(order, outcome(source, "value", "7"));
            }
            window.settle();
        }
    }

    /// Gives both windows the keys `keys` in one round.
    fn both(&mut self, keys: &[Press]) {
        self.0.iter_mut().for_each(|window| window.together(keys));
    }

    /// The number of jobs that run, which is the same in both windows.
    fn live_jobs(&mut self) -> usize {
        let live = |window: &mut Window| window.shell.port_mut().layer_mut().live_jobs();
        let [together, apart] = self.0.each_mut().map(live);
        assert_eq!(together, apart);
        together
    }

    /// Gives both windows the keys `start` in one round and then `keys`, and
    /// compares everything that the calculator says of itself.
    ///
    /// The keys have entries to go to and to change, and what they submit is
    /// accepted: no job runs before them, none ends between them, and there is
    /// still a place for another one behind them.
    fn step(&mut self, start: &[Press], keys: &[Press]) {
        for window in &self.0 {
            assert!(window.entries().len() >= 3, "{start:?} {keys:?}");
        }
        assert_eq!(self.live_jobs(), 0, "{start:?} {keys:?}");
        self.both(start);
        let [together, apart] = &mut self.0;
        together.together(keys);
        keys.iter().for_each(|key| apart.press(*key));
        let [together, apart] = self.0.each_ref().map(|window| {
            let calculator = window.shell.app();
            (window.selected(), calculator.record(), window.notes())
        });
        assert_eq!(together, apart, "{start:?} {keys:?}");
        assert!(self.live_jobs() < MAX_LIVE_JOBS, "{start:?} {keys:?}");
    }
}

/// Every way to press three of these keys, `PageUp` only as the last.
fn threes() -> impl Iterator<Item = [Press; 3]> {
    let keys = [DOWN, UP, ONE, PAGE_DOWN, PAGE_UP];
    let pairs = (0..16).map(move |n| (keys[n / 4], keys[n % 4]));
    pairs.flat_map(move |(a, b)| keys.map(|c| [a, b, c]))
}

/// The keys of one round are pressed before any of them has moved the focus or
/// the history, and still each does what it does in a round of its own.
#[test]
fn keys_do_the_same_in_one_round_as_in_rounds_of_their_own() {
    let mut window = Window::new(FontTier::Standard);
    for case in [MIXED[1], MIXED[7], TALL, MIXED[1], MIXED[0]] {
        window.submit(case);
    }
    // Every time from a line of one digit and the start of the history, without a
    // selection and with the entry above the highest one.
    let mut anew = vec![ONE, (KeyMeaning::Char('a'), CTRL), ONE];
    anew.extend([PAGE_UP; 4]);
    let mut elsewhere = 0;
    for from in [&[][..], &[DOWN, DOWN]] {
        for keys in threes() {
            // Without a selection the other two leave the history as it is.
            if from.is_empty() && [UP, ONE].contains(&keys[0]) {
                continue;
            }
            let mut results = [&keys[..], &[]].map(|together| {
                window.together(&anew);
                window.together(from);
                window.together(together);
                if together.is_empty() {
                    keys.iter().for_each(|key| window.press(*key));
                }
                (window.selected(), window.line(), window.last().in_view)
            });
            let [together, apart] = &mut results;
            assert_eq!(together.0, apart.0, "{from:?} {keys:?}");
            assert_eq!(together.1, apart.1, "{from:?} {keys:?}");
            // Without a layout between two keys the history can end up scrolled
            // elsewhere, with these keys only when the last one leaves the
            // selection: an entry that is selected and left again in one round does
            // not come into view, and steps add up beyond an end that was not in
            // view.
            if together.2 != apart.2 {
                elsewhere += 1;
                assert!([ONE, PAGE_DOWN, PAGE_UP].contains(&keys[2]), "{keys:?}");
            }
        }
    }
    assert!(elsewhere <= 7, "{elsewhere}");
}

/// The keys that move the focus do that at once, and the calculator learns where
/// it went only after all keys of the round. So each key has to count where the
/// ones before it have led, the ones that edit the line too.
#[test]
fn keys_that_edit_or_move_the_focus_do_the_same_in_one_round() {
    let keys = [NEXT, PREVIOUS, BACKSPACE, LEFT, ONE, DOWN, UP];
    // Any two of the keys come at any two of the three places.
    let mut threes: Vec<[Press; 3]> = (0..keys.len().pow(2))
        .map(|n| (n / keys.len(), n % keys.len()))
        .map(|(a, b)| [a, b, (a + 2 * b) % keys.len()].map(|key| keys[key]))
        .collect();
    // A key that is put off comes before the ones after it.
    threes.extend([
        [DOWN, NEXT, ONE],
        [DOWN, PREVIOUS, BACKSPACE],
        [DOWN, NEXT, LEFT],
        [DOWN, PAGE_DOWN, NEXT],
    ]);
    let alt = |key| (KeyMeaning::Named(key), ALT);
    threes.extend([
        [DOWN, alt(NamedKey::DOWN), DOWN],
        [DOWN, alt(NamedKey::UP), LEFT],
        [DOWN, alt(NamedKey::LEFT), DOWN],
        [DOWN, alt(NamedKey::RIGHT), DOWN],
    ]);
    // The highest entry is next to the result, and the lowest one to the line.
    let from_highest = [
        [PREVIOUS, NEXT, DOWN],
        [PREVIOUS, COPY, ONE],
        [PREVIOUS, SELECT_ALL, CUT],
    ];
    let from_lowest = [
        [NEXT, PREVIOUS, UP],
        [NEXT, COPY, ONE],
        [NEXT, SELECT_ALL, CUT],
    ];
    let mut twins = Twins::new();
    // Every time from the start of the history, the same line, which has a digit on
    // both sides of the cursor, and a copy of an entry.
    let start = [ONE, SELECT_ALL, ONE, PAGE_UP];
    let anew = [DOWN, COPY, ONE, SELECT_ALL, ONE, ONE, LEFT, PAGE_UP];
    let starts: [(&[Press], &[[Press; 3]]); 4] = [
        (&[], &threes),
        (&[DOWN, DOWN], &threes),
        (&[DOWN], &from_highest),
        (&[PREVIOUS], &from_lowest),
    ];
    for (from, threes) in starts {
        for three in threes {
            // Backspace deletes an entry.
            twins.fill(3, &MIXED[..3]);
            twins.both(&start);
            twins.both(&anew);
            twins.step(from, three);
            let [together, apart] = twins.0.each_mut().map(Window::clipboard);
            assert_eq!(together, apart, "{from:?} {three:?}");
        }
    }
    // The last three cut the line.
    assert_eq!(twins.0[0].clipboard(), "11");
}

/// The keys that go through the result, that put a part of it into the line and that
/// lead away from it do the same in one round as in rounds of their own.
#[test]
fn keys_of_the_result_do_the_same_in_one_round_as_in_rounds_of_their_own() {
    let alt = |key| (KeyMeaning::Named(key), ALT);
    let keys = [
        DOWN,
        UP,
        RIGHT,
        LEFT,
        EXECUTE,
        ONE,
        COPY,
        NEXT,
        PREVIOUS,
        PAGE_DOWN,
        UNDO_KEY,
        BACKSPACE,
        (KeyMeaning::Char('n'), ALT),
        alt(NamedKey::EXECUTE),
        alt(NamedKey::DOWN),
    ];
    // A sum of 21 terms, of which the window shows ten.
    let long: Case = ("x", "value", ["x"; 21].join(" + ").leak());
    let shows_mark = |window: &Window| {
        let app = window.shell.app();
        let shown = app.shown_result();
        shown.is_some_and(|item| !app.result_reading().omissions(item).is_empty())
    };
    let mut twins = Twins::new();
    // Every time from the start of the history, the same line and the same copy.
    let start = [ONE, SELECT_ALL, ONE, PAGE_UP, PAGE_UP, PAGE_UP, PAGE_UP];
    let anew = [COPY, NEXT];
    let mut reached = Vec::new();
    // Any two of the keys come one behind the other, from the whole value or from a
    // part of it.
    for a in 0..keys.len() {
        for b in 0..keys.len() {
            let three = [keys[a], keys[b], keys[(a + 2 * b) % keys.len()]];
            let from = [&[][..], &[DOWN, RIGHT]][(a + b) % 2];
            twins.end_jobs();
            twins.fill(3, &MIXED[..3]);
            for window in &mut twins.0 {
                if !shows_mark(window) {
                    window.submit(long);
                }
            }
            twins.both(&start);
            twins.step(&[&anew, from].concat(), &three);
            let [together, apart] = twins.0.each_mut().map(Window::clipboard);
            assert_eq!(together, apart, "{from:?} {three:?}");
            let place = twins.0[0].shell.app().focused_place();
            let place = core::mem::discriminant(&place);
            if !reached.contains(&place) {
                reached.push(place);
            }
        }
    }
    // They end in the line, in the result and at an entry.
    assert_eq!(reached.len(), 3);
}

/// While a calculation runs, the result before it stays in the window, and the user
/// can be in it. Then the next value is selected as a whole, and an error, which has
/// no parts, sends them to the line.
#[test]
fn the_next_result_starts_at_its_whole_value_or_sends_the_focus_to_the_line() {
    let quotient: Case = ("x", "value", "1/(x+1)");
    let error: Case = ("1/0", "error", "DivisionByZero\t0..3\t-\t-\t-\t-\tm");
    let whole = Some("selected value 1/(x+1)");
    for (next, place, part) in [
        (
            ("2*x", "value", "2*x"),
            FocusPlace::Result,
            Some("selected value 2*x"),
        ),
        (("3", "value", "1/(x+1)"), FocusPlace::Result, whole),
        (error, FocusPlace::Line, None),
    ] {
        let mut window = Window::new(FontTier::Standard);
        let selected = |window: &Window| {
            let last = window.shell.app().record().pop();
            last.filter(|line| line.starts_with("selected "))
        };
        window.submit(quotient);
        window.submit_gated(next, Some(Gate::Finished));
        window.together(&[NEXT, DOWN, RIGHT]);
        assert_eq!(selected(&window).as_deref(), Some("selected value (x+1)"));
        window.release(1, Gate::Finished);
        assert_eq!(window.shell.app().focused_place(), place, "{next:?}");
        assert_eq!(selected(&window).as_deref(), part);
        // The next key is for the place where the user is.
        window.press(RIGHT);
        assert_eq!(selected(&window).as_deref(), part);
    }
}

#[test]
fn the_selected_entry_stays_selected_while_the_window_is_not_focused() {
    let mut window = Window::new(FontTier::Standard);
    // The highest result is not the last one, so that each entry that is selected
    // from above fits.
    for case in MIXED[7..].iter().chain(&MIXED[..7]) {
        window.submit(*case);
    }
    window.together(&[(KeyMeaning::Char('a'), CTRL), ONE]);
    while window.selected() != Some(3) {
        window.press(DOWN);
    }
    let (selected, line) = (window.selected(), window.line());
    let in_view = window.last().in_view;
    assert!(in_view[0].entry < 8, "{in_view:?}");
    window.focus_out();
    window.settle();
    assert_eq!((window.selected(), window.line()), (selected, line.clone()));
    window.focus_in();
    window.settle();
    assert_eq!((window.selected(), window.line()), (selected, line));
    assert_eq!(window.last().in_view, in_view);
    window.press(DOWN);
    assert_eq!(window.selected(), Some(2));
    // Also when the window gets the focus in the round of the next key.
    window.focus_out();
    window.settle();
    window.focus_in();
    window.press(DOWN);
    assert_eq!(window.selected(), Some(1));
    // And when it loses the focus and gets it back in the round of a key, which
    // selects another entry.
    window.key(UP, KeyAction::Press);
    window.focus_out();
    window.focus_in();
    window.settle();
    assert_eq!(window.selected(), Some(2));
    // Without a selection the input line has the focus as before.
    window.press(PAGE_DOWN);
    window.focus_out();
    window.focus_in();
    window.settle();
    assert_eq!(window.selected(), None);
}

/// The name of a parameter is whatever the engine was given.
#[test]
fn characters_that_cannot_be_seen_are_escaped_in_the_error_of_an_entry() {
    let mut window = Window::new(FontTier::Standard);
    window.submit((
        "x",
        "error",
        "ResourceLimit\t-\tParameter(\u{202e}\u{7ff})\t-\t10\tUsed(11)\t-",
    ));
    let (name, lines) = described(&window);
    for text in [name, lines[1].1.clone()] {
        assert!(text.contains(r"parameter \u{202e}\u{7ff}"), "{text:?}");
    }
}

/// A value that is as deep as a formula can be has no room for the sign before
/// it, and is a line of text with its condition below it.
#[test]
fn a_value_that_is_too_deep_for_its_sign_keeps_its_condition() {
    let mut window = Window::new(FontTier::Standard);
    let below = |levels: usize| {
        let tower = vec!["x"; levels].join("^");
        let fields = format!("function-value\t{tower}\tx != 0\tx: real");
        window.submit(("x", "answer", fields.leak()));
        described(&window).1.split_off(2)
    };
    let [fits, too_deep, text] = [511, 512, 513].map(below);
    let conditions = "if x != 0 assuming x: real".to_string();
    assert_eq!(fits, [(Role::Math, conditions)]);
    assert_eq!(text, fits);
    let [(_, condition), (_, assumption)] = &too_deep[..] else {
        panic!("{too_deep:?}");
    };
    assert!(condition.ends_with(": x != 0"), "{condition}");
    assert!(assumption.ends_with(": x: real"), "{assumption}");
}

/// A condition that is as deep as a formula can be has no room for the word before
/// it. The value above it is a line of text then, which says that it is rounded.
#[test]
fn a_rounded_number_with_a_condition_that_is_too_deep_says_that_it_is_rounded() {
    let mut window = Window::new(FontTier::Standard);
    window.command(NOTATION_DECIMAL);
    let mut above = |levels: usize| {
        let tower = vec!["x"; levels].join("^");
        let fields = format!("function-value\t1/3\t{tower} != 0\t-");
        window.submit(("x", "answer", fields.leak()));
        described(&window).1.swap_remove(1)
    };
    let number = "approximately 0.3333333333".to_string();
    assert_eq!(above(500), (Role::Math, number));
    let (_, text) = above(511);
    let shown = "function-value (source 1, settings 0): approximately 0.3333333333";
    assert_eq!(text, shown);
}

const UNDO_KEY: Press = (KeyMeaning::Char('z'), CTRL);
const REDO_KEY: Press = (KeyMeaning::Char('y'), CTRL);
const CLEAR_ALL: Press = (KeyMeaning::Named(NamedKey::DELETE), CTRL | SHIFT);

/// Three entries, the newest first: `7` evaluated, `x^2` differentiated and `1/2`
/// evaluated. The line is the newest one, and no edit of it can be undone.
fn three_entries() -> Window {
    let mut window = Window::new(FontTier::Standard);
    window.submit(MIXED[1]);
    window.command(OP_DIFF);
    window.submit(("x^2", "value", "2*x"));
    window.command(OP_EVAL);
    window.submit(MIXED[0]);
    assert_eq!(window.calculation(), ["operation eval", "input 7"]);
    assert_eq!(window.entries(), [3, 2, 1]);
    window
}

/// The same entries, and the line `3*□`.
fn three_entries_and_a_new_line() -> Window {
    let mut window = three_entries();
    window.together(&[
        SELECT_ALL,
        (KeyMeaning::Char('3'), 0),
        (KeyMeaning::Char('*'), 0),
    ]);
    assert_eq!(window.calculation(), ["operation eval", "input 3*□"]);
    window
}

/// Runs the command `id` by `key` or by the menu.
fn run(window: &mut Window, key: Option<Press>, id: CommandId) {
    match key {
        Some(key) => window.press(key),
        None => window.choose(id),
    }
}

#[test]
fn a_result_goes_into_the_line_at_its_cursor_and_the_operation_stays() {
    for key in [Some(EXECUTE), None] {
        let mut window = three_entries_and_a_new_line();
        window.together(&[DOWN, DOWN, DOWN]);
        assert_eq!(window.selected(), Some(1));
        run(&mut window, key, REUSE_RESULT);
        assert_eq!(window.calculation(), ["operation eval", "input 3*(1/2)"]);
        assert_eq!((window.selected(), window.notes()), (None, vec![]));
        // The focus is in the line again, behind what came in, and one step takes it
        // back.
        window.press((KeyMeaning::Char('+'), 0));
        assert_eq!(window.calculation()[1], "input 3*(1/2)+□");
        window.press(UNDO_KEY);
        window.press(UNDO_KEY);
        assert_eq!(window.calculation(), ["operation eval", "input 3*□"]);
        assert_eq!(window.entries(), [3, 2, 1]);
    }
}

#[test]
fn an_input_comes_back_with_its_operation_and_undo_takes_both_back() {
    let note = vec!["Current operation: Differentiate x".to_string()];
    let back = ["operation diff x", "input x^2"];
    let before = ["operation eval", "input 3*□"];
    for key in [Some(SHIFT_EXECUTE), None] {
        let mut window = three_entries_and_a_new_line();
        // Without a selected entry the key does nothing, and the menu has no item.
        if let Some(key) = key {
            window.press(key);
            assert_eq!(window.calculation(), before);
        }
        window.together(&[DOWN, DOWN]);
        run(&mut window, key, REUSE_INPUT);
        assert_eq!(window.calculation(), back);
        assert_eq!((window.selected(), window.notes()), (None, note.clone()));
        // The note stays while neither the line nor the operation changes.
        window.press(LEFT);
        assert_eq!(window.notes(), note);
        window.press(UNDO_KEY);
        assert_eq!(
            (window.calculation(), window.notes()),
            (before.map(String::from), vec![])
        );
        window.press(REDO_KEY);
        assert_eq!(window.calculation(), back);
        assert_eq!(window.notes(), note);
        // The line that came back can be submitted as it is.
        window.press(EXECUTE);
        assert_eq!(
            (window.entries(), window.notes()),
            (vec![4, 3, 2, 1], vec![])
        );
        let record = window.shell.app().record();
        assert!(
            record
                .iter()
                .any(|line| line.starts_with("entry 1 job 4: diff x x^2"))
        );
        // The steps after that are others, which leave the operation alone.
        window.press(ONE);
        window.press(UNDO_KEY);
        assert_eq!(window.calculation(), back);
    }
}

/// After a submission the line still holds its input, so the same input often comes
/// back with another operation.
#[test]
fn an_input_that_the_line_holds_already_comes_back_in_a_step_of_its_own() {
    // Without a step of the line before it, and with two.
    for typed in [&[][..], &[ONE, BACKSPACE]] {
        let mut window = three_entries();
        window.command(OP_DIFF);
        window.together(typed);
        window.together(&[DOWN, SHIFT_EXECUTE]);
        assert_eq!(window.calculation(), ["operation eval", "input 7"]);
        assert_eq!(window.notes(), ["Current operation: Evaluate"]);
        // What is typed at once after it is another step.
        window.press(ONE);
        assert_eq!(window.calculation()[1], "input 71");
        window.press(UNDO_KEY);
        assert_eq!(window.calculation(), ["operation eval", "input 7"]);
        window.press(UNDO_KEY);
        assert_eq!(window.calculation(), ["operation diff x", "input 7"]);
        assert_eq!(window.notes(), Vec::<String>::new());
    }
    // One input with two operations: each comes and goes with its own.
    let mut window = Window::new(FontTier::Standard);
    for operation in [OP_DIFF, OP_FACTOR] {
        window.command(operation);
        window.submit(("x+1", "value", "1"));
    }
    window.command(OP_EVAL);
    window.together(&[SELECT_ALL, ONE]);
    window.together(&[DOWN, DOWN, SHIFT_EXECUTE]);
    window.together(&[DOWN, SHIFT_EXECUTE]);
    let steps = [
        ["operation factor x", "input x+1"],
        ["operation diff x", "input x+1"],
        ["operation eval", "input 1"],
    ];
    assert_eq!(window.calculation(), steps[0]);
    for (key, at) in [(UNDO_KEY, 1), (UNDO_KEY, 2), (REDO_KEY, 1), (REDO_KEY, 0)] {
        window.press(key);
        assert_eq!(window.calculation(), steps[at]);
    }
}

/// The operation that an input brings back can be the one that the line is right
/// for, whichever way it changes.
#[test]
fn an_operation_that_comes_back_takes_the_mark_of_the_line_away() {
    let mut window = Window::new(FontTier::Standard);
    window.command(OP_INEQ);
    window.submit(("x>0", "value", "1"));
    let is_marked = |window: &mut Window| {
        window.press(EXECUTE);
        window.notes() == ["A condition cannot be used as a value"]
    };
    window.command(OP_EVAL);
    assert!(is_marked(&mut window));
    window.together(&[DOWN, SHIFT_EXECUTE]);
    let note = ["Current operation: Solve Inequality in x"];
    assert_eq!(window.notes(), note);
    window.press(UNDO_KEY);
    assert_eq!(window.notes(), Vec::<String>::new());
    assert!(is_marked(&mut window));
    window.press(REDO_KEY);
    assert_eq!(window.notes(), note);
    // The line is submitted, and nothing is wrong with it.
    assert!(!is_marked(&mut window));
    assert_eq!((window.entries(), window.notes()), (vec![2, 1], vec![]));
}

#[test]
fn undo_changes_the_operation_only_with_the_step_that_brought_an_input_back() {
    let mut window = three_entries_and_a_new_line();
    window.together(&[DOWN, DOWN, SHIFT_EXECUTE]);
    // The note goes with the first change of the line. The operation goes back with
    // the line that came with it, and not with the digit.
    window.press(ONE);
    assert_eq!(window.notes(), Vec::<String>::new());
    window.press(UNDO_KEY);
    assert_eq!(window.calculation(), ["operation diff x", "input x^2"]);
    window.press(UNDO_KEY);
    assert_eq!(window.calculation(), ["operation eval", "input 3*□"]);
    // One that the user has chosen since stays. Redo leaves an entry, as undo does.
    window.press(DOWN);
    window.press(REDO_KEY);
    assert_eq!(window.selected(), None);
    window.command(OP_FACTOR);
    assert_eq!(window.notes(), Vec::<String>::new());
    window.press(UNDO_KEY);
    assert_eq!(window.calculation(), ["operation factor x", "input 3*□"]);
    // An entry of the operation that is the current one brings no note.
    window.command(OP_DIFF);
    window.together(&[DOWN, DOWN, SHIFT_EXECUTE]);
    assert_eq!(window.calculation(), ["operation diff x", "input x^2"]);
    assert_eq!(window.notes(), Vec::<String>::new());
    // The same line comes back with another operation, which is a step too.
    window.command(OP_EVAL);
    assert_eq!(window.calculation(), ["operation eval", "input x^2"]);
    window.together(&[DOWN, DOWN, SHIFT_EXECUTE]);
    assert_eq!(window.calculation(), ["operation diff x", "input x^2"]);
    assert_eq!(window.notes(), ["Current operation: Differentiate x"]);
    window.press(UNDO_KEY);
    assert_eq!(window.calculation(), ["operation eval", "input x^2"]);
    // The user knows the operation that the user chose.
    window.press(REDO_KEY);
    assert_eq!(window.notes(), ["Current operation: Differentiate x"]);
    window.together(&[SWITCH, SWITCH]);
    assert_eq!(window.calculation(), ["operation diff x", "input x^2"]);
    assert_eq!(window.notes(), Vec::<String>::new());
}

#[test]
fn each_input_that_comes_back_takes_its_own_operation_away_again() {
    let mut window = three_entries();
    window.together(&[DOWN, DOWN, SHIFT_EXECUTE]);
    window.together(&[DOWN, DOWN, DOWN, SHIFT_EXECUTE]);
    let steps = [
        ["operation eval", "input 1/2"],
        ["operation diff x", "input x^2"],
        ["operation eval", "input 7"],
    ];
    assert_eq!(window.calculation(), steps[0]);
    for (key, at) in [(UNDO_KEY, 1), (UNDO_KEY, 2), (REDO_KEY, 1), (REDO_KEY, 0)] {
        window.press(key);
        assert_eq!(window.calculation(), steps[at]);
    }
}

#[test]
fn a_deletion_that_is_made_again_leaves_the_operation_alone() {
    let mut window = three_entries();
    let before = window.calculation();
    window.together(&[DOWN, DOWN, SHIFT_EXECUTE]);
    let back = window.calculation();
    assert_eq!(back, ["operation diff x", "input x^2"]);
    window.together(&[DOWN, BACKSPACE]);
    assert_eq!(window.entries().len(), 2);
    // Undo takes back the line first, and redo makes the deletion again first.
    window.press(UNDO_KEY);
    window.press(UNDO_KEY);
    assert_eq!(
        (window.entries().len(), window.calculation()),
        (3, before.clone())
    );
    window.press(REDO_KEY);
    assert_eq!((window.entries().len(), window.calculation()), (2, before));
    window.press(REDO_KEY);
    assert_eq!((window.entries().len(), window.calculation()), (2, back));
}

#[test]
fn a_deleted_entry_gives_the_selection_to_the_one_below_it() {
    for key in [Some(BACKSPACE), None] {
        let mut window = three_entries();
        let delete = |window: &mut Window| run(window, key, DELETE_ENTRY);
        window.together(&[DOWN, DOWN]);
        delete(&mut window);
        assert_eq!((window.entries(), window.selected()), (vec![3, 1], Some(1)));
        // Below the oldest one there is none, so the one above it is next.
        delete(&mut window);
        assert_eq!((window.entries(), window.selected()), (vec![3], Some(3)));
        delete(&mut window);
        assert_eq!((window.entries(), window.selected()), (vec![], None));
        // Each step of undo brings one back and selects none.
        for entries in [vec![3], vec![3, 1], vec![3, 2, 1]] {
            window.press(UNDO_KEY);
            assert_eq!((window.entries(), window.selected()), (entries, None));
        }
        assert_eq!(window.calculation(), ["operation eval", "input 7"]);
    }
}

#[test]
fn a_held_backspace_deletes_one_entry_and_nothing_in_the_line() {
    let mut window = three_entries();
    window.together(&[ONE, DOWN]);
    window.hold(BACKSPACE, 5);
    assert_eq!(window.entries(), [2, 1]);
    window.hold(BACKSPACE, 5);
    window.hold(BACKSPACE, 5);
    // The focus is in the line since the press.
    assert_eq!((window.entries(), window.selected()), (vec![], None));
    assert_eq!(window.calculation()[1], "input 71");
    // The next press counts there, and so do its repeats.
    window.hold(BACKSPACE, 1);
    assert_eq!(window.calculation()[1], "input □");
}

/// The key that selects the entry and the held Backspace come in one round.
#[test]
fn a_backspace_right_behind_the_key_that_selects_an_entry_deletes_only_that_one() {
    // The only entry, and the key is held on when it is gone.
    let mut window = Window::new(FontTier::Standard);
    window.submit(MIXED[0]);
    window.press(ONE);
    window.key(DOWN, KeyAction::Press);
    window.hold(BACKSPACE, 5);
    assert_eq!((window.entries(), window.selected()), (vec![], None));
    assert_eq!(window.calculation()[1], "input 71");
    // One of several, and the repeats come in the same round too.
    let mut window = three_entries();
    let held = [KeyAction::Press, KeyAction::Repeat, KeyAction::Repeat];
    window.key(DOWN, KeyAction::Press);
    held.into_iter()
        .for_each(|action| window.key(BACKSPACE, action));
    window.settle();
    assert_eq!((window.entries(), window.selected()), (vec![2, 1], Some(2)));
    assert_eq!(window.calculation()[1], "input 7");
    // Behind characters each of them deletes one.
    let mut window = three_entries();
    [ONE; 3]
        .into_iter()
        .for_each(|key| window.key(key, KeyAction::Press));
    held.into_iter()
        .for_each(|action| window.key(BACKSPACE, action));
    window.settle();
    assert_eq!(window.calculation()[1], "input 7");
    assert_eq!(window.entries(), [3, 2, 1]);
}

#[test]
fn the_whole_history_is_deleted_at_once_and_comes_back_at_once() {
    for (key, start) in [
        (Some(CLEAR_ALL), &[][..]),
        (Some(CLEAR_ALL), &[DOWN]),
        (None, &[DOWN]),
    ] {
        let mut window = three_entries();
        let record = window.shell.app().record();
        window.together(start);
        run(&mut window, key, CLEAR_HISTORY);
        // Without a question, because undo brings it back.
        assert!(!window.shell.app_mut().take_dialog_open_request());
        assert_eq!((window.entries(), window.selected()), (vec![], None));
        assert_eq!(window.calculation(), ["operation eval", "input 7"]);
        window.press(UNDO_KEY);
        assert_eq!(window.shell.app().record(), record);
        window.press(REDO_KEY);
        assert_eq!(window.entries(), Vec::<u64>::new());
    }
}

/// A submission has its entry only in the round after its key.
#[test]
fn keys_right_behind_execute_find_the_history_with_its_entry() {
    let mut window = three_entries();
    window.together(&[EXECUTE, CLEAR_ALL]);
    assert_eq!(window.entries(), Vec::<u64>::new());
    window.press(UNDO_KEY);
    assert_eq!(window.entries(), [4, 3, 2, 1]);
    // The menu and the palette name what undo changes when it is chosen.
    for key in [MENU, PALETTE] {
        let mut window = three_entries();
        window.together(&[DOWN, BACKSPACE]);
        window.together(&[UP, ONE, EXECUTE, key]);
        assert_eq!(window.entries(), [4, 2, 1]);
        let app = window.shell.app();
        let states: Vec<_> = match app.active_palette() {
            Some(palette) => {
                let matches = palette.open().matches().iter();
                matches.map(|found| found.state.clone()).collect()
            }
            None => {
                let menu = app.active_menu().unwrap().open().model();
                actions(menu.items()).collect()
            }
        };
        let undo = states.iter().find(|state| state.id == UNDO).unwrap();
        assert_eq!(undo.label, "Undo Delete Entry");
    }
    // The keys that go round the entries stop at the result first, and the line forgets
    // its steps after them.
    let mut window = three_entries();
    window.together(&[EXECUTE, NEXT, NEXT]);
    assert_eq!((window.entries()[0], window.selected()), (4, Some(4)));
    window.together(&[UP, UP, EXECUTE, ONE]);
    assert_eq!(window.item(UNDO), "Nothing to undo");
    window.together(&[ONE, EXECUTE, UNDO_KEY]);
    assert_eq!(
        (window.line().as_str(), window.entries()[0]),
        ("input 71 cursor 2", 6)
    );
}

#[test]
fn undo_and_redo_say_what_they_change() {
    let mut window = three_entries();
    let steps: [(&[Press], [&str; 2]); 9] = [
        (&[], ["Nothing to undo", "Nothing to redo"]),
        (&[ONE], ["Undo Edit", "Nothing to redo"]),
        (&[UNDO_KEY], ["Nothing to undo", "Redo Edit"]),
        (&[DOWN, BACKSPACE], ["Undo Delete Entry", "Nothing to redo"]),
        (&[CLEAR_ALL], ["Undo Clear History", "Nothing to redo"]),
        (&[UNDO_KEY], ["Undo Delete Entry", "Redo Clear History"]),
        (&[UNDO_KEY], ["Nothing to undo", "Redo Delete Entry"]),
        // The edits of the line come before the deletions, also before an older one.
        (&[REDO_KEY, ONE], ["Undo Edit", "Nothing to redo"]),
        (&[UNDO_KEY], ["Undo Delete Entry", "Redo Edit"]),
    ];
    for (at, (keys, names)) in steps.into_iter().enumerate() {
        window.together(keys);
        assert_eq!([UNDO, REDO].map(|id| window.item(id)), names, "step {at}");
    }
}

#[test]
fn a_command_of_an_entry_says_why_it_cannot_run() {
    let mut window = three_entries();
    let items = |window: &Window| {
        let app = window.shell.app();
        let states = app.command_states(KeyMapProfile::Host);
        [REUSE_RESULT, REUSE_INPUT, DELETE_ENTRY, CLEAR_HISTORY].map(|id| {
            let state = states.iter().find(|state| state.id == id).unwrap();
            assert_eq!(state.enabled, state.reason.is_none(), "{state:?}");
            state.reason.clone().unwrap_or_default()
        })
    };
    let none = "No entry is selected";
    assert_eq!(items(&window), [none, none, none, ""]);
    window.press(DOWN);
    assert_eq!(items(&window), ["", "", "", ""]);
    let expected: [(Case, &str); 7] = [
        (
            ("1/0", "error", "DivisionByZero\t0..3\t-\t-\t-\t-\tm"),
            "The result is an error",
        ),
        (
            ("sin(1)", "state", "Undecided"),
            "The result is not a value",
        ),
        (
            ("x-1", "answer", "roots\t{x = -1, x = 1}\t-\t-"),
            "The line cannot take this result",
        ),
        (("x", "value", "x+"), "The line cannot take this result"),
        (("x", "value", ""), "The line cannot take this result"),
        (("x", "value", "x"), ""),
        (("log(x)", "answer", "function-value\tlog(x)\tx > 0\t-"), ""),
    ];
    for (case, reason) in expected {
        window.submit(case);
        window.press(DOWN);
        assert_eq!(items(&window), [reason, "", "", ""], "{case:?}");
        // A key does nothing then.
        if !reason.is_empty() {
            let record = window.shell.app().record();
            window.press(EXECUTE);
            assert_eq!(window.shell.app().record(), record, "{case:?}");
        }
        window.press(UP);
    }
    // One whose job still runs and the same one cancelled.
    window.submit_gated(MIXED[1], Some(Gate::Finished));
    window.press(DOWN);
    assert_eq!(items(&window), ["There is no result", "", "", ""]);
    window.press(CANCEL);
    window.release(expected.len() + 3, Gate::Finished);
    let is_cancelled = |line: &String| line.ends_with("the job was cancelled");
    assert!(window.shell.app().record().iter().any(is_cancelled));
    assert_eq!(items(&window), ["There is no result", "", "", ""]);
    // A line that has no room for the result, which the key says below it.
    window.submit(MIXED[1]);
    let deep = [ONE, (KeyMeaning::Char('^'), 0)].repeat(70);
    window.together(&deep);
    window.together(&[NEXT, NEXT]);
    let reason = "The formula is nested too deep";
    assert_eq!(items(&window), [reason, "", "", ""]);
    let line = window.line();
    window.press(EXECUTE);
    assert_eq!((window.line(), window.notes()), (line, vec![reason.into()]));
    // None at all.
    window.press(CLEAR_ALL);
    assert_eq!(items(&window), [none, none, none, "The history is empty"]);
}

#[test]
fn a_value_that_is_reused_without_its_conditions_names_them() {
    let mut window = Window::new(FontTier::Standard);
    let cases: [(Case, &str); 4] = [
        (
            ("log(x-1)*0", "answer", "function-value\t0\tx > 1\t-"),
            "Not in the line: if x > 1",
        ),
        (
            (
                "x",
                "answer",
                "function-value\tx\tand(x != 0, y != 0)\tx: real",
            ),
            "Not in the line: if x != 0 and y != 0 assuming x: real",
        ),
        (
            (
                "x",
                "answer",
                "function-value\tx\tx + 1111111111 + 2222222222 != 0\t-",
            ),
            "Not in the line: if x + 1111111111 + 2222222222 != 0",
        ),
        // Of a longer text the beginning.
        (
            (
                "x",
                "answer",
                "function-value\tx\tx + 1111111111 + 2222222222 + 33333 != 0\t-",
            ),
            "Not in the line: if x + 1111111111 + 2222222222 + 333 ...",
        ),
    ];
    for (case, note) in cases {
        window.submit(case);
        window.together(&[SELECT_ALL, DOWN, EXECUTE]);
        assert_eq!(window.notes(), [note]);
        window.focus_out();
        window.settle();
        window.focus_in();
        window.settle();
        assert_eq!(window.notes(), [note]);
        // It goes with the next key, and one step takes the value back.
        window.press(NEXT);
        assert_eq!(window.notes(), Vec::<String>::new());
        window.press(UNDO_KEY);
        assert_eq!(window.notes(), Vec::<String>::new());
        assert_eq!(window.calculation()[1], format!("input {}", case.0));
    }
}

#[test]
fn what_an_entry_leaves_below_the_line_follows_the_language() {
    let mut window = three_entries();
    window.submit(("log(x-1)*0", "answer", "function-value\t0\tx > 1\t-"));
    let texts = [
        (
            &[SELECT_ALL, DOWN, EXECUTE][..],
            "Nicht in der Zeile: wenn x > 1",
            "Not in the line: if x > 1",
        ),
        (
            &[DOWN, DOWN, DOWN, SHIFT_EXECUTE],
            "Aktuelle Operation: Nach x ableiten",
            "Current operation: Differentiate x",
        ),
    ];
    for (keys, german, english) in texts {
        window.together(keys);
        assert_eq!(window.notes(), [english]);
        window.speak(Locale::De);
        assert_eq!(window.notes(), [german]);
        window.speak(Locale::En);
    }
}

#[test]
fn the_menu_of_the_selected_entry_has_its_commands_and_its_scroll_items_leave_it() {
    let mut window = three_entries();
    let ids = |window: &Window| {
        window
            .menu()
            .iter()
            .map(|state| state.id)
            .collect::<Vec<_>>()
    };
    let without = ids(&window);
    assert_eq!(without.last(), Some(&CLEAR_HISTORY));
    assert!(!without.contains(&DELETE_ENTRY));
    window.press(DOWN);
    let of_entry = [
        REUSE_RESULT,
        REUSE_INPUT,
        DELETE_ENTRY,
        CLEAR_HISTORY,
        UNDO,
        REDO,
    ];
    assert_eq!(ids(&window), of_entry);
    let scroll = [SCROLL_UP, SCROLL_DOWN, SCROLL_PAGE_UP, SCROLL_PAGE_DOWN];
    // The keys Up and Down select an entry, so no item names them.
    let states = window.shell.app().command_states(KeyMapProfile::Host);
    let keys = scroll.map(|id| {
        let state = states.iter().find(|state| state.id == id).unwrap();
        state.shortcut.as_deref()
    });
    assert_eq!(keys, [None, None, Some("PageUp"), Some("PageDown")]);
    for id in scroll {
        window.together(&[UP, DOWN]);
        assert!(window.selected().is_some());
        window.choose(id);
        assert_eq!(window.selected(), None, "{id}");
    }
}

#[test]
fn the_command_palette_acts_on_the_entry_that_stays_selected_below_it() {
    let mut window = three_entries_and_a_new_line();
    // Without a command the entry is still selected and has the keys again.
    window.together(&[DOWN, DOWN]);
    window.command(OPEN_COMMAND_PALETTE);
    window.command(DISMISS_OVERLAY);
    assert!(window.shell.app().active_palette().is_none());
    assert_eq!(window.selected(), Some(2));
    window.press(DOWN);
    assert_eq!(window.selected(), Some(1));
    window.choose_in_palette(REUSE_RESULT);
    assert_eq!(window.calculation(), ["operation eval", "input 3*(1/2)"]);
    assert_eq!(window.selected(), None);
    window.together(&[DOWN, DOWN, DOWN, UP]);
    assert_eq!(window.selected(), Some(2));
    window.choose_in_palette(REUSE_INPUT);
    assert_eq!(window.calculation(), ["operation diff x", "input x^2"]);
    // The entry is the first one in view now.
    window.press(DOWN);
    assert_eq!(window.selected(), Some(2));
    window.choose_in_palette(DELETE_ENTRY);
    assert_eq!((window.entries(), window.selected()), (vec![3, 1], Some(1)));
    window.choose_in_palette(CLEAR_HISTORY);
    assert_eq!((window.entries(), window.selected()), (vec![], None));
}

/// The commands of the line return the focus to it from the palette, as their keys
/// do. A palette that closes without a command leaves the entry selected.
#[test]
fn the_command_palette_leaves_an_entry_only_with_a_command_of_the_line() {
    for id in [EVALUATE_SELECTION, CLEAR_LINE] {
        let mut window = three_entries();
        window.press(DOWN);
        assert_eq!(window.selected(), Some(3));
        window.choose_in_palette(id);
        assert_eq!(window.selected(), None, "{id}");
    }
    let mut window = three_entries();
    window.together(&[DOWN, DOWN]);
    // The user clicks beside the palette, and the focus goes to another window.
    let clicks: fn(&mut Calculator<ControllableBackend>) = |app| app.close_command_palette();
    let leaves: fn(&mut Calculator<ControllableBackend>) = |app| {
        let elsewhere = Stamp::new(Epoch::new(1), FocusGen::new(9));
        let elsewhere = EffectiveGen::from_stamp(elsewhere, RegionGen::default());
        assert!(app.sync_focus(SurfaceId::new(99), elsewhere));
    };
    for closes in [clicks, leaves] {
        window.command(OPEN_COMMAND_PALETTE);
        assert!(window.shell.app().active_palette().is_some());
        closes(window.shell.app_mut());
        window.settle();
        assert!(window.shell.app().active_palette().is_none());
        assert_eq!(window.selected(), Some(2));
    }
}

/// The keys that do one thing at the input line and another at an entry, or that
/// move between them.
const OF_ENTRIES: [Press; 6] = [DOWN, UP, EXECUTE, SHIFT_EXECUTE, BACKSPACE, ONE];

/// Three keys do the same in one round as in rounds of their own, also when one of
/// them changes the line, the history or the operation.
#[test]
fn keys_of_an_entry_do_the_same_in_one_round_as_in_rounds_of_their_own() {
    let ways = (0..216).map(|n| [n / 36, n / 6 % 6, n % 6].map(|key| OF_ENTRIES[key]));
    let from_line: &[Press] = &[];
    let mut cases: Vec<(&[Press], [Press; 3])> = Vec::new();
    for from in [from_line, &[DOWN, DOWN]] {
        cases.extend(ways.clone().map(|keys| (from, keys)));
    }
    // Enter acts where the keys that move the focus have led too: in the result, from
    // both sides, at the highest entry, and at the entry below the second one.
    cases.extend([
        (from_line, [NEXT, EXECUTE, ONE]),
        (from_line, [NEXT, NEXT, EXECUTE]),
        (&[DOWN], [PREVIOUS, EXECUTE, ONE]),
        (&[DOWN, DOWN], [NEXT, EXECUTE, ONE]),
    ]);
    let mut twins = Twins::new();
    for (n, (from, keys)) in cases.into_iter().enumerate() {
        twins.end_jobs();
        for window in &mut twins.0 {
            let calculator = window.shell.app();
            if n % 6 == 0 || calculator.scratchpad().history().len() < 3 {
                if !window.entries().is_empty() {
                    window.command(CLEAR_HISTORY);
                }
                // The two newest entries are of different operations.
                window.submit(MIXED[1]);
                window.command(OP_DIFF);
                window.submit(("x^2", "value", "2*x"));
                window.command(OP_EVAL);
                window.submit(MIXED[0]);
                assert_eq!(window.entries().len(), 3);
            } else if calculator.record()[0] != "operation eval" {
                window.command(OP_EVAL);
            }
        }
        let anew = [ONE, (KeyMeaning::Char('a'), CTRL), ONE];
        twins.step(&[&anew, from].concat(), &keys);
    }
}
