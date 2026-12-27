//! Command palette model tests: deterministic `(query, label)` subsequence
//! scoring with `CommandId` tie-breaking, target capture and focus return on
//! execute or cancel, stale focus-generation rejection, disabled-entry
//! visibility, reasons and refusal, exclusion predicates, and shell
//! appearance-switch whole-surface repainting.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers construct known valid palette models and mock platforms"
)]

use std::collections::{BTreeMap, VecDeque};

use kosmo_platform::accesskit::TreeUpdate;
use kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, PixelBufferMut, PixelSize, Platform, PlatformCaps, PlatformError, PlatformEvent,
    Presenter, ResourceId, ResourceProvider, SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_text::{MATH_BYTES, MATH_FILE, MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_types::{
    BufferDesc, DamageRect, Epoch, FocusGen, Fx, MonoTime, PixelFormat, Point, Rect, Size,
};
use kosmo_ui::{
    App, Appearance, Binding, CANCEL_JOB, CYCLE_FONT_TIER, Catalog, ColorToken, CommandId,
    CommandPaletteModel, CommandState, ContrastMode, Control, DISMISS_OVERLAY, DrawContext,
    EVALUATE_SELECTION, EffectiveGen, FontTier, Input, JobPort, Key, KeyMapProfile, Kind, Locale,
    MENU_ACTIVATE, MENU_NEXT, MENU_PREV, MenuExecError, MenuTarget, Message, MessageId, Mods, Node,
    OPEN_CONTEXT_MENU, OpenPalette, Out, PaletteMatch, PaletteNavOutcome, REDO, RegionGen, Runtime,
    SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Shell, SurfaceId,
    TOGGLE_HIGH_CONTRAST, Trigger, UNDO, View, WidgetId, score_command,
};

const CALC_SWITCH_OPERATION: CommandId = CommandId::new("calc", "SwitchOperation", false);
const CALC_CLEAR_LINE: CommandId = CommandId::new("calc", "ClearLine", false);
const CALC_OP_EVAL: CommandId = CommandId::new("calc", "OpEval", false);
const CALC_OP_DIFF: CommandId = CommandId::new("calc", "OpDiff", false);
const CALC_REUSE_INPUT: CommandId = CommandId::new("calc", "ReuseInput", false);
const CALC_REUSE_RESULT: CommandId = CommandId::new("calc", "ReuseResult", false);

const SHELL_SWITCH_APP: CommandId = CommandId::new("shell", "SwitchApp", false);
const SHELL_SWITCH_APP_CALC: CommandId = CommandId::new("shell", "SwitchAppCalc", false);
const SHELL_SWITCH_APP_NOTES: CommandId = CommandId::new("shell", "SwitchAppNotes", false);
const SHELL_STOP_ACTIVE_APP: CommandId = CommandId::new("shell", "StopActiveApp", false);
const SHELL_OPEN_ABOUT: CommandId = CommandId::new("shell", "OpenAboutDialog", false);

const CALC_EXTRA: &[Binding] = &[Binding {
    trigger: Trigger::Char('d'),
    mods: Mods::CTRL,
    command: CALC_SWITCH_OPERATION,
}];

fn calc_palette_model(
    profile: KeyMapProfile,
    clear_enabled: bool,
    high_contrast: bool,
) -> CommandPaletteModel {
    let cat = Catalog::builtin(Locale::En).unwrap();
    let toggle_hc = cat.format(MessageId::CmdToggleHighContrast, &[]).unwrap();
    let cycle_font = cat.format(MessageId::CmdCycleFontTier, &[]).unwrap();
    let title = cat.format(MessageId::PaletteTitle, &[]).unwrap();
    let with_sc = |st: CommandState| st.with_profile_shortcut(profile, CALC_EXTRA);
    CommandPaletteModel::new(
        title,
        vec![
            with_sc(CommandState::new(EVALUATE_SELECTION, "Evaluate").enabled(true)),
            with_sc(CommandState::new(CANCEL_JOB, "Cancel").enabled(false)),
            with_sc(CommandState::new(UNDO, "Undo").enabled(true)),
            with_sc(CommandState::new(REDO, "Redo").enabled(false)),
            with_sc(CommandState::new(CALC_SWITCH_OPERATION, "Switch Operation").enabled(true)),
            with_sc(CommandState::new(CALC_CLEAR_LINE, "Clear Line").enabled(clear_enabled)),
            with_sc(
                CommandState::new(CALC_OP_EVAL, "Evaluate")
                    .enabled(true)
                    .checked(true),
            ),
            with_sc(
                CommandState::new(CALC_OP_DIFF, "Differentiate x")
                    .enabled(true)
                    .checked(false),
            ),
            with_sc(
                CommandState::new(TOGGLE_HIGH_CONTRAST, toggle_hc)
                    .enabled(true)
                    .checked(high_contrast),
            ),
            with_sc(CommandState::new(CYCLE_FONT_TIER, cycle_font).enabled(true)),
        ],
    )
}

#[test]
fn subsequence_scoring_is_deterministic_and_breaks_ties_by_command_id_ord() {
    let model = calc_palette_model(KeyMapProfile::Host, true, false);

    // Empty query lists every included command in strict CommandId Ord order.
    let empty_a = model.filter("");
    let empty_b = model.filter("");
    assert_eq!(empty_a, empty_b);
    let empty_ids: Vec<CommandId> = empty_a.iter().map(|m| m.state.id).collect();
    let mut sorted_ids = empty_ids.clone();
    sorted_ids.sort();
    assert_eq!(empty_ids, sorted_ids);
    assert_eq!(empty_ids.len(), 10);

    // Query "eval" matches both "Evaluate" entries with equal score and orders
    // calc.OpEval before kosmo.EvaluateSelection by CommandId Ord.
    let run1 = model.filter("eval");
    let run2 = model.filter("eval");
    assert_eq!(run1, run2);
    assert!(run1.len() >= 2);
    assert_eq!(run1[0].state.id, CALC_OP_EVAL);
    assert_eq!(run1[1].state.id, EVALUATE_SELECTION);
    assert_eq!(run1[0].score, run1[1].score);
    assert!(CALC_OP_EVAL < EVALUATE_SELECTION);

    // Case-folding produces identical scores regardless of query casing.
    assert_eq!(
        score_command("EVAL", "Evaluate"),
        score_command("eval", "Evaluate")
    );
    assert_eq!(
        score_command("hc", "Toggle High Contrast"),
        score_command("HC", "Toggle High Contrast")
    );
    assert!(score_command("hc", "Toggle High Contrast").is_some());
    assert!(score_command("xyz", "Evaluate").is_none());

    // Non-matching entries are filtered out; subsequence alignment never has
    // false negatives even when an earlier character repeats later at a word
    // boundary.
    assert!(score_command("acd", "axc d c").is_some());
    assert!(model.filter("zzz-no-match").is_empty());

    // Score depends strictly on (query, label), independent of CommandId or
    // enabled/checked/shortcut fields.
    let swapped = CommandPaletteModel::new(
        "Command Palette",
        vec![
            CommandState::new(EVALUATE_SELECTION, "Evaluate").enabled(false),
            CommandState::new(CALC_OP_EVAL, "Evaluate")
                .enabled(true)
                .checked(true)
                .shortcut(Some("Ctrl+E".to_string())),
        ],
    );
    let m = swapped.filter("eval");
    assert_eq!(m.len(), 2);
    assert_eq!(m[0].score, m[1].score);
    assert_eq!(m[0].state.id, CALC_OP_EVAL);
    assert_eq!(m[1].state.id, EVALUATE_SELECTION);

    // Whitespace is matched literally (not trimmed/tokenized), and case folding
    // follows `str::to_lowercase`.
    assert!(score_command("high contrast", "Toggle High Contrast").is_some());
    assert!(score_command("high  contrast", "Toggle High Contrast").is_none());
    assert!(score_command("   ", "Toggle High Contrast").is_none());
    assert!(score_command("ß", "Maß").is_some());
    assert!(score_command("ss", "Maß").is_none());

    // The commands that come last are behind all others, whatever the query is and
    // however well they match it.
    let removing = [EVALUATE_SELECTION, CALC_CLEAR_LINE];
    let with_last = calc_palette_model(KeyMapProfile::Host, true, false).with_last(&removing);
    let ids = |matches: Vec<PaletteMatch>| -> Vec<CommandId> {
        matches.iter().map(|found| found.state.id).collect()
    };
    let mut expected = empty_ids.clone();
    expected.retain(|id| !removing.contains(id));
    expected.extend([CALC_CLEAR_LINE, EVALUATE_SELECTION]);
    assert_eq!(ids(with_last.filter("")), expected);
    let listed: Vec<CommandId> = with_last.commands().iter().map(|st| st.id).collect();
    assert_eq!(listed, expected);
    let found = with_last.filter("cl");
    assert_eq!(found[0].state.id, CANCEL_JOB);
    assert_eq!(found.last().unwrap().state.id, CALC_CLEAR_LINE);
    assert!(found.last().unwrap().score > found[0].score);
    // Among themselves they are in the order of their scores.
    let found = ids(with_last.filter("e"));
    assert!(found.ends_with(&removing));
    assert_eq!(found[0], CALC_OP_EVAL);
    // One of them is the first when no other command matches.
    assert_eq!(ids(with_last.filter("clear")), [CALC_CLEAR_LINE]);

    // Duplicate CommandIds are deduplicated keeping the first supplied state.
    let deduped = CommandPaletteModel::new(
        "Command Palette",
        vec![
            CommandState::new(UNDO, "First Undo").enabled(true),
            CommandState::new(UNDO, "Second Undo").enabled(false),
            CommandState::new(REDO, "Redo").enabled(true),
        ],
    );
    assert_eq!(deduped.commands().len(), 2);
    let undo_entry = deduped
        .commands()
        .iter()
        .find(|c| c.id == UNDO)
        .expect("UNDO entry");
    assert_eq!(undo_entry.label, "First Undo");
    assert!(undo_entry.enabled);
}

fn real_opener_widget() -> WidgetId {
    let mut rt = Runtime::new();
    let mut app = SwatchApp::default();
    rt.round(&mut app, Input::new(MonoTime::ZERO)).finish(&app);
    rt.tree().root().unwrap()
}

#[test]
fn open_palette_captures_opener_target_dispatches_once_and_restores_focus_on_execute_or_cancel() {
    let surface = SurfaceId::new(1);
    let opener = real_opener_widget();
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(3), RegionGen::new(2));
    let target = MenuTarget::new(surface, Some(opener), eff_gen);

    // Execute path: query "undo", activate, verify single dispatch to captured
    // opener target, palette closes, and focus returns to opener.
    let mut palette =
        OpenPalette::open(calc_palette_model(KeyMapProfile::Host, true, false), target);
    assert_eq!(palette.target(), target);
    // Moving selection down then updating query resets selection to index 0 (or
    // None when no command matches).
    assert_eq!(palette.handle_nav(MENU_NEXT), PaletteNavOutcome::Moved);
    assert_eq!(palette.handle_nav(MENU_NEXT), PaletteNavOutcome::Moved);
    assert_eq!(palette.selected_index(), Some(2));
    palette.set_query("zzz-no-match");
    assert_eq!(palette.selected_index(), None);
    palette.set_query("e");
    assert_eq!(palette.selected_index(), Some(0));
    palette.set_query("undo");
    assert_eq!(palette.matches().len(), 1);
    assert_eq!(palette.selected_state().map(|s| s.id), Some(UNDO));
    assert_eq!(
        palette.handle_nav(MENU_ACTIVATE),
        PaletteNavOutcome::Activate(0)
    );

    let mut dispatched: Vec<(CommandId, MenuTarget)> = Vec::new();
    let res = palette.execute_selected(surface, eff_gen);
    if let Ok(entry) = res {
        dispatched.push(entry);
    }
    assert_eq!(res, Ok((UNDO, target)));
    assert_eq!(dispatched, vec![(UNDO, target)]);
    assert_eq!(dispatched[0].1.widget, Some(opener));
    assert!(palette.is_closed());
    assert_eq!(palette.selected_index(), None);

    // Subsequent execution on a closed palette dispatches nothing.
    assert_eq!(
        palette.execute_selected(surface, eff_gen),
        Err(MenuExecError::NotExecutable)
    );
    assert_eq!(dispatched.len(), 1);

    // Cancel path via DISMISS_OVERLAY returns captured opener target with 0 dispatch.
    let mut cancelled =
        OpenPalette::open(calc_palette_model(KeyMapProfile::Host, true, false), target);
    assert_eq!(cancelled.handle_nav(MENU_NEXT), PaletteNavOutcome::Moved);
    assert_eq!(cancelled.handle_nav(MENU_PREV), PaletteNavOutcome::Moved);
    assert_eq!(
        cancelled.handle_nav(DISMISS_OVERLAY),
        PaletteNavOutcome::Dismissed(target)
    );
    assert!(cancelled.is_closed());
    assert_eq!(cancelled.cancel(), None);

    // Direct cancel() also closes and returns opener target with 0 dispatch.
    let mut cancelled_direct = OpenPalette::open(
        calc_palette_model(KeyMapProfile::Device, true, false),
        target,
    );
    assert_eq!(cancelled_direct.cancel(), Some(target));
    assert!(cancelled_direct.is_closed());
}

#[test]
fn stale_effective_gen_or_surface_rejects_execution_with_zero_dispatch_and_closes() {
    let (s1, s2) = (SurfaceId::new(1), SurfaceId::new(2));
    let opener = real_opener_widget();
    let captured = EffectiveGen::new(Epoch::new(1), FocusGen::new(4), RegionGen::new(2));
    let target = MenuTarget::new(s1, Some(opener), captured);

    for (actual_surface, actual_gen) in [
        (
            s1,
            EffectiveGen::new(Epoch::new(2), FocusGen::new(4), RegionGen::new(2)),
        ),
        (
            s1,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(5), RegionGen::new(2)),
        ),
        (
            s1,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(4), RegionGen::new(3)),
        ),
        (s2, captured),
    ] {
        let mut open =
            OpenPalette::open(calc_palette_model(KeyMapProfile::Host, true, false), target);
        open.set_query("undo");
        let mut dispatched = 0_usize;
        let res = open.execute_selected(actual_surface, actual_gen);
        if res.is_ok() {
            dispatched += 1;
        }
        assert_eq!(
            res,
            Err(MenuExecError::StaleFocusGen {
                expected_surface: s1,
                expected_gen: captured,
                actual_surface,
                actual_gen,
            })
        );
        assert_eq!(dispatched, 0);
        assert!(open.is_closed());

        // sync_focus also closes on any surface or EffectiveGen change.
        let mut synced =
            OpenPalette::open(calc_palette_model(KeyMapProfile::Host, true, false), target);
        assert!(!synced.sync_focus(s1, captured));
        assert!(!synced.is_closed());
        assert!(synced.sync_focus(actual_surface, actual_gen));
        assert!(synced.is_closed());
        assert!(!synced.sync_focus(actual_surface, actual_gen));
    }
}

#[test]
fn disabled_entry_remains_listed_and_refuses_execution_with_zero_dispatch() {
    let surface = SurfaceId::new(1);
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(2), RegionGen::new(1));
    let target = MenuTarget::new(surface, Some(real_opener_widget()), eff_gen);

    let mut open = OpenPalette::open(
        calc_palette_model(KeyMapProfile::Host, false, false),
        target,
    );
    open.set_query("clear");
    assert_eq!(open.matches().len(), 1);
    assert_eq!(open.matches()[0].state.id, CALC_CLEAR_LINE);
    assert!(!open.matches()[0].state.enabled);

    let mut dispatched = 0_usize;
    let res = open.execute_selected(surface, eff_gen);
    if res.is_ok() {
        dispatched += 1;
    }
    assert_eq!(res, Err(MenuExecError::Disabled(CALC_CLEAR_LINE)));
    assert_eq!(dispatched, 0);
    assert!(!open.is_closed());

    // Shell StopActiveApp disabled entry behaves identically.
    let shell_model = CommandPaletteModel::new(
        "Command Palette",
        vec![
            CommandState::new(SHELL_SWITCH_APP_CALC, "Calculator").enabled(false),
            CommandState::new(SHELL_STOP_ACTIVE_APP, "Stop Active App").enabled(false),
            CommandState::new(SHELL_OPEN_ABOUT, "About...").enabled(true),
        ],
    );
    let mut shell_open = OpenPalette::open(shell_model, target);
    shell_open.set_query("stop");
    assert_eq!(shell_open.matches().len(), 1);
    assert_eq!(
        shell_open.execute_selected(surface, eff_gen),
        Err(MenuExecError::Disabled(SHELL_STOP_ACTIVE_APP))
    );
    assert!(!shell_open.is_closed());
}

#[test]
fn palette_snapshot_ends_a_line_with_the_reason_only_while_the_entry_is_disabled() {
    let model = CommandPaletteModel::new(
        "Command Palette",
        vec![
            CommandState::new(CALC_CLEAR_LINE, "Clear Line")
                .disabled_because("The line is empty")
                .enabled(true),
            CommandState::new(REDO, "Redo").enabled(false),
            CommandState::new(UNDO, "Undo")
                .checked(false)
                .shortcut(Some("Ctrl+Z".to_string()))
                .disabled_because("Nothing to undo"),
        ],
    );
    assert_eq!(
        model.snapshot_text(KeyMapProfile::Host),
        r#"palette "Command Palette" profile=Host
  command calc.ClearLine "Clear Line" enabled=true checked=none shortcut=none
  command kosmo.Redo "Redo" enabled=false checked=none shortcut=none
  command kosmo.Undo "Undo" enabled=false checked=false shortcut=Ctrl+Z reason="Nothing to undo"
"#
    );
}

#[test]
fn filter_matches_and_scores_the_label_without_the_reason() {
    let clear = CommandState::new(CALC_CLEAR_LINE, "Clear Line");
    let evaluate = CommandState::new(EVALUATE_SELECTION, "Evaluate");
    let plain = CommandPaletteModel::new("Command Palette", vec![clear.clone(), evaluate.clone()]);
    let blocked = evaluate.disabled_because("The line is empty");
    let model = CommandPaletteModel::new("Command Palette", vec![clear, blocked.clone()]);

    // "line" is in the name of one command and in the reason of the other.
    let ids: Vec<CommandId> = model.filter("line").iter().map(|m| m.state.id).collect();
    assert_eq!(ids, [CALC_CLEAR_LINE]);
    assert!(model.filter("empty").is_empty());

    // The reason changes neither the match of the name nor its score, and the
    // match carries it for the row.
    let found = model.filter("eval");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].state, blocked);
    assert_eq!(found[0].score, plain.filter("eval")[0].score);
}

#[test]
fn palette_entry_with_a_reason_refuses_execution_until_it_is_enabled_again() {
    let surface = SurfaceId::new(1);
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(2), RegionGen::new(1));
    let target = MenuTarget::new(surface, None, eff_gen);
    let state = CommandState::new(UNDO, "Undo").disabled_because("Nothing to undo");
    let open_with = |state: CommandState| {
        OpenPalette::open(
            CommandPaletteModel::new("Command Palette", vec![state]),
            target,
        )
    };

    let mut open = open_with(state.clone());
    let refusal = open.execute_selected(surface, eff_gen).unwrap_err();
    assert_eq!(refusal, MenuExecError::Disabled(UNDO));
    assert_eq!(refusal.to_string(), "disabled:kosmo.Undo");
    assert!(!open.is_closed());
    assert_eq!(open.selected_state(), Some(&state));

    let mut open = open_with(state.enabled(true));
    assert_eq!(open.execute_selected(surface, eff_gen), Ok((UNDO, target)));
    assert!(open.is_closed());
}

#[test]
fn canonical_palette_excludes_meta_row_bound_placeholder_and_unspawned_commands() {
    let model = calc_palette_model(KeyMapProfile::Host, true, false);
    let ids: Vec<CommandId> = model.filter("").into_iter().map(|m| m.state.id).collect();
    for excluded in [
        OPEN_CONTEXT_MENU,
        SCROLL_UP,
        SCROLL_DOWN,
        SCROLL_PAGE_UP,
        SCROLL_PAGE_DOWN,
        CALC_REUSE_INPUT,
        CALC_REUSE_RESULT,
        SHELL_SWITCH_APP,
        SHELL_SWITCH_APP_CALC,
        SHELL_SWITCH_APP_NOTES,
        SHELL_STOP_ACTIVE_APP,
        SHELL_OPEN_ABOUT,
    ] {
        assert!(!ids.contains(&excluded), "unexpected excluded {excluded}");
    }
}

#[derive(Default)]
struct NoopPort;
impl JobPort for NoopPort {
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct TokenSwatch;

impl Control<SwatchApp> for TokenSwatch {
    type State = ();
    fn kind(&self) -> Kind {
        Kind::new("swatch")
    }
    fn layout(&self, _: &()) -> Node<'_> {
        Node::Fixed(Size::new(Fx::from_units(48 * 64), Fx::from_units(48 * 64)).unwrap())
    }
    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        let r = Rect::new(Point::default(), cx.size());
        cx.fill_rect(r, ColorToken::Background);
        let glyph_px = cx.font_size(kosmo_ui::FontSize::Body);
        if let Some(inner_size) = Size::new(glyph_px, glyph_px) {
            let inner = Rect::new(Point::default(), inner_size);
            cx.fill_rect(inner, ColorToken::Accent);
        }
    }
}

struct SwatchApp {
    appearance: Appearance,
}

impl Default for SwatchApp {
    fn default() -> Self {
        Self {
            appearance: Appearance::STANDARD,
        }
    }
}

impl App for SwatchApp {
    type Message = ();
    type Control = TokenSwatch;
    type Port = NoopPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
    fn view(&self) -> View<TokenSwatch> {
        View::new(Key::new(0), TokenSwatch)
    }
    fn appearance(&self) -> Appearance {
        self.appearance
    }
}

struct MiniPlatform {
    batches: VecDeque<Vec<PlatformEvent>>,
    buffers: BTreeMap<SurfaceId, (BufferDesc, Vec<u8>)>,
    presents: Vec<(SurfaceId, Vec<u8>)>,
}

impl MiniPlatform {
    fn new(surfaces: &[(SurfaceId, u32, u32)]) -> Self {
        let mut buffers = BTreeMap::new();
        let mut init = Vec::new();
        for &(id, w, h) in surfaces {
            let desc = BufferDesc::new(w, h, w * 4, PixelFormat::Rgba8Premul).unwrap();
            buffers.insert(id, (desc, vec![0_u8; desc.byte_len() as usize]));
            init.push(PlatformEvent::Configure {
                surface: id,
                size: PixelSize::new(w, h).unwrap(),
            });
        }
        Self {
            batches: VecDeque::from([init]),
            buffers,
            presents: Vec::new(),
        }
    }

    fn release_all(&mut self) {
        let batch: Vec<PlatformEvent> = self
            .buffers
            .keys()
            .copied()
            .map(|surface| PlatformEvent::Released { surface })
            .collect();
        self.batches.push_back(batch);
    }
}

impl EventSource for MiniPlatform {
    fn wait(
        &mut self,
        _: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        if let Some(batch) = self.batches.pop_front() {
            out.extend(batch);
            Ok(WaitEnd::Events)
        } else {
            Ok(WaitEnd::Idle)
        }
    }
}

impl Clock for MiniPlatform {
    fn now(&self) -> MonoTime {
        MonoTime::ZERO
    }
}

impl ResourceProvider for MiniPlatform {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        match id.name() {
            SANS_FILE => Ok(SANS_BYTES),
            MONO_FILE => Ok(MONO_BYTES),
            MATH_FILE => Ok(MATH_BYTES),
            _ => Err(PlatformError::NotFound),
        }
    }
}

impl SurfacePort for MiniPlatform {
    fn create_surface(&mut self, _: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        Err(PlatformError::Unsupported)
    }
    fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl Presenter for MiniPlatform {
    fn buffer(&mut self, surface: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        let (desc, bytes) = self
            .buffers
            .get_mut(&surface)
            .ok_or(PlatformError::StaleHandle)?;
        Ok(PixelBufferMut { desc: *desc, bytes })
    }

    fn present(&mut self, surface: SurfaceId, _: &[DamageRect]) -> Result<(), PlatformError> {
        let (_, bytes) = self
            .buffers
            .get(&surface)
            .ok_or(PlatformError::StaleHandle)?;
        self.presents.push((surface, bytes.clone()));
        Ok(())
    }

    fn request_frame(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl AccessibilitySink for MiniPlatform {
    fn update(&mut self, _: SurfaceId, _: TreeUpdate) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl ClipboardPort for MiniPlatform {
    fn set_clipboard(&mut self, _: SurfaceId, _: ClipboardSnapshot) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }

    fn get_clipboard(
        &mut self,
        _: SurfaceId,
        _: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

impl Capabilities for MiniPlatform {
    fn caps(&self) -> PlatformCaps {
        PlatformCaps::new(
            vec![PixelFormat::Rgba8Premul],
            PixelSize::new(100, 100).unwrap(),
        )
    }
}

impl Platform for MiniPlatform {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[test]
fn shell_repaints_every_configured_surface_on_color_only_and_font_tier_appearance_switches() {
    let (s1, s2) = (SurfaceId::new(1), SurfaceId::new(2));
    let mut platform = MiniPlatform::new(&[(s1, 48, 48), (s2, 48, 48)]);
    let mut shell = Shell::new(SwatchApp::default(), NoopPort);

    // Round 1: initial draw in Standard appearance covers both configured surfaces.
    shell.run_round(&mut platform, None).unwrap();
    assert_eq!(platform.presents.len(), 2);
    let std_s1 = platform.presents[0].1.clone();
    let std_s2 = platform.presents[1].1.clone();

    // Release buffers and run an idle round without changing appearance: 0 repaints.
    platform.release_all();
    platform.presents.clear();
    shell.run_round(&mut platform, None).unwrap();
    assert!(platform.presents.is_empty());

    // Switch Standard -> HighContrast (color-only token change, no view mutation):
    // both configured surfaces must repaint whole with the new high-contrast colors.
    shell.app_mut().appearance = shell.app().appearance.toggle_high_contrast();
    assert_eq!(shell.app().appearance.contrast, ContrastMode::HighContrast);
    shell.run_round(&mut platform, None).unwrap();
    assert_eq!(platform.presents.len(), 2);
    assert_eq!(platform.presents[0].0, s1);
    assert_eq!(platform.presents[1].0, s2);
    assert_ne!(platform.presents[0].1, std_s1);
    assert_ne!(platform.presents[1].1, std_s2);
    let hc_s1 = platform.presents[0].1.clone();

    // Release and cycle FontTier (Standard -> Large): repaints both surfaces again.
    platform.release_all();
    platform.presents.clear();
    shell.run_round(&mut platform, None).unwrap();
    assert!(platform.presents.is_empty());

    shell.app_mut().appearance = shell.app().appearance.cycle_font_tier();
    assert_eq!(shell.app().appearance.font_tier, FontTier::Large);
    shell.run_round(&mut platform, None).unwrap();
    assert_eq!(platform.presents.len(), 2);
    assert_ne!(platform.presents[0].1, hc_s1);

    // Full FontTier cycle wraps back to Standard.
    let mut tier = FontTier::Standard;
    for expected in [
        FontTier::Large,
        FontTier::ExtraLarge,
        FontTier::Double,
        FontTier::Standard,
    ] {
        tier = tier.next();
        assert_eq!(tier, expected);
    }

    #[cfg(feature = "call-probes")]
    {
        // Trigger palette_execute and l10n_format probes and assert all three
        // new kosmo-ui probes were recorded.
        let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(1), RegionGen::new(1));
        let mut open = OpenPalette::open(
            calc_palette_model(KeyMapProfile::Host, true, false),
            MenuTarget::new(s1, None, eff_gen),
        );
        open.set_query("undo");
        assert!(open.execute_selected(s1, eff_gen).is_ok());

        let recorded = kosmo_testkit::probes::recorded();
        for probe in [
            "kosmo-ui::appearance_switch",
            "kosmo-ui::palette_execute",
            "kosmo-ui::l10n_format",
        ] {
            assert!(
                recorded.contains(&probe),
                "expected probe {probe} in {recorded:?}"
            );
        }
    }
}
