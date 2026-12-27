use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
use kosmo_sdk::kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, MAX_CLIPBOARD_BYTES, PixelBufferMut, PixelSize, Platform, PlatformCaps,
    PlatformError, PlatformEvent, Presenter, ResourceId, ResourceProvider, Stamp, SurfaceId,
    SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_sdk::kosmo_types::{
    DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    NamedKey, PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    COPY, CUT, CommandState, KeyMapProfile, MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN, PASTE, Shell,
    UndoOutcome,
};

use super::*;
use crate::{
    CalcAuxSurfaces, ClipboardOfferSource, DIGITS_06, SURFACE_FORMAT, SURFACE_HEIGHT,
    SURFACE_WIDTH, main_surface, resources, run_to_idle, step_aux_surfaces,
};
use kosmo_sdk::kosmo_math_model::number_format::NumberFormat;
use kosmo_sdk::kosmo_math_model::{Completeness, EditBuffer, Item, MAX_ITEMS, MAX_PARSE_DEPTH};

struct StillClock;

impl JobClock for StillClock {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(StillClock)
    }
}

/// Headless backend wrapper that can inject a one-shot `set_clipboard` error
/// or replace/clear the stored clipboard directly for deterministic testing of
/// error paths and foreign-type offers without requiring `test-hooks`.
struct TestClipboardPlatform {
    inner: HeadlessBackend,
    fail_next_set: Option<PlatformError>,
    custom_offer_override: Option<Vec<String>>,
}

impl TestClipboardPlatform {
    fn new() -> Self {
        let caps = PlatformCaps::new(
            vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul],
            PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).expect("pixel size"),
        );
        Self {
            inner: HeadlessBackend::new(caps, resources()),
            fail_next_set: None,
            custom_offer_override: None,
        }
    }

    fn inject(&mut self, event: PlatformEvent) {
        self.inner.inject(event).expect("inject event");
    }

    fn advance_ns(&mut self, delta: u64) -> MonoTime {
        let next = self.inner.now().saturating_add_nanos(delta);
        self.inner.advance_to(next).expect("advance clock");
        next
    }

    fn clear_clipboard(&mut self, main: SurfaceId) {
        // Override with empty offer and remove snapshot via shutdown/reseed is heavy;
        // instead model server Clear via explicit empty offer override.
        let _ = main;
        self.custom_offer_override = Some(Vec::new());
    }
}

impl Capabilities for TestClipboardPlatform {
    fn caps(&self) -> PlatformCaps {
        self.inner.caps()
    }
}

impl Clock for TestClipboardPlatform {
    fn now(&self) -> MonoTime {
        self.inner.now()
    }
}

impl ResourceProvider for TestClipboardPlatform {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.inner.resource(id)
    }
}

impl SurfacePort for TestClipboardPlatform {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        self.inner.create_surface(req)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
        self.inner.destroy_surface(surface)
    }
}

impl Presenter for TestClipboardPlatform {
    fn buffer(&mut self, surface: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        self.inner.buffer(surface)
    }

    fn present(&mut self, surface: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        self.inner.present(surface, damage)
    }

    fn request_frame(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
        self.inner.request_frame(surface)
    }
}

impl AccessibilitySink for TestClipboardPlatform {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        self.inner.update(surface, update)
    }
}

impl EventSource for TestClipboardPlatform {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        self.inner.wait(deadline, out)
    }
}

impl ClipboardPort for TestClipboardPlatform {
    fn set_clipboard(
        &mut self,
        surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        if let Some(err) = self.fail_next_set.take() {
            return Err(err);
        }
        self.custom_offer_override = None;
        self.inner.set_clipboard(surface, snapshot)
    }

    fn get_clipboard(
        &mut self,
        surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        if let Some(ref custom) = self.custom_offer_override
            && custom.is_empty()
        {
            return Ok(None);
        }
        self.inner.get_clipboard(surface, wanted_type)
    }
}

impl Platform for TestClipboardPlatform {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.inner.shutdown()
    }
}

impl ClipboardOfferSource for TestClipboardPlatform {
    fn clipboard_offer_types(&self) -> &[String] {
        if let Some(ref custom) = self.custom_offer_override {
            custom.as_slice()
        } else {
            self.inner.clipboard_offer_types()
        }
    }
}

struct CalcHarness {
    shell: Shell<Calculator<ControllableBackend>>,
    platform: TestClipboardPlatform,
    main: SurfaceId,
    aux: CalcAuxSurfaces,
    focus_gen: u64,
}

impl CalcHarness {
    fn new() -> Self {
        let jobs = Jobs::new(JobLayer::new(
            ControllableBackend::new(),
            Box::new(StillClock),
        ))
        .unwrap();
        let shell = Shell::new(Calculator::new(jobs.session()), jobs);
        let mut platform = TestClipboardPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let aux = CalcAuxSurfaces::new(platform.caps().output());
        let mut h = Self {
            shell,
            platform,
            main,
            aux,
            focus_gen: 1,
        };
        let stamp = Stamp::new(Epoch::new(1), FocusGen::new(h.focus_gen));
        h.platform.inject(PlatformEvent::FocusIn {
            surface: h.main,
            stamp,
        });
        h.settle();
        h
    }

    fn current_stamp(&self) -> Stamp {
        Stamp::new(Epoch::new(1), FocusGen::new(self.focus_gen))
    }

    fn settle(&mut self) {
        run_to_idle(
            &mut self.shell,
            &mut self.platform,
            self.main,
            &mut self.aux,
        )
        .expect("run_to_idle");
    }

    fn step_once(&mut self) {
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(&mut self.platform, deadline)
            .expect("run_round");
        let _ = step_aux_surfaces(
            &mut self.aux,
            &mut self.shell,
            &mut self.platform,
            self.main,
            &end,
        );
    }

    fn inject_char(&mut self, surface: SurfaceId, ch: char, mods: u16) {
        let t = self.platform.advance_ns(10_000_000);
        let stamp = self.current_stamp();
        self.platform.inject(PlatformEvent::Key {
            surface,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x04),
                meaning: KeyMeaning::Char(ch),
                mods: ModSet::from_bits(mods),
                action: KeyAction::Press,
                time: t,
                synthetic: false,
            },
        });
    }

    fn inject_named(&mut self, surface: SurfaceId, named: NamedKey, mods: u16) {
        let t = self.platform.advance_ns(10_000_000);
        let stamp = self.current_stamp();
        self.platform.inject(PlatformEvent::Key {
            surface,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x28),
                meaning: KeyMeaning::Named(named),
                mods: ModSet::from_bits(mods),
                action: KeyAction::Press,
                time: t,
                synthetic: false,
            },
        });
    }

    fn press_char(&mut self, surface: SurfaceId, ch: char, mods: u16) {
        self.inject_char(surface, ch, mods);
        self.settle();
    }

    fn press_named(&mut self, surface: SurfaceId, named: NamedKey, mods: u16) {
        self.inject_named(surface, named, mods);
        self.settle();
    }

    fn type_text(&mut self, surface: SurfaceId, text: &str) {
        for ch in text.chars() {
            self.press_char(surface, ch, 0);
        }
    }

    fn open_palette(&mut self) -> SurfaceId {
        self.press_char(self.main, 'p', 0x01);
        let pal_surface = self
            .aux
            .palette_surface()
            .expect("command palette popup must open");
        self.focus_gen += 1;
        let stamp = self.current_stamp();
        self.platform.inject(PlatformEvent::FocusOut {
            surface: self.main,
            stamp,
        });
        self.platform.inject(PlatformEvent::FocusIn {
            surface: pal_surface,
            stamp,
        });
        self.settle();
        pal_surface
    }

    fn close_palette(&mut self) {
        if let Some(pal_surface) = self.aux.palette_surface() {
            self.press_named(pal_surface, NamedKey::CANCEL, 0);
        }
        assert!(self.aux.palette_surface().is_none());
        self.focus_gen += 1;
        let stamp = self.current_stamp();
        self.platform.inject(PlatformEvent::FocusIn {
            surface: self.main,
            stamp,
        });
        self.settle();
    }

    /// Goes from the input line to the newest entry of the history with the key that
    /// switches, which stops at the result on the way.
    fn switch_to_history(&mut self) {
        assert_eq!(self.shell.app().focused_place(), FocusPlace::Line);
        self.press_char(self.main, ']', 0x01);
        assert_eq!(self.shell.app().focused_place(), FocusPlace::Result);
        self.press_char(self.main, ']', 0x01);
    }

    /// Goes back from the newest entry of the history to the input line.
    fn switch_to_line(&mut self) {
        self.press_char(self.main, '[', 0x01);
        assert_eq!(self.shell.app().focused_place(), FocusPlace::Result);
        self.press_char(self.main, '[', 0x01);
        assert_eq!(self.shell.app().focused_place(), FocusPlace::Line);
    }

    fn submit_and_deliver_value(&mut self, expr: &str, value_text: &str) -> GroupId {
        self.submit_and_deliver(expr, "value", value_text)
    }

    /// Submits `expr`, whose job answers with a line of the kind `head` with
    /// the fields `fields` after its versions.
    fn submit_and_deliver(&mut self, expr: &str, head: &str, fields: &str) -> GroupId {
        self.shell.app_mut().pad.clear().unwrap();
        self.shell.app_mut().pad.insert_text(expr).unwrap();
        let versions = self.shell.app().pad.versions();
        let line = format!(
            "{head}\t{}\t{}\t{}\t{fields}\n",
            versions.source.get(),
            versions.context.get(),
            versions.settings.get()
        );
        let echoed = EchoedVersions::new(
            versions.source.get(),
            versions.context.get(),
            versions.settings.get(),
        );
        let order = self.shell.port().layer().backend().received();
        self.shell.port_mut().layer_mut().controllable().plan(
            order,
            Plan::new().request(RequestReport::new(
                OutcomeKind::Value,
                ErrorClass::NoError,
                Some(line.into_bytes()),
                echoed,
            )),
        );
        self.press_named(self.main, NamedKey::EXECUTE, 0);
        self.shell
            .app()
            .scratchpad()
            .latest()
            .expect("job accepted")
    }

    fn command_state(&self, id: CommandId, profile: KeyMapProfile) -> CommandState {
        self.shell
            .app()
            .command_states(profile)
            .into_iter()
            .find(|st| st.id == id)
            .expect("command state present")
    }
}

#[test]
fn pair_01_formula_to_formula() {
    let mut h = CalcHarness::new();
    h.type_text(h.main, "1+2*3");

    // Select "2*3" (items 2..5) and copy -> offers math + text/plain.
    h.shell.app_mut().pad.move_to_end();
    h.shell.app_mut().pad.extend_left();
    h.shell.app_mut().pad.extend_left();
    h.shell.app_mut().pad.extend_left();
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(
        h.platform.clipboard_offer_types(),
        [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
    );

    // Move to start, replace line with "10+", and paste -> negotiates math v1
    // (`insert_fragment` groups the binary expression `2*3` as `(2*3)`).
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "10+");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "10+(2*3)");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_KOSMO_MATH_V1)
    );
    // Atomic undo reverts pasted fragment in one step.
    assert_eq!(h.shell.app_mut().pad.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(h.shell.app().input().value(), "10+\u{25a1}");

    // Grouping check: pasting "x+1" after "2*" via math v1 inserts brackets.
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "x+1");
    h.press_char(h.main, 'c', 0x01);
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "2*");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "2*(x+1)");

    // Cut commits deletion ONLY after set_clipboard returns Ok(()).
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "7+8");
    h.platform.fail_next_set = Some(PlatformError::Exhausted);
    h.press_char(h.main, 'x', 0x01);
    assert_eq!(
        h.shell.app().last_copy_error(),
        Some(CopyError::Platform(PlatformError::Exhausted))
    );
    assert_eq!(
        h.shell.app().input().value(),
        "7+8",
        "failed Cut must leave Formula intact"
    );

    h.press_char(h.main, 'x', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), None);
    assert_eq!(h.shell.app().input().value(), "\u{25a1}");
    assert_eq!(h.shell.app_mut().pad.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(h.shell.app().input().value(), "7+8");

    // Mutating Formula after Cut/Copy leaves sealed clipboard snapshot unchanged.
    h.type_text(h.main, "+9");
    h.shell.app_mut().pad.clear().unwrap();
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "7+8");
}

#[test]
fn pair_02_formula_to_text_input() {
    let mut h = CalcHarness::new();
    h.type_text(h.main, "6*7");
    h.press_char(h.main, 'x', 0x01);
    assert_eq!(h.shell.app().input().value(), "\u{25a1}");
    assert_eq!(
        h.platform.clipboard_offer_types(),
        [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
    );

    // Open CommandPalette (Popup surface holds focus) and paste into query TextInput.
    let pal = h.open_palette();
    h.type_text(pal, "ab");
    h.shell
        .app_mut()
        .active_palette
        .as_mut()
        .unwrap()
        .query
        .set_selection(1, 2);
    h.press_char(pal, 'v', 0x01);
    assert_eq!(
        h.shell.app().active_palette().unwrap().query().text(),
        "a6*7"
    );
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_TEXT_PLAIN)
    );
    // Atomic undo on TextInput query reverts the paste in one step.
    h.press_char(pal, 'z', 0x01);
    assert_eq!(h.shell.app().active_palette().unwrap().query().text(), "ab");
    h.close_palette();
}

#[test]
fn pair_03_result_view_to_formula() {
    let mut h = CalcHarness::new();
    let _job = h.submit_and_deliver_value("6*7", "42");
    assert_eq!(
        h.shell.app().result().text(),
        Some("value (source 1, settings 0): 42")
    );
    assert!(h.shell.app().can_copy());
    assert!(
        !h.shell.app().can_cut(),
        "Cut must be disabled on read-only ResultView"
    );

    // Attempting Cut on read-only ResultView records CopyError::ReadOnly without mutating line.
    h.press_char(h.main, 'x', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::ReadOnly));
    assert_eq!(h.shell.app().input().value(), "6*7");

    // Copy exports current ResultView exact value "42" as math v1 + text/plain.
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), None);
    let history_before = h.shell.app().scratchpad().history().to_vec();

    // Paste into Formula negotiates math v1 and leaves history unchanged.
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "10+");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "10+42");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_KOSMO_MATH_V1)
    );
    assert_eq!(
        h.shell.app().scratchpad().history(),
        history_before.as_slice()
    );
    assert_eq!(h.shell.app_mut().pad.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(h.shell.app().input().value(), "10+\u{25a1}");
}

#[test]
fn a_copy_of_a_value_takes_its_condition_along() {
    let mut h = CalcHarness::new();
    let copied = |h: &mut CalcHarness| {
        let math = h.platform.get_clipboard(h.main, MIME_KOSMO_MATH_V1);
        let plain = h.platform.get_clipboard(h.main, MIME_TEXT_PLAIN);
        let text = |data: Result<Option<ClipboardData>, PlatformError>| {
            let bytes = data.expect("get clipboard")?.bytes;
            Some(String::from_utf8(bytes).expect("UTF-8"))
        };
        (text(math), text(plain))
    };
    let whole = "log(x)\ncondition: x != 0\nassumptions: x: real";
    let conditioned = "function-value\tlog(x)\tx != 0\tx: real";
    h.submit_and_deliver("log(x)", "answer", conditioned);
    assert!(h.shell.app().can_copy());
    assert!(!h.shell.app().can_cut());
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), None);
    // The text with its condition is no expression, so it is not offered as
    // mathematics.
    assert_eq!(copied(&mut h), (None, Some(whole.to_string())));
    // So it is while the whole value is selected, and a part of it goes alone.
    h.press_char(h.main, ']', 0x01);
    for (key, copy) in [
        (NamedKey::UP, (None, Some(whole.to_string()))),
        (NamedKey::DOWN, (None, Some("log".to_string()))),
    ] {
        h.press_named(h.main, key, 0);
        h.press_char(h.main, 'c', 0x01);
        assert_eq!(copied(&mut h), copy);
    }
    h.press_char(h.main, '[', 0x01);

    // The value of a kind that is no input is copied as text alone, also
    // when its text is an expression.
    let factors = "(-1 + x)*(1 + x)";
    h.submit_and_deliver(
        "x^2-1",
        "answer",
        &format!("factorization\t{factors}\t-\t-"),
    );
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(copied(&mut h), (None, Some(factors.to_string())));

    // An expression without a condition is mathematics as before.
    h.submit_and_deliver("sin(x)", "answer", "function-value\tsin(x)\ttrue\t-");
    h.press_char(h.main, 'c', 0x01);
    let sine = Some("sin(x)".to_string());
    assert_eq!(copied(&mut h), (sine.clone(), sine));

    // The entries of the history give the same copies, the newest first.
    h.shell.app_mut().pad.clear().unwrap();
    h.switch_to_history();
    for (at, expected) in ["sin(x)", factors, whole].into_iter().enumerate() {
        if at > 0 {
            h.press_char(h.main, ']', 0x01);
        }
        assert!(h.shell.app().focused_history_entry().is_some());
        h.press_char(h.main, 'c', 0x01);
        assert_eq!(copied(&mut h).1.as_deref(), Some(expected));
    }
}

#[test]
fn pair_04_result_view_to_text_input() {
    let mut h = CalcHarness::new();
    let _job = h.submit_and_deliver_value("6*7", "42");
    h.press_char(h.main, 'c', 0x01);

    let pal = h.open_palette();
    h.press_char(pal, 'v', 0x01);
    assert_eq!(h.shell.app().active_palette().unwrap().query().text(), "42");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_TEXT_PLAIN)
    );
    assert_eq!(
        h.shell.app().result().text(),
        Some("value (source 1, settings 0): 42")
    );
    h.close_palette();
}

#[test]
fn pair_05_history_entry_to_formula() {
    let mut h = CalcHarness::new();
    let job_id = h.submit_and_deliver_value("2+3", "5");
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "9+");

    // Focusing a Scratchpad history row via real focus navigation (Ctrl+] = FOCUS_NEXT,
    // which stops at the result on the way) disables Cut and preserves history_entry_menu_model.
    let menu_before = h
        .shell
        .app()
        .history_entry_menu_model(job_id, KeyMapProfile::Host)
        .snapshot_text(KeyMapProfile::Host);
    h.switch_to_history();
    assert_eq!(h.shell.app().focused_history_entry(), Some(job_id));
    assert!(h.shell.app().can_copy());
    assert!(!h.shell.app().can_cut());
    h.press_char(h.main, 'x', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::ReadOnly));

    h.press_char(h.main, 'c', 0x01);
    let history_before = h.shell.app().scratchpad().history().to_vec();

    // Return focus to the formula input via Ctrl+[ (FOCUS_PREV) -> clears focused_history_entry.
    h.switch_to_line();
    assert_eq!(h.shell.app().focused_history_entry(), None);
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "9+5");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_KOSMO_MATH_V1)
    );
    assert_eq!(
        h.shell.app().scratchpad().history(),
        history_before.as_slice()
    );
    assert_eq!(
        h.shell
            .app()
            .history_entry_menu_model(job_id, KeyMapProfile::Host)
            .snapshot_text(KeyMapProfile::Host),
        menu_before
    );
    assert_eq!(h.shell.app_mut().pad.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(h.shell.app().input().value(), "9+\u{25a1}");

    // Undo while focused on a history row clears focused_history_entry and returns focus to input.
    h.switch_to_history();
    assert_eq!(h.shell.app().focused_history_entry(), Some(job_id));
    h.press_char(h.main, 'z', 0x01);
    assert_eq!(h.shell.app().focused_history_entry(), None);

    // So does pasting there, and what is typed next follows what was pasted.
    h.switch_to_history();
    assert_eq!(h.shell.app().focused_history_entry(), Some(job_id));
    let before = h.shell.app().input().value().to_owned();
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(h.shell.app().focused_history_entry(), Some(job_id));
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().focused_history_entry(), None);
    let pasted = h.shell.app().input().value().to_owned();
    assert_ne!(pasted, before);
    h.type_text(h.main, "+1");
    assert_eq!(h.shell.app().input().value(), format!("{pasted}+1"));
}

#[test]
fn pair_06_history_entry_to_text_input() {
    let mut h = CalcHarness::new();
    let job_id = h.submit_and_deliver_value("4*5", "20");
    h.switch_to_history();
    assert_eq!(h.shell.app().focused_history_entry(), Some(job_id));
    h.press_char(h.main, 'c', 0x01);
    let history_before = h.shell.app().scratchpad().history().to_vec();

    let pal = h.open_palette();
    assert_eq!(
        h.shell.app().focused_history_entry(),
        Some(job_id),
        "the commands of the palette are for the entry that is still selected"
    );
    h.press_char(pal, 'v', 0x01);
    assert_eq!(h.shell.app().active_palette().unwrap().query().text(), "20");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_TEXT_PLAIN)
    );
    assert_eq!(
        h.shell.app().scratchpad().history(),
        history_before.as_slice()
    );
    h.close_palette();

    // What was pasted went into the query alone, and the entry is still selected.
    // What is typed then goes into the input line.
    assert_eq!(h.shell.app().focused_history_entry(), Some(job_id));
    h.type_text(h.main, "+1");
    assert_eq!(h.shell.app().focused_history_entry(), None);
    assert_eq!(h.shell.app().input().value(), "4*5+1");
}

#[test]
fn pair_08_text_input_to_formula() {
    let mut h = CalcHarness::new();
    let pal = h.open_palette();
    h.type_text(pal, "3+4");

    // Failed Cut from TextInput preserves query text.
    h.platform.fail_next_set = Some(PlatformError::InvalidArgument);
    h.press_char(pal, 'x', 0x01);
    assert_eq!(
        h.shell.app().last_copy_error(),
        Some(CopyError::Platform(PlatformError::InvalidArgument))
    );
    assert_eq!(
        h.shell.app().active_palette().unwrap().query().text(),
        "3+4"
    );

    // Successful Cut seals text/plain and empties palette query atomically.
    h.press_char(pal, 'x', 0x01);
    assert_eq!(h.shell.app().active_palette().unwrap().query().text(), "");
    assert_eq!(h.platform.clipboard_offer_types(), [MIME_TEXT_PLAIN]);
    h.close_palette();

    // Formula falls back to text/plain and inserts valid expression with atomic undo.
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "3+4");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_TEXT_PLAIN)
    );
    assert_eq!(h.shell.app_mut().pad.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(h.shell.app().input().value(), "\u{25a1}");

    // Invalid math syntax copied from TextInput is rejected cleanly by Formula.
    let pal2 = h.open_palette();
    h.type_text(pal2, "bad@@@");
    h.press_char(pal2, 'c', 0x01);
    h.close_palette();

    h.type_text(h.main, "1+1");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(
        h.shell.app().last_paste_error(),
        Some(PasteError::ReadBackFailed)
    );
    assert_eq!(h.shell.app().input().value(), "1+1");
}

#[test]
fn clipboard_unsupported_type_fallback_to_plain_text() {
    let mut h = CalcHarness::new();

    // (a) [application/x-custom-unknown;v=9, text/plain] -> both Formula and TextInput paste text/plain.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(
                vec![
                    "application/x-custom-unknown;v=9".to_owned(),
                    MIME_TEXT_PLAIN.to_owned(),
                ],
                b"12+3".to_vec(),
            ),
        )
        .expect("seed custom + text/plain");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().input().value(), "12+3");
    assert_eq!(
        h.shell.app().last_clipboard_media_type(),
        Some(MIME_TEXT_PLAIN)
    );
    let pal = h.open_palette();
    h.press_char(pal, 'v', 0x01);
    assert_eq!(
        h.shell.app().active_palette().unwrap().query().text(),
        "12+3"
    );
    h.close_palette();

    // (b) [application/x-kosmo-math;v=1, text/plain] failing read_back ("1+") ->
    //     Formula returns ReadBackFailed leaving line unchanged; TextInput pastes text/plain cleanly.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(
                vec![MIME_KOSMO_MATH_V1.to_owned(), MIME_TEXT_PLAIN.to_owned()],
                b"1+".to_vec(),
            ),
        )
        .expect("seed invalid math + text/plain");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(
        h.shell.app().last_paste_error(),
        Some(PasteError::ReadBackFailed)
    );
    assert_eq!(h.shell.app().input().value(), "12+3");

    let pal2 = h.open_palette();
    h.press_char(pal2, 'v', 0x01);
    assert_eq!(h.shell.app().last_paste_error(), None);
    assert_eq!(h.shell.app().active_palette().unwrap().query().text(), "1+");
    h.close_palette();

    // (c) Unsupported-only offer without text/plain returns PasteError::UnknownFormat.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(
                vec!["application/x-custom-unknown;v=9".to_owned()],
                b"opaque".to_vec(),
            ),
        )
        .expect("seed unknown-only");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(
        h.shell.app().last_paste_error(),
        Some(PasteError::UnknownFormat)
    );
    assert_eq!(h.shell.app().input().value(), "12+3");
}

#[test]
fn clipboard_command_states_track_clipboard_content() {
    let mut h = CalcHarness::new();

    // Empty line + empty clipboard -> COPY/CUT/PASTE all disabled.
    assert!(!h.command_state(COPY, KeyMapProfile::Host).enabled);
    assert!(!h.command_state(CUT, KeyMapProfile::Host).enabled);
    assert!(!h.command_state(PASTE, KeyMapProfile::Host).enabled);
    assert_eq!(
        h.command_state(COPY, KeyMapProfile::Host)
            .shortcut
            .as_deref(),
        Some("Ctrl+C")
    );
    assert_eq!(
        h.command_state(CUT, KeyMapProfile::Device)
            .shortcut
            .as_deref(),
        Some("Alt+X")
    );
    assert_eq!(
        h.command_state(PASTE, KeyMapProfile::Device)
            .shortcut
            .as_deref(),
        Some("Alt+V")
    );

    // The palette leaves out COPY, CUT and PASTE.
    let palette_ids: Vec<CommandId> = h
        .shell
        .app()
        .palette_commands(KeyMapProfile::Host)
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(palette_ids.len(), 46);
    assert!(!palette_ids.contains(&COPY));
    assert!(!palette_ids.contains(&CUT));
    assert!(!palette_ids.contains(&PASTE));

    // Typing enables COPY and CUT; PASTE stays disabled while clipboard is empty.
    h.type_text(h.main, "5+6");
    assert!(h.command_state(COPY, KeyMapProfile::Host).enabled);
    assert!(h.command_state(CUT, KeyMapProfile::Host).enabled);
    assert!(!h.command_state(PASTE, KeyMapProfile::Host).enabled);

    // Copying populates ClipboardOfferSource -> PASTE becomes enabled immediately.
    h.press_char(h.main, 'c', 0x01);
    assert!(h.command_state(PASTE, KeyMapProfile::Host).enabled);

    // Clipboard menu mirrors command_states.
    let clip_menu = h.shell.app().clipboard_menu_model(KeyMapProfile::Host);
    assert_eq!(clip_menu.items().len(), 3);

    // Unsupported-only offer disables PASTE.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec!["application/x-unknown;v=9".to_owned()], b"x".to_vec()),
        )
        .expect("seed unknown-only");
    h.settle();
    assert!(!h.command_state(PASTE, KeyMapProfile::Host).enabled);

    // Re-seed valid offer, then clear clipboard -> PASTE disabled again.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec![MIME_TEXT_PLAIN.to_owned()], b"9".to_vec()),
        )
        .expect("seed text/plain");
    h.settle();
    assert!(h.command_state(PASTE, KeyMapProfile::Host).enabled);

    h.platform.clear_clipboard(h.main);
    h.settle();
    assert!(!h.command_state(PASTE, KeyMapProfile::Host).enabled);

    // Math-only offer (no text/plain) enables PASTE for Formula but disables it
    // once CommandPalette (plain-text-only TextInput) is open.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec![MIME_KOSMO_MATH_V1.to_owned()], b"42".to_vec()),
        )
        .expect("seed math-only");
    h.settle();
    assert!(h.command_state(PASTE, KeyMapProfile::Host).enabled);
    let _pal = h.open_palette();
    assert!(
        !h.shell.app().can_paste(),
        "palette query requires text/plain and must disable PASTE on math-only offer"
    );
    assert!(!h.command_state(PASTE, KeyMapProfile::Host).enabled);
    h.close_palette();
    assert!(h.command_state(PASTE, KeyMapProfile::Host).enabled);

    // Focus switch out (server clears disclosed offers) disables PASTE; regaining
    // focus with an offer re-enables PASTE.
    h.focus_gen += 1;
    let out_stamp = h.current_stamp();
    h.platform.inject(PlatformEvent::FocusOut {
        surface: h.main,
        stamp: out_stamp,
    });
    h.platform.clear_clipboard(h.main);
    h.settle();
    assert!(!h.command_state(PASTE, KeyMapProfile::Host).enabled);

    h.focus_gen += 1;
    let in_stamp = h.current_stamp();
    h.platform.inject(PlatformEvent::FocusIn {
        surface: h.main,
        stamp: in_stamp,
    });
    h.platform.custom_offer_override = None;
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec![MIME_TEXT_PLAIN.to_owned()], b"9".to_vec()),
        )
        .expect("restore offer on focus-in");
    h.settle();
    assert!(h.command_state(PASTE, KeyMapProfile::Host).enabled);

    // A running job leaves COPY, CUT and PASTE available for Formula.
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec![MIME_TEXT_PLAIN.to_owned()], b"9".to_vec()),
        )
        .expect("reseed text/plain");
    let order = h.shell.port().layer().backend().received();
    let versions = h.shell.app().pad.versions();
    let line = format!(
        "value\t{}\t{}\t{}\t11\n",
        versions.source.get(),
        versions.context.get(),
        versions.settings.get()
    );
    h.shell.port_mut().layer_mut().controllable().plan(
        order,
        Plan::new()
            .request(RequestReport::new(
                OutcomeKind::Value,
                ErrorClass::NoError,
                Some(line.into_bytes()),
                EchoedVersions::new(
                    versions.source.get(),
                    versions.context.get(),
                    versions.settings.get(),
                ),
            ))
            .gate(Gate::Between(0), Release::Manual),
    );
    let t = h.platform.advance_ns(10_000_000);
    let stamp = h.current_stamp();
    h.platform.inject(PlatformEvent::Key {
        surface: h.main,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x28),
            meaning: KeyMeaning::Named(NamedKey::EXECUTE),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: t,
            synthetic: false,
        },
    });
    h.step_once();
    h.step_once();
    assert!(h.shell.app().has_running_job());
    assert!(h.command_state(COPY, KeyMapProfile::Host).enabled);
    assert!(h.command_state(CUT, KeyMapProfile::Host).enabled);
    assert!(h.command_state(PASTE, KeyMapProfile::Host).enabled);

    let length = h.shell.app().pad.line().items().len();
    assert!(length > 0);
    for (key, left) in [('x', 0), ('v', length)] {
        h.inject_char(h.main, key, 0x01);
        h.step_once();
        h.step_once();
        assert_eq!(h.shell.app().pad.line().items().len(), left, "{key}");
    }
    assert_eq!(h.shell.app().last_copy_error(), None);
    assert_eq!(h.shell.app().last_paste_error(), None);
    assert!(h.shell.app().has_running_job());
}

#[test]
fn clipboard_oversize_copy_rejected_without_truncation() {
    let mut h = CalcHarness::new();
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec![MIME_TEXT_PLAIN.to_owned()], b"keep".to_vec()),
        )
        .expect("seed prior clipboard");
    h.settle();

    // Oversize TextInput (> MAX_CLIPBOARD_BYTES) rejects Copy and Cut without truncation or mutation.
    let pal = h.open_palette();
    let oversize = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
    h.shell
        .app_mut()
        .active_palette
        .as_mut()
        .unwrap()
        .query
        .set_text(&oversize);
    h.press_char(pal, 'c', 0x01);
    assert_eq!(
        h.shell.app().last_copy_error(),
        Some(CopyError::TooLarge {
            bytes: MAX_CLIPBOARD_BYTES + 1,
            limit: MAX_CLIPBOARD_BYTES,
        })
    );
    h.press_char(pal, 'x', 0x01);
    assert_eq!(
        h.shell.app().last_copy_error(),
        Some(CopyError::TooLarge {
            bytes: MAX_CLIPBOARD_BYTES + 1,
            limit: MAX_CLIPBOARD_BYTES,
        })
    );
    assert_eq!(
        h.shell.app().active_palette().unwrap().query().len(),
        MAX_CLIPBOARD_BYTES + 1,
        "oversize Cut must leave source TextInput intact"
    );
    h.close_palette();

    // Existing clipboard content remains intact after rejected oversize copy/cut.
    assert_eq!(
        h.platform
            .get_clipboard(h.main, MIME_TEXT_PLAIN)
            .expect("get prior")
            .expect("prior snapshot present")
            .bytes,
        b"keep"
    );

    // Oversize ResultView value (> MAX_CLIPBOARD_BYTES; within MAX_DISPLAY_BYTES)
    // rejects Copy with CopyError::TooLarge without truncating or overwriting prior clipboard.
    let huge_digits = "9".repeat(MAX_CLIPBOARD_BYTES + 1);
    let _huge_job = h.submit_and_deliver_value("1+1", &huge_digits);
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(
        h.shell.app().last_copy_error(),
        Some(CopyError::TooLarge {
            bytes: MAX_CLIPBOARD_BYTES + 1,
            limit: MAX_CLIPBOARD_BYTES,
        })
    );
    assert_eq!(
        h.platform
            .get_clipboard(h.main, MIME_TEXT_PLAIN)
            .expect("get prior after oversize result")
            .expect("prior snapshot intact")
            .bytes,
        b"keep"
    );
    h.shell.app_mut().pad.clear().unwrap();

    // Platform Exhausted rejection during Formula Cut also preserves source and existing clipboard.
    h.type_text(h.main, "8+9");
    h.platform.fail_next_set = Some(PlatformError::Exhausted);
    h.press_char(h.main, 'x', 0x01);
    assert_eq!(
        h.shell.app().last_copy_error(),
        Some(CopyError::Platform(PlatformError::Exhausted))
    );
    assert_eq!(h.shell.app().input().value(), "8+9");
    assert_eq!(
        h.platform
            .get_clipboard(h.main, MIME_TEXT_PLAIN)
            .expect("get prior")
            .expect("prior snapshot intact")
            .bytes,
        b"keep"
    );
}

#[test]
fn clipboard_same_round_trailing_keys_abort_stale_cut_and_paste() {
    let mut h = CalcHarness::new();
    h.platform
        .set_clipboard(
            h.main,
            ClipboardSnapshot::new(vec![MIME_TEXT_PLAIN.to_owned()], b"42".to_vec()),
        )
        .expect("seed clipboard");
    h.settle();

    // 1. Formula [Ctrl+X, Left] with active selection "+3" on "12+3" in ONE batch:
    //    Left collapses selection before deferred commit -> must abort as CopyError::Stale
    //    and NOT wipe the whole line via clear_at.
    h.type_text(h.main, "12+3");
    h.shell.app_mut().pad.move_to_end();
    h.shell.app_mut().pad.extend_left();
    h.shell.app_mut().pad.extend_left();
    h.inject_char(h.main, 'x', 0x01);
    h.inject_named(h.main, NamedKey::LEFT, 0);
    h.settle();
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::Stale));
    assert_eq!(h.shell.app().input().value(), "12+3");
    assert_eq!(
        h.platform
            .get_clipboard(h.main, MIME_TEXT_PLAIN)
            .expect("get prior")
            .expect("prior snapshot intact")
            .bytes,
        b"42"
    );

    // 2. Formula [Ctrl+X, 'a'] in ONE batch -> must abort as CopyError::Stale without deleting.
    h.shell.app_mut().pad.move_to_end();
    h.inject_char(h.main, 'x', 0x01);
    h.inject_char(h.main, 'a', 0);
    h.settle();
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::Stale));
    assert_eq!(h.shell.app().input().value(), "12+3\u{25a1}a");

    // 3. Formula [Ctrl+V, '5'] in ONE batch -> must abort as PasteError::Stale rather than
    //    inserting '5' first and pasting "42" out of order after it.
    h.shell.app_mut().pad.clear().unwrap();
    h.settle();
    h.inject_char(h.main, 'v', 0x01);
    h.inject_char(h.main, '5', 0);
    h.settle();
    assert_eq!(h.shell.app().last_paste_error(), Some(PasteError::Stale));
    assert_eq!(h.shell.app().input().value(), "5");

    // 4. CommandPalette TextInput [Ctrl+X, 'z'] and [Ctrl+V, 'q'] in ONE batch each abort cleanly.
    let pal = h.open_palette();
    h.type_text(pal, "abc");
    h.inject_char(pal, 'x', 0x01);
    h.inject_char(pal, 'z', 0);
    h.settle();
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::Stale));
    assert_eq!(
        h.shell.app().active_palette().unwrap().query().text(),
        "abcz"
    );

    h.inject_char(pal, 'v', 0x01);
    h.inject_char(pal, 'q', 0);
    h.settle();
    assert_eq!(h.shell.app().last_paste_error(), Some(PasteError::Stale));
    assert_eq!(
        h.shell.app().active_palette().unwrap().query().text(),
        "abczq"
    );
    h.close_palette();
}

/// Inserts the line that `text` is with its divisions and powers as
/// templates.
fn insert_templates(h: &mut CalcHarness, text: &str) {
    let line = Snapshot::read_templates(text, Start::Input)
        .unwrap()
        .unwrap();
    let pad = &mut h.shell.app_mut().pad;
    pad.insert_fragment_at(&line, line.line(), MonoTime::ZERO)
        .unwrap();
}

/// The text of the clipboard.
fn copied(h: &mut CalcHarness) -> String {
    h.press_char(h.main, 'c', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), None);
    let data = h.platform.get_clipboard(h.main, MIME_TEXT_PLAIN);
    String::from_utf8(data.unwrap().unwrap().bytes).unwrap()
}

/// Submits the line to a job that does not end, so that its entry in the
/// history has no result.
fn submit_without_end(h: &mut CalcHarness) -> GroupId {
    let backend = h.shell.port_mut().layer_mut().controllable();
    backend.plan(0, Plan::new().gate(Gate::Finished, Release::OnCancel));
    h.inject_named(h.main, NamedKey::EXECUTE, 0);
    h.step_once();
    h.step_once();
    let latest = h.shell.app().scratchpad().latest();
    latest.expect("job accepted")
}

#[test]
fn a_line_with_templates_is_copied_as_its_characters() {
    let mut h = CalcHarness::new();
    h.shell.app_mut().pad.insert_text("2*").unwrap();
    insert_templates(&mut h, "(x+1)/3");
    assert_eq!(h.shell.app().input().value(), "2*((x+1)/3)");
    assert_eq!(copied(&mut h), "2*((x+1)/3)");
}

#[test]
fn the_templates_of_the_functions_are_copied_and_pasted_as_calls() {
    for text in [
        "sqrt(x+1)",
        "rootn(x, 3)",
        "abs(-x)",
        "piecewise(x > 0, x, -x)",
        "sqrt(1/2)^abs(x)",
    ] {
        let mut h = CalcHarness::new();
        insert_templates(&mut h, text);
        let line = h.shell.app().scratchpad().line().snapshot();
        assert_eq!(h.shell.app().input().value(), text);
        assert_eq!(copied(&mut h), text);
        assert_eq!(
            h.platform.clipboard_offer_types(),
            [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
        );
        h.shell.app_mut().pad.clear().unwrap();
        h.press_char(h.main, 'v', 0x01);
        assert_eq!(h.shell.app().last_paste_error(), None);
        let pasted = h.shell.app().scratchpad().line().snapshot();
        assert_eq!(h.shell.app().input().value(), text);
        assert_eq!(pasted.items().len(), line.items().len(), "{text}");
    }
}

/// Selects the condition, of `items` items, of the piecewise value before the
/// cursor.
fn select_condition(h: &mut CalcHarness, items: usize) {
    let pad = &mut h.shell.app_mut().pad;
    // To the end of the last value, to its start and into the condition.
    for _ in 0..3 {
        pad.move_left();
    }
    for _ in 0..items {
        pad.extend_left();
    }
}

/// A condition can go from one piecewise value to another, whatever the
/// operation is, but into no value.
#[test]
fn a_slot_is_copied_and_pasted_as_the_slot_is_read() {
    // An inequality still misses its comparison behind the piecewise value.
    for (operation, hole) in [(Operation::Eval, ""), (Operation::IneqX, "□")] {
        let mut h = CalcHarness::new();
        h.shell.app_mut().operation = operation;
        insert_templates(&mut h, "piecewise(y > 0, x, 1)");
        select_condition(&mut h, 5);
        // A fraction takes the place of `y`.
        let pad = &mut h.shell.app_mut().pad;
        pad.move_left();
        pad.extend_right();
        insert_templates(&mut h, "true/2");
        let pad = &mut h.shell.app_mut().pad;
        for _ in 0..4 {
            pad.move_right();
        }
        for _ in 0..5 {
            pad.extend_left();
        }
        // In a condition the word `true` would be all of it.
        assert_eq!(copied(&mut h), "(true/2) > 0");
        assert_eq!(
            h.platform.clipboard_offer_types(),
            [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
        );

        h.shell.app_mut().pad.clear().unwrap();
        insert_templates(&mut h, "piecewise(y>1, 2, 3)");
        select_condition(&mut h, 3);
        h.press_char(h.main, 'v', 0x01);
        assert_eq!(h.shell.app().last_paste_error(), None);
        let value = format!("piecewise((true/2) > 0, 2, 3){hole}");
        assert_eq!(h.shell.app().input().value(), value);

        // The value is read before the condition.
        h.shell.app_mut().pad.move_to_start();
        h.shell.app_mut().pad.move_right();
        h.press_char(h.main, 'v', 0x01);
        assert_eq!(
            h.shell.app().last_paste_error(),
            Some(PasteError::ReadBackFailed)
        );
        assert_eq!(h.shell.app().input().value(), value);
    }
}

#[test]
fn a_selection_with_templates_is_copied_as_its_characters() {
    let mut h = CalcHarness::new();
    h.shell.app_mut().pad.insert_text("2*").unwrap();
    insert_templates(&mut h, "(x+1)/3");
    h.shell.app_mut().pad.extend_left();
    assert_eq!(copied(&mut h), "(x+1)/3");
    h.shell.app_mut().pad.extend_left();
    assert_eq!(copied(&mut h), "*((x+1)/3)");
}

#[test]
fn a_history_entry_with_templates_is_shown_and_copied_as_its_characters() {
    for line in [
        "(x+1)/3",
        "sqrt(rootn(abs(x), 3))",
        "piecewise(x > 0, 1/x, x^2)",
    ] {
        let mut h = CalcHarness::new();
        insert_templates(&mut h, line);
        let id = submit_without_end(&mut h);
        let app = h.shell.app();
        // The job has no result yet, so its input is copied.
        assert_eq!(app.history_entry_copy(id).unwrap().text, line);
        let [entry] = app.scratchpad().history() else {
            panic!("{:?}", app.record());
        };
        let shown = entry::text(entry, NumberFormat::DEFAULT, "");
        assert!(shown.contains(&format!(" {line} => ")), "{shown}");
    }
}

#[test]
fn an_entry_is_shown_and_copied_as_its_own_operation_reads_it() {
    let mut h = CalcHarness::new();
    h.shell.app_mut().operation = Operation::IneqX;
    // At the start of a condition the word `true` is the whole condition, but
    // here it is a name in the numerator of a fraction.
    insert_templates(&mut h, "true/(x+1)");
    h.shell.app_mut().pad.insert_text(" > 0").unwrap();
    let id = submit_without_end(&mut h);
    h.shell.app_mut().operation = Operation::Eval;

    let app = h.shell.app();
    let entry = app.scratchpad().entry(id).unwrap();
    let submitted = parse(&entry.input().content(), Start::Condition);
    assert_eq!(submitted.completeness(), Completeness::Complete);
    let reads_back = |text: &str| {
        let mut line = EditBuffer::new();
        line.insert_text(text).unwrap();
        let read = parse(&line.snapshot().content(), Start::Condition);
        read.completeness() == Completeness::Complete && read.same_operations(&submitted)
    };

    let [entry] = app.scratchpad().history() else {
        panic!("{:?}", app.record());
    };
    let shown = entry::text(entry, NumberFormat::DEFAULT, "");
    let shown = shown
        .strip_prefix("job 1: ineq x ")
        .and_then(|shown| shown.strip_suffix(" => pending"))
        .unwrap_or_else(|| panic!("{shown}"));
    assert_eq!(shown, "(true/(x+1)) > 0");
    assert!(reads_back(shown));

    // The job has no result, so its input is copied, and as mathematics.
    let copied = app.history_entry_copy(id).unwrap();
    assert_eq!(copied.text, shown);
    assert!(reads_back(&copied.text));
    let types = snapshot_of(&copied).unwrap().types;
    assert_eq!(types, [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]);

    // Written as evaluating reads the line, it lacks the brackets that keep the
    // word from being the whole condition.
    let evaluated = formula_items_text(&entry.input().content(), Start::Input);
    assert_eq!(evaluated, "true/(x+1) > 0");
    assert!(!reads_back(&evaluated));
}

#[test]
fn a_line_is_copied_and_pasted_as_the_current_operation_reads_it() {
    let mut h = CalcHarness::new();
    h.shell.app_mut().operation = Operation::IneqX;
    h.type_text(h.main, "x^2");
    h.press_named(h.main, NamedKey::RIGHT, 0);
    h.type_text(h.main, " > 2");
    assert_eq!(copied(&mut h), "x^2 > 2");
    assert_eq!(
        h.platform.clipboard_offer_types(),
        [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
    );
    h.shell.app_mut().pad.clear().unwrap();
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().last_paste_error(), None);
    assert_eq!(h.shell.app().input().value(), "x^2 > 2");

    // No other operation reads a comparison.
    h.shell.app_mut().operation = Operation::Eval;
    h.shell.app_mut().pad.clear().unwrap();
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(
        h.shell.app().last_paste_error(),
        Some(PasteError::ReadBackFailed)
    );
    assert_eq!(h.shell.app().input().value(), "\u{25a1}");

    // An expression is no inequality, but it is pasted as one operand of a
    // side of one, as in the other operations.
    h.shell.app_mut().operation = Operation::IneqX;
    h.type_text(h.main, "x+1");
    assert_eq!(copied(&mut h), "x+1");
    assert_eq!(
        h.platform.clipboard_offer_types(),
        [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
    );
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "2*");
    h.press_char(h.main, 'v', 0x01);
    assert_eq!(h.shell.app().last_paste_error(), None);
    assert_eq!(h.shell.app().input().value(), "2*(x+1)\u{25a1}");

    // A part that is neither is copied as plain text only.
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "x+1");
    let pad = &mut h.shell.app_mut().pad;
    pad.move_left();
    pad.extend_left();
    pad.extend_left();
    assert_eq!(copied(&mut h), "x+");
    assert_eq!(h.platform.clipboard_offer_types(), [MIME_TEXT_PLAIN]);
}

/// The whole line is copied as the operation reads it, also while the cursor is
/// in a slot, which is read as a value.
#[test]
fn a_whole_line_is_copied_as_its_operation_reads_it_from_inside_a_template() {
    let mut h = CalcHarness::new();
    h.shell.app_mut().operation = Operation::IneqX;
    h.type_text(h.main, "true/2");
    h.press_named(h.main, NamedKey::RIGHT, 0);
    h.type_text(h.main, " > 0");
    let pad = &mut h.shell.app_mut().pad;
    pad.move_to_start();
    pad.move_right();
    assert_eq!(pad.line().cursor_path(), "0.numerator.0");
    assert_eq!(copied(&mut h), "(true/2) > 0");
    assert_eq!(
        h.platform.clipboard_offer_types(),
        [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
    );
}

#[test]
fn a_fraction_with_the_name_true_is_the_same_after_copying_and_pasting_it() {
    const WHOLE: &str = "(true/(x+1)) > 0";
    // Once the whole line is copied and pasted, and once the fraction alone,
    // which has brackets around it too: at the start of a condition the word
    // would be the whole condition.
    for (alone, text) in [(false, WHOLE), (true, "(true/(x+1))")] {
        let mut h = CalcHarness::new();
        h.shell.app_mut().operation = Operation::IneqX;
        h.type_text(h.main, "true/(x+1)");
        h.press_named(h.main, NamedKey::RIGHT, 0);
        h.type_text(h.main, " > 0");
        let line = h.shell.app().scratchpad().line().snapshot();
        let typed = parse(&line.content(), Start::Condition);
        let pad = &mut h.shell.app_mut().pad;
        if alone {
            pad.move_to_start();
            pad.extend_right();
        } else {
            pad.select_all();
        }
        assert_eq!(copied(&mut h), text);
        h.press_char(h.main, 'v', 0x01);
        assert_eq!(h.shell.app().last_paste_error(), None);

        let line = h.shell.app().scratchpad().line().snapshot();
        let pasted = parse(&line.content(), Start::Condition);
        assert_eq!(pasted.completeness(), Completeness::Complete);
        assert!(pasted.same_operations(&typed), "{text}");
        let is_template = |item: &Item| matches!(item, Item::Template(..));
        assert_eq!(
            line.items().iter().filter(|item| is_template(item)).count(),
            1
        );
        h.shell.app_mut().pad.select_all();
        assert_eq!(copied(&mut h), WHOLE);
    }
}

#[test]
fn a_pasted_text_has_a_fraction_for_a_division_and_brackets_where_it_needs_them() {
    fn paste(h: &mut CalcHarness, text: &str) {
        let types = vec![MIME_TEXT_PLAIN.to_owned()];
        let snapshot = ClipboardSnapshot::new(types, text.as_bytes().to_vec());
        h.platform.set_clipboard(h.main, snapshot).unwrap();
        h.press_char(h.main, 'v', 0x01);
    }
    let mut h = CalcHarness::new();
    for (text, before, value, items) in [
        ("1/2", "", "1/2", 1),
        // As a factor the sum is one operand.
        ("x+1", "2*", "2*(x+1)", 7),
    ] {
        h.shell.app_mut().pad.clear().unwrap();
        h.type_text(h.main, before);
        paste(&mut h, text);
        assert_eq!(h.shell.app().last_paste_error(), None);
        assert_eq!(h.shell.app().input().value(), value);
        assert_eq!(h.shell.app().scratchpad().line().items().len(), items);
    }

    // A text that is a formula but too long for the line is another error than
    // one that is none.
    let long = "1".repeat(MAX_ITEMS);
    for (text, error) in [
        (long.as_str(), PasteError::Rejected),
        ("1+", PasteError::ReadBackFailed),
        ("1;2", PasteError::ReadBackFailed),
    ] {
        paste(&mut h, text);
        assert_eq!(h.shell.app().last_paste_error(), Some(error));
        assert_eq!(h.shell.app().input().value(), "2*(x+1)");
        let explained = error == PasteError::Rejected;
        assert_eq!(h.shell.app().notice.is_some(), explained);
    }
}

/// The text of the line below the input that says why an edit was refused, as
/// the last round of the window has it.
fn explained(h: &CalcHarness) -> Option<&str> {
    let tree = h.shell.runtime().tree();
    let parts = tree.children(tree.root()?).iter();
    let mut labels = parts.filter_map(|&id| match tree.control(id) {
        Some(Part::Label(label)) => Some(label.text()),
        _ => None,
    });
    labels.next()
}

#[test]
fn a_refused_paste_or_cut_is_explained_before_the_next_key() {
    let brackets = MAX_PARSE_DEPTH + 1;
    let deep = format!("{}1{}", "(".repeat(brackets), ")".repeat(brackets));
    for (text, reason) in [
        // One item more than there is room for beside the first 1.
        ("1".repeat(MAX_ITEMS), "The line would be too long"),
        (deep, "The formula is nested too deep"),
    ] {
        let mut h = CalcHarness::new();
        h.type_text(h.main, "1");
        assert_eq!(explained(&h), None);
        let types = vec![MIME_TEXT_PLAIN.to_owned()];
        let snapshot = ClipboardSnapshot::new(types, text.into_bytes());
        h.platform.set_clipboard(h.main, snapshot).unwrap();
        h.press_char(h.main, 'v', 0x01);
        assert_eq!(h.shell.app().input().value(), "1");
        assert_eq!(explained(&h), Some(reason));
        h.press_named(h.main, NamedKey::LEFT, 0);
        assert_eq!(explained(&h), None);
    }

    // No clipboard holds a text that is too long for one insertion.
    let long = "1".repeat(MAX_CLIPBOARD_BYTES + 1);
    let Err(NotPasted::Rejected(rejected)) = read_line(&long, Start::Input) else {
        panic!("a text of {} bytes is read", long.len());
    };
    let reason = texts(Locale::En)(message_of_rejection(rejected), "");
    assert_eq!(reason, "The text is too long to insert");

    // Without the first 1 the line has one more minus sign that nests.
    let line = format!("1{}1", "-".repeat(MAX_PARSE_DEPTH + 1));
    let mut h = CalcHarness::new();
    let pad = &mut h.shell.app_mut().pad;
    pad.insert_text(&line).unwrap();
    pad.move_to_start();
    pad.extend_right();
    h.press_char(h.main, 'x', 0x01);
    assert_eq!(h.shell.app().last_copy_error(), None);
    assert_eq!(h.shell.app().input().value(), line);
    let reason = "The formula is nested too deep";
    assert_eq!(explained(&h), Some(reason));
}

/// Puts `keep` on the clipboard, presses `key` with Ctrl, and gives what the
/// clipboard has then with the line below the input.
fn pressed(h: &mut CalcHarness, key: char) -> (String, Option<String>) {
    let types = vec![MIME_TEXT_PLAIN.to_owned()];
    let snapshot = ClipboardSnapshot::new(types, b"keep".to_vec());
    h.platform.set_clipboard(h.main, snapshot).unwrap();
    h.press_char(h.main, key, 0x01);
    let data = h.platform.get_clipboard(h.main, MIME_TEXT_PLAIN);
    let text = String::from_utf8(data.unwrap().unwrap().bytes).unwrap();
    (text, explained(h).map(str::to_owned))
}

#[test]
fn a_text_that_is_too_long_is_not_copied_and_the_line_below_the_input_says_so() {
    // Without a template the line cannot hold more than the clipboard.
    let most = "sqrt(1)+".repeat(511) + "sqrt(11)";
    let more = format!("{most}1");
    assert_eq!((most.len(), MAX_CLIPBOARD_BYTES), (4_096, 4_096));
    let error = Some(CopyError::TooLarge {
        bytes: 4_097,
        limit: 4_096,
    });
    for (locale, reason) in [
        (
            Locale::En,
            "Not copied: the text has 4097 bytes, and the clipboard takes 4096",
        ),
        (
            Locale::De,
            "Nicht kopiert: Der Text hat 4097 Byte, und die Zwischenablage fasst 4096",
        ),
    ] {
        let refused = ("keep".to_string(), Some(reason.to_string()));
        let mut h = CalcHarness::new();
        h.shell.app_mut().set_locale(locale);
        // The value has the kind `term`, and is not replaced by the short input.
        h.submit_and_deliver_value("1+1", &most);
        h.submit_and_deliver_value("1+2", &more);
        assert_eq!(pressed(&mut h, 'c'), refused, "the result");
        assert_eq!(h.shell.app().last_copy_error(), error);
        let color = h.shell.app().notice().map(|(_, color)| color);
        assert_eq!(color, Some(ColorToken::Error));
        h.switch_to_history();
        assert!(h.shell.app().focused_history_entry().is_some());
        assert_eq!(explained(&h), None);
        assert_eq!(pressed(&mut h, 'c'), refused, "an entry");
        assert_eq!(h.shell.app().last_copy_error(), error);
        // The next key takes the note away, and the value before is not too long. It
        // has more roots than an entry shows.
        h.press_char(h.main, ']', 0x01);
        assert_eq!(explained(&h), None);
        assert_eq!(pressed(&mut h, 'c').0, most);
        assert_eq!(h.shell.app().last_copy_error(), None);
        h.press_char(h.main, '[', 0x01);
        h.switch_to_line();

        // The whole line, then a selection.
        for selects in [false, true] {
            h.shell.app_mut().pad.clear().unwrap();
            insert_templates(&mut h, &most);
            if selects {
                h.shell.app_mut().pad.select_all();
            }
            assert_eq!(pressed(&mut h, 'c'), (most.clone(), None));
            // One more digit in the last root.
            h.shell.app_mut().pad.move_to_end();
            h.shell.app_mut().pad.move_left();
            h.shell.app_mut().pad.insert_text("1").unwrap();
            if selects {
                h.shell.app_mut().pad.select_all();
            }
            let line = h.shell.app().pad.line().snapshot();
            for key in ['c', 'x'] {
                assert_eq!(pressed(&mut h, key), refused, "{selects} {key}");
                assert_eq!(h.shell.app().last_copy_error(), error);
            }
            // Cutting left the line as it was.
            assert_eq!(h.shell.app().pad.line().snapshot(), line);
        }
    }
}

#[test]
fn a_query_that_is_too_long_says_nothing_below_the_input() {
    let mut h = CalcHarness::new();
    let palette = h.open_palette();
    let long = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
    let insert = |query: &mut TextModel| query.try_replace_selection(&long, MonoTime::ZERO);
    let app = h.shell.app_mut();
    assert_eq!(
        app.edit_open_query(|query| insert(query).unwrap()),
        Some(true)
    );
    h.press_char(palette, 'c', 0x01);
    let error = CopyError::TooLarge {
        bytes: 4_097,
        limit: 4_096,
    };
    assert_eq!(h.shell.app().last_copy_error(), Some(error));
    assert_eq!(h.shell.app().notice(), None);
}

#[test]
fn a_formula_with_a_hole_is_not_copied_and_the_line_below_the_input_says_so() {
    const REASON: [&str; 2] = [
        "Not copied: something is missing in the formula",
        "Nicht kopiert: In der Formel fehlt etwas",
    ];
    // A fraction without a denominator is typed in front of `+y`, whose `y` stays.
    let typed = |locale| {
        let mut h = CalcHarness::new();
        h.shell.app_mut().set_locale(locale);
        h.type_text(h.main, "+y");
        h.shell.app_mut().pad.move_to_start();
        h.type_text(h.main, "1/");
        assert_eq!(h.shell.app().input().value(), "1/\u{25a1}+y");
        h
    };
    for (locale, reason) in [Locale::En, Locale::De].into_iter().zip(REASON) {
        let refused = ("keep".to_string(), Some(reason.to_string()));
        // Without a selection, with the fraction selected and with the whole line.
        for selected in [None, Some(1), Some(3)] {
            let mut h = typed(locale);
            let pad = &mut h.shell.app_mut().pad;
            pad.move_to_start();
            for _ in 0..selected.unwrap_or(0) {
                pad.extend_right();
            }
            let line = h.shell.app().pad.line().snapshot();
            for key in ['c', 'x'] {
                assert_eq!(pressed(&mut h, key), refused, "{selected:?} {key}");
                assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::HasHole));
            }
            assert_eq!(h.shell.app().pad.line().snapshot(), line);
            let color = h.shell.app().notice().map(|(_, color)| color);
            assert_eq!(color, Some(ColorToken::Error));
            h.press_named(h.main, NamedKey::RIGHT, 0);
            assert_eq!(explained(&h), None);
        }
    }
    // A part behind the start of the line, with a hole in its own block and with one
    // in a slot, a space where an operand is missing, and a condition without its
    // comparison among others. A hole that only the line has there: the second argument
    // of `root`, the comparison before a comma, and the sign behind a space. And a line
    // that is no expression and misses only its comparison, without a selection and with
    // all of it selected.
    for (operation, text, [after, items]) in [
        (Operation::Eval, "y*(x+)", [0, 4]),
        (Operation::Eval, "y+1/", [0, 1]),
        (Operation::Eval, "y+ ", [0, 1]),
        (Operation::IneqX, "and(x,y>0)", [0, 10]),
        (Operation::Eval, "root(8)", [0, 2]),
        (Operation::IneqX, "and(x,y)", [1, 3]),
        (Operation::Eval, "2 x", [0, 2]),
        (Operation::IneqX, "x=2", [0, 0]),
        (Operation::IneqX, "x=2", [0, 3]),
        (Operation::IneqX, "x+1)", [0, 0]),
        (Operation::IneqX, "x+1)", [0, 4]),
    ] {
        let mut h = CalcHarness::new();
        h.shell.app_mut().operation = operation;
        h.type_text(h.main, text);
        let pad = &mut h.shell.app_mut().pad;
        pad.move_to_end();
        for _ in 0..after {
            pad.move_left();
        }
        for _ in 0..items {
            pad.extend_left();
        }
        let line = pad.line().snapshot();
        for key in ['c', 'x'] {
            assert_eq!(pressed(&mut h, key).0, "keep", "{text} {items} {key}");
            assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::HasHole));
            assert_eq!(h.shell.app().pad.line().snapshot(), line);
        }
    }
    // The comparison that a condition misses is in the piecewise value, wherever that is.
    let mut h = CalcHarness::new();
    h.type_text(h.main, "y+");
    insert_templates(&mut h, "piecewise(x+1>0, 2, 3)");
    select_condition(&mut h, 2);
    h.press_named(h.main, NamedKey::DELETE, 0);
    assert_eq!(
        h.shell.app().input().value(),
        "y+piecewise(x+1\u{25a1}, 2, 3)"
    );
    h.shell.app_mut().pad.move_to_end();
    h.shell.app_mut().pad.extend_left();
    assert_eq!(pressed(&mut h, 'c').0, "keep");
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::HasHole));
    // What stands beside a hole has none.
    let mut h = typed(Locale::En);
    let pad = &mut h.shell.app_mut().pad;
    pad.move_to_end();
    pad.extend_left();
    pad.extend_left();
    assert_eq!(pressed(&mut h, 'c'), ("+y".to_string(), None));
    // A sign is missing between `2` and `x`, and each of them is whole.
    h.shell.app_mut().pad.clear().unwrap();
    h.type_text(h.main, "2x");
    assert_eq!(pressed(&mut h, 'c').0, "keep");
    h.shell.app_mut().pad.extend_left();
    assert_eq!(pressed(&mut h, 'c'), ("x".to_string(), None));
    h.shell.app_mut().pad.extend_left();
    assert_eq!(pressed(&mut h, 'c').0, "keep");
}

/// A sign is missing between a name and what stands behind it, and the text of both is
/// that of a call.
#[test]
fn a_formula_with_a_hole_is_not_copied_when_its_text_is_another_formula() {
    let typed = |h: &mut CalcHarness| h.type_text(h.main, "x 1/2");
    let inserted = |h: &mut CalcHarness| {
        h.type_text(h.main, "x");
        insert_templates(h, "sqrt(3)");
    };
    for (write, text) in [
        (&typed as &dyn Fn(&mut CalcHarness), "x \u{25a1}(1/2)"),
        (&inserted, "x\u{25a1}(sqrt(3))"),
    ] {
        let mut h = CalcHarness::new();
        write(&mut h);
        let line = h.shell.app().pad.line().snapshot();
        assert_eq!(h.shell.app().input().value(), text);
        for is_selected in [false, true] {
            if is_selected {
                let pad = &mut h.shell.app_mut().pad;
                pad.move_to_start();
                for _ in 0..line.items().len() {
                    pad.extend_right();
                }
            }
            for key in ['c', 'x'] {
                assert_eq!(pressed(&mut h, key).0, "keep", "{text} {key}");
                assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::HasHole));
                assert_eq!(h.shell.app().pad.line().snapshot(), line);
            }
        }
    }
}

/// The hole beside a part is not one of the part, also when the part misses something
/// else at the same place.
#[test]
fn a_part_beside_the_hole_of_the_line_is_copied_and_cut() {
    for (operation, line, [before, selected], part, rest) in [
        // The comparison of the line is missing behind the part.
        (Operation::IneqX, "x+1", [1, 2], "+1", "x\u{25a1}"),
        (Operation::Eval, "x+1", [1, 2], "+1", "x"),
        // The part misses its right bracket, and the line a sign.
        (Operation::Eval, "(2x)", [0, 2], "(2", "x)"),
        (Operation::Eval, "(2x)", [2, 2], "x)", "(2\u{25a1}"),
    ] {
        for key in ['c', 'x'] {
            let mut h = CalcHarness::new();
            h.shell.app_mut().operation = operation;
            h.type_text(h.main, line);
            let pad = &mut h.shell.app_mut().pad;
            pad.move_to_start();
            for _ in 0..before {
                pad.move_right();
            }
            for _ in 0..selected {
                pad.extend_right();
            }
            assert_eq!(pressed(&mut h, key), (part.to_string(), None), "{line}");
            assert_eq!(h.platform.clipboard_offer_types(), [MIME_TEXT_PLAIN]);
            if key == 'x' {
                assert_eq!(h.shell.app().input().value(), rest);
            }
        }
    }
}

/// An entry of the history has less room than the result, so it leaves out more.
#[test]
fn a_copy_of_an_entry_that_is_shown_in_part_is_whole_and_says_so() {
    let note = Some("Copied in full, with what is left out here".to_string());
    let joined = |part: &str, count| vec![part; count].join(" + ");
    // Many characters, many fraction bars, and a value that is no formula of two dimensions.
    let numbers = joined("12345678901234", 20);
    let fractions = joined("x/(1 + y/z)", 18);
    let relation = format!("x < {}", "1234567890".repeat(30));
    let answer = format!("relation\t{relation}\ttrue\t-");
    // The condition is short, and the value is not.
    let conditioned = format!("function-value\t{numbers}\tx != 0\t-");
    let with_condition = format!("{numbers}\ncondition: x != 0");
    for (head, fields, value) in [
        ("value", &numbers, &numbers),
        ("value", &fractions, &fractions),
        ("answer", &answer, &relation),
        ("answer", &conditioned, &with_condition),
    ] {
        let mut h = CalcHarness::new();
        h.submit_and_deliver("1+1", head, fields);
        assert_eq!(pressed(&mut h, 'c'), (value.clone(), None), "the result");
        h.switch_to_history();
        assert_eq!(pressed(&mut h, 'c'), (value.clone(), note.clone()));
    }
    // Without a value the entry gives its formula.
    let mut h = CalcHarness::new();
    h.shell.app_mut().pad.insert_text(&numbers).unwrap();
    submit_without_end(&mut h);
    for key in [']', 'c'] {
        h.inject_char(h.main, key, 0x01);
        // The calculator is not idle while the job runs.
        for _ in 0..3 {
            h.step_once();
        }
    }
    let data = h.platform.get_clipboard(h.main, MIME_TEXT_PLAIN);
    assert_eq!(data.unwrap().unwrap().bytes, numbers.as_bytes());
    assert_eq!(explained(&h), note.as_deref());
    // What is not copied is not spoken of: the formula of an entry with a value.
    let mut h = CalcHarness::new();
    h.submit_and_deliver_value(&numbers, "2");
    h.switch_to_history();
    assert_eq!(pressed(&mut h, 'c'), ("2".to_string(), None));
    // Nor is it below the name of an operation, and nor is another entry. A condition
    // that is too long is spoken of, also when the value is not.
    let mut h = CalcHarness::new();
    h.shell.app_mut().operation = Operation::FactorX;
    h.submit_and_deliver_value(&numbers, "2");
    h.shell.app_mut().operation = Operation::Eval;
    let condition = format!("x != {}", "1234567890".repeat(20));
    h.submit_and_deliver(
        "1+1",
        "answer",
        &format!("function-value\t3\t{condition}\t-"),
    );
    let with_condition = format!("3\ncondition: {condition}");
    // The key stops at the result on the way.
    h.press_char(h.main, ']', 0x01);
    for copy in [(with_condition, note.clone()), ("2".to_string(), None)] {
        h.press_char(h.main, ']', 0x01);
        assert_eq!(pressed(&mut h, 'c'), copy);
    }
    // An entry that is not in view leaves out what a new result does.
    for (value, is_shortened) in [("2", false), (joined("x", 41).as_str(), true)] {
        let id = h.submit_and_deliver_value("1+1", value);
        let app = h.shell.app_mut();
        assert_eq!(app.history_entry_was_copied(id, &[]), is_shortened);
    }
}

#[test]
fn a_copy_leaves_the_name_of_the_operation_below_the_line() {
    let name = Some("Current operation: Factor in x");
    let mut h = CalcHarness::new();
    h.type_text(h.main, "1+1");
    h.shell.app_mut().come_back_with(Operation::FactorX);
    let own = name.map(str::to_string);
    assert_eq!(pressed(&mut h, 'c'), ("1+1".to_string(), own));
    h.platform.fail_next_set = Some(PlatformError::Exhausted);
    h.press_char(h.main, 'c', 0x01);
    assert!(h.shell.app().last_copy_error().is_some());
    assert_eq!(explained(&h), name);
}

#[test]
fn a_copy_of_a_result_that_is_shown_in_part_is_whole_and_says_so() {
    let sum = ["x"; 41].join(" + ");
    for (locale, note) in [
        (Locale::En, "Copied in full, with what is left out here"),
        (Locale::De, "Vollständig kopiert, auch was hier fehlt"),
    ] {
        let whole = (sum.clone(), Some(note.to_string()));
        let mut h = CalcHarness::new();
        h.shell.app_mut().set_locale(locale);
        h.submit_and_deliver_value("1+1", &sum);
        assert_eq!(pressed(&mut h, 'c'), whole);
        let color = h.shell.app().notice().map(|(_, color)| color);
        assert_eq!(color, Some(ColorToken::Text));
        // Nothing is left out once the place is opened twice.
        for _ in 0..2 {
            assert_eq!(pressed(&mut h, 'c'), whole);
            h.press_named(h.main, NamedKey::EXECUTE, 0x04);
        }
        assert_eq!(pressed(&mut h, 'c'), (sum.clone(), None));
        // The entry of the history still leaves it out.
        h.switch_to_history();
        assert_eq!(pressed(&mut h, 'c'), whole);
        // Nothing is said about a copy that the platform refuses.
        h.press_char(h.main, 'c', 0x01);
        assert_eq!(explained(&h), Some(note));
        h.platform.fail_next_set = Some(PlatformError::Exhausted);
        h.press_char(h.main, 'c', 0x01);
        assert_eq!(explained(&h), None);
        // A short result says nothing.
        h.switch_to_line();
        h.submit_and_deliver_value("1+1", "2");
        assert_eq!(pressed(&mut h, 'c'), ("2".to_string(), None));
    }
}

/// The copy is the exact number in every notation, and the line below the input speaks
/// of what is left out when the notation that is chosen leaves out something. That a
/// number is rounded is not that.
#[test]
fn a_copy_of_a_number_is_exact_and_whole_in_every_notation() {
    let note = "Copied in full, with what is left out here";
    let [long, quotient] = ["7".repeat(45), format!("{}/7", "1".repeat(46))];
    // As a fraction, as a decimal, in scientific and in engineering notation. The
    // quotient has 45 digits before its point.
    for (value, is_shortened) in [
        ("1/3", [false; 4]),
        (&long, [true, true, false, false]),
        (&quotient, [true, true, false, false]),
    ] {
        let mut h = CalcHarness::new();
        let id = h.submit_and_deliver_value("1+1", value);
        for is_shortened in is_shortened {
            let settings = h.shell.app().settings();
            let own = is_shortened.then(|| note.to_string());
            let copy = (value.to_string(), own);
            assert_eq!(pressed(&mut h, 'c'), copy, "{settings:?}");
            // The whole result when it is selected, and the entry.
            h.press_char(h.main, ']', 0x01);
            assert_eq!(h.shell.app().focused_place(), FocusPlace::Result);
            assert_eq!(pressed(&mut h, 'c'), copy, "the part, {settings:?}");
            h.press_char(h.main, ']', 0x01);
            assert_eq!(h.shell.app().focused_history_entry(), Some(id));
            assert_eq!(pressed(&mut h, 'c'), copy, "the entry, {settings:?}");
            h.press_char(h.main, '[', 0x01);
            h.press_char(h.main, '[', 0x01);
            // The entry when it is not in view.
            let app = h.shell.app_mut();
            assert_eq!(app.history_entry_was_copied(id, &[]), is_shortened);
            h.press_char(h.main, 'e', 0x01);
            assert_ne!(h.shell.app().settings(), settings);
        }
        assert_eq!(h.shell.app().settings(), DisplaySettings::default());
    }
}

#[test]
fn a_stale_result_is_copied_when_the_line_is_empty() {
    let mut h = CalcHarness::new();
    h.submit_and_deliver_value("6*7", "42");
    // The line that was changed is copied, and its result is not.
    h.type_text(h.main, "+1");
    assert!(h.shell.app().result().text().unwrap().contains(", stale"));
    assert!(h.shell.app().can_cut());
    assert_eq!(copied(&mut h), "6*7+1");
    h.shell.app_mut().pad.clear().unwrap();
    assert!(h.shell.app().result().text().unwrap().contains(", stale"));
    assert!(h.shell.app().can_copy() && !h.shell.app().can_cut());
    assert_eq!(copied(&mut h), "42");
    let types = [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN];
    assert_eq!(h.platform.clipboard_offer_types(), types);
    assert_eq!(pressed(&mut h, 'x').0, "keep");
    assert_eq!(h.shell.app().last_copy_error(), Some(CopyError::ReadOnly));
}

#[test]
fn a_value_of_each_kind_that_is_read_back_is_offered_as_mathematics() {
    let both = [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN];
    for (kind, text, types) in [
        ("real-set", "Icc(0, 1)", &both[..]),
        ("real-algebraic", "root(-2 + x^2, 1)", &both),
        ("complex-algebraic", "croot(1 + x^2, 0)", &both),
        ("number-field", "field(1 + x^2, 1)", &both),
        (
            "field-element",
            "field_element(field(1 + x^2, 1), -a)",
            &both,
        ),
        ("relation", "x < 1", &both[1..]),
    ] {
        let mut h = CalcHarness::new();
        h.submit_and_deliver("1+1", "answer", &format!("{kind}\t{text}\ttrue\t-"));
        assert_eq!(copied(&mut h), text);
        assert_eq!(h.platform.clipboard_offer_types(), types);
    }
}

#[test]
fn a_selection_is_copied_as_the_current_operation_reads_it() {
    // With the name `true` as its numerator, this fraction is written with
    // brackets around it where a condition is read, and without them where an
    // expression is.
    for (operation, text) in [
        (Operation::IneqX, "(true/(x+1)) > 0"),
        (Operation::Eval, "true/(x+1) > 0"),
    ] {
        let mut h = CalcHarness::new();
        h.shell.app_mut().operation = operation;
        insert_templates(&mut h, "true/(x+1)");
        h.shell.app_mut().pad.insert_text(" > 0").unwrap();
        h.shell.app_mut().pad.select_all();
        assert_eq!(copied(&mut h), text, "{operation:?}");
    }
}

/// `Enter` right behind the key that opens the command palette, or behind the first
/// letter of a query, removes nothing, though each command that would is there.
#[test]
fn enter_in_a_palette_that_has_just_opened_removes_nothing() {
    let removing = [CLEAR_HISTORY, CLEAR_LINE, DELETE_ENTRY];
    for selects in [false, true] {
        for query in ["", "c", "d", "l"] {
            let mut h = CalcHarness::new();
            h.submit_and_deliver_value("1+2", "3");
            h.submit_and_deliver_value("4*5", "20");
            if selects {
                h.switch_to_history();
            }
            let selected = h.shell.app().focused_history_entry();
            assert_eq!(selected.is_some(), selects);
            let history = h.shell.app().scratchpad().history().to_vec();
            assert_eq!(history.len(), 2);

            let palette = h.open_palette();
            for id in removing {
                let state = h.command_state(id, KeyMapProfile::Host);
                assert_eq!(state.enabled, selects || id != DELETE_ENTRY, "{id}");
            }
            h.type_text(palette, query);
            let matches = h.shell.app().active_palette().unwrap().open().matches();
            let removes = matches.iter().any(|it| removing.contains(&it.state.id));
            assert!(removes, "{query:?}");
            h.press_named(palette, NamedKey::EXECUTE, 0);

            let app = h.shell.app();
            let run = app.last_palette_command();
            if query.is_empty() {
                // It changes only how numbers are shown, and can be chosen back.
                assert_eq!(run, Some(DIGITS_06));
            }
            assert!(!run.is_some_and(|id| removing.contains(&id)), "{query:?}");
            assert_eq!(app.input().value(), "4*5", "{query:?}");
            assert_eq!(app.scratchpad().history(), history, "{query:?}");
            assert_eq!(h.aux.dialog_surface(), None, "{query:?}");
        }
    }
}
