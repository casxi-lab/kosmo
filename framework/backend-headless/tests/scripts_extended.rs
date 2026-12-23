//! Extended deterministic script tests on `HeadlessBackend` covering frame
//! pacing and presentation feedback, auxiliary surface roles and closure,
//! same-round region-generation tail-key drop, and surface loss with epoch
//! advancement and capability updates.

#![cfg(feature = "test-hooks")]
#![allow(
    clippy::unwrap_used,
    reason = "test scripts parse and run deterministically"
)]

use std::collections::BTreeMap;
use std::path::Path;

use kosmo_backend_headless::HeadlessBackend;
use kosmo_platform::accesskit::TreeUpdate;
use kosmo_platform::{
    AccessibilitySink, AccessibilityTree, Capabilities, ClipboardData, ClipboardPort,
    ClipboardSnapshot, Clock, EventSource, FaultPort, PixelBufferMut, PixelSize, Platform,
    PlatformCaps, PlatformError, PlatformEvent, PlatformTestHooks, PresentationOutcome, Presenter,
    ReadBack, ResourceId, ResourceProvider, Stamp, SurfaceId, SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_render::Command;
use kosmo_testkit::pixels::format_name;
use kosmo_testkit::script::{Driver, Problem, Record, Script};
use kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
use kosmo_types::{DamageRect, Fx, MonoTime, NamedKey, PixelFormat, Point, Rect, Size};
use kosmo_ui::{
    App, Binding, ColorToken, CommandId, Context, Control, DELETE_BACKWARD, DrawContext, Handling,
    INSERT_TEXT, JobPort, Key, Kind, Mods, Node, Out, Phase, Shell, ShellError, Trigger, View,
};

const SCRIPT_FRAME_FEEDBACK: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/frame-and-feedback.script"
);
const SCRIPT_SURFACE_ROLES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/surface-roles.script"
);
const SCRIPT_REGION_GEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/region-gen.script"
);
const SCRIPT_SURFACE_LOST_CAPS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/surface-lost-and-caps.script"
);

const ADVANCE_REGION: CommandId = CommandId::new("test", "AdvanceRegion", false);

const CONTROL_BINDINGS: &[Binding] = &[Binding {
    trigger: Trigger::Named(NamedKey::PAGE_DOWN),
    mods: Mods::NONE,
    command: ADVANCE_REGION,
}];

/// No-op job port for script tests that exercise platform/focus behavior.
#[derive(Default)]
struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = u64;
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<u64, ()> {
        Err(())
    }

    fn cancel(&mut self, _: &u64) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Debug, Default)]
struct ScriptApp {
    text: String,
    focused: bool,
}

#[derive(Clone, Copy, Debug)]
enum Msg {
    Insert(char),
    Delete,
    Focus(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScriptControl {
    len: usize,
    focused: bool,
}

impl Control<ScriptApp> for ScriptControl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("script-control")
    }

    fn bindings(&self) -> &'static [Binding] {
        CONTROL_BINDINGS
    }

    fn handle(
        &self,
        phase: Phase,
        command: &kosmo_ui::Command,
        cx: &mut Context<'_, ScriptApp, ()>,
    ) -> Handling {
        if phase == Phase::Target && command.id == ADVANCE_REGION {
            assert!(cx.advance_region_focus());
            return Handling::Handled;
        }
        Handling::Unhandled
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, ScriptApp, ()>) {
        cx.message(Msg::Focus(holds));
    }

    fn layout(&self, _: &()) -> Node<'_> {
        Node::Fixed(Size::ZERO)
    }

    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        let size = cx.size();
        let bg = if self.focused {
            ColorToken::Text
        } else {
            ColorToken::TextSecondary
        };
        let bg_color = cx.color(bg);
        cx.draw(Command::FillRect {
            rect: Rect::new(Point::new(Fx::ZERO, Fx::ZERO), size),
            color: bg_color,
        });
        let accent = cx.color(ColorToken::Accent);
        for index in 0..self.len {
            let x = i32::try_from(index).unwrap_or(0) * 4 + 2;
            if let (Some(px), Some(py), Some(w), Some(h)) = (
                Fx::from_pixels(x),
                Fx::from_pixels(2),
                Fx::from_pixels(3),
                Fx::from_pixels(4),
            ) && let Some(bar_size) = Size::new(w, h)
            {
                cx.draw(Command::FillRect {
                    rect: Rect::new(Point::new(px, py), bar_size),
                    color: accent,
                });
            }
        }
    }
}

impl App for ScriptApp {
    type Message = Msg;
    type Control = ScriptControl;
    type Port = NoJobs;

    fn update(&mut self, message: kosmo_ui::Message<Self>, _: &mut Out<Self>) {
        match message {
            kosmo_ui::Message::Own(Msg::Insert(c)) => self.text.push(c),
            kosmo_ui::Message::Own(Msg::Delete) => {
                self.text.pop();
            }
            kosmo_ui::Message::Own(Msg::Focus(holds)) => self.focused = holds,
            _ => {}
        }
    }

    fn view(&self) -> View<ScriptControl> {
        View::new(
            Key::new(0),
            ScriptControl {
                len: self.text.len(),
                focused: self.focused,
            },
        )
        .region()
        .focused()
    }

    fn command(&self, command: &kosmo_ui::Command) -> Option<Msg> {
        match command.id {
            INSERT_TEXT => command.text.map(Msg::Insert),
            DELETE_BACKWARD => Some(Msg::Delete),
            _ => None,
        }
    }
}

/// Thin wrapper over `HeadlessBackend` that records delivered non-key platform
/// events in deterministic order so checkpoints capture frame pacing,
/// presentation feedback, surface closure/loss and capability updates.
struct ObservingBackend {
    inner: HeadlessBackend,
    observed: Vec<String>,
}

impl ObservingBackend {
    fn new() -> ObservingBackend {
        let caps = PlatformCaps::new(
            vec![
                PixelFormat::Rgba8Premul,
                PixelFormat::Xrgb8888,
                PixelFormat::Rgb565,
                PixelFormat::Argb8888Premul,
            ],
            PixelSize::new(64, 48).unwrap(),
        );
        let sans = include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
        let mono = include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
        let math = include_bytes!("../../text/assets/fonts/firamath/FiraMath-Regular.otf");
        let resources = BTreeMap::from([
            (ResourceId::new(SANS_FILE), sans.to_vec()),
            (ResourceId::new(MONO_FILE), mono.to_vec()),
            (ResourceId::new(MATH_FILE), math.to_vec()),
        ]);
        ObservingBackend {
            inner: HeadlessBackend::new(caps, resources),
            observed: Vec::new(),
        }
    }

    fn take_observed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.observed)
    }
}

fn format_caps(caps: &PlatformCaps) -> String {
    let formats: Vec<&str> = caps
        .formats()
        .iter()
        .map(|&fmt| format_name(fmt).unwrap_or("unknown"))
        .collect();
    format!(
        "{}x{} {}",
        caps.output().width(),
        caps.output().height(),
        formats.join(",")
    )
}

impl Platform for ObservingBackend {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.inner.shutdown()
    }
}

impl EventSource for ObservingBackend {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        let start = out.len();
        let end = self.inner.wait(deadline, out)?;
        for event in &out[start..] {
            match *event {
                PlatformEvent::Frame { surface, hint } => self.observed.push(format!(
                    "frame {} target={} interval={}",
                    surface.get(),
                    hint.target_time.as_nanos(),
                    hint.interval_ns
                )),
                PlatformEvent::PresentationFeedback {
                    surface,
                    commit_seq,
                    outcome,
                } => match outcome {
                    PresentationOutcome::Presented { time } => self.observed.push(format!(
                        "feedback {} seq={commit_seq} presented {}",
                        surface.get(),
                        time.as_nanos()
                    )),
                    PresentationOutcome::Discarded => self.observed.push(format!(
                        "feedback {} seq={commit_seq} discarded",
                        surface.get()
                    )),
                    _ => {}
                },
                PlatformEvent::SurfaceClosed { surface } => self
                    .observed
                    .push(format!("surface-closed {}", surface.get())),
                PlatformEvent::SurfaceLost { surface, new_epoch } => self.observed.push(format!(
                    "surface-lost {} epoch={}",
                    surface.get(),
                    new_epoch.get()
                )),
                PlatformEvent::CapsChanged { caps } => self
                    .observed
                    .push(format!("caps-changed {}", format_caps(&caps))),
                _ => {}
            }
        }
        Ok(end)
    }
}

impl Clock for ObservingBackend {
    fn now(&self) -> MonoTime {
        self.inner.now()
    }
}

impl SurfacePort for ObservingBackend {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        self.inner.create_surface(req)
    }

    fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.inner.destroy_surface(s)
    }
}

impl Presenter for ObservingBackend {
    fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        self.inner.buffer(s)
    }

    fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        self.inner.present(s, damage)?;
        let rects: Vec<String> = damage
            .iter()
            .map(|r| format!("{},{},{},{}", r.x(), r.y(), r.width(), r.height()))
            .collect();
        self.observed
            .push(format!("present {} {}", s.get(), rects.join(";")));
        Ok(())
    }

    fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.inner.request_frame(s)
    }
}

impl Capabilities for ObservingBackend {
    fn caps(&self) -> PlatformCaps {
        self.inner.caps()
    }
}

impl ResourceProvider for ObservingBackend {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.inner.resource(id)
    }
}

impl AccessibilitySink for ObservingBackend {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        self.inner.update(surface, update)
    }
}

impl ClipboardPort for ObservingBackend {
    fn set_clipboard(
        &mut self,
        surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        self.inner.set_clipboard(surface, snapshot)
    }

    fn get_clipboard(
        &mut self,
        surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        self.inner.get_clipboard(surface, wanted_type)
    }
}

impl PlatformTestHooks for ObservingBackend {
    fn inject(&mut self, e: PlatformEvent) -> Result<(), PlatformError> {
        self.inner.inject(e)
    }

    fn advance_to(&mut self, time: MonoTime) -> Result<(), PlatformError> {
        self.inner.advance_to(time)
    }

    fn read_back(&self, s: SurfaceId) -> Result<Option<ReadBack<'_>>, PlatformError> {
        self.inner.read_back(s)
    }

    fn inject_fault(&mut self, port: FaultPort, error: PlatformError) -> Result<(), PlatformError> {
        self.inner.inject_fault(port, error)
    }

    fn a11y_tree(&self, s: SurfaceId) -> Result<Option<&AccessibilityTree>, PlatformError> {
        self.inner.a11y_tree(s)
    }
}

struct ScriptDriver {
    shell: Shell<ScriptApp>,
    displays: BTreeMap<SurfaceId, String>,
    observed: Vec<String>,
    last_caps: String,
    active_surface: SurfaceId,
}

impl ScriptDriver {
    fn new() -> ScriptDriver {
        ScriptDriver {
            shell: Shell::new(ScriptApp::default(), NoJobs),
            displays: BTreeMap::new(),
            observed: Vec::new(),
            last_caps: String::new(),
            active_surface: SurfaceId::new(1),
        }
    }
}

impl Driver<ObservingBackend> for ScriptDriver {
    type Error = ShellError;

    fn round(&mut self, platform: &mut ObservingBackend) -> Result<WaitEnd, ShellError> {
        let deadline = self.shell.next_deadline();
        let end = self.shell.run_round(platform, deadline)?;
        self.last_caps = format_caps(&platform.caps());
        self.observed.extend(platform.take_observed());
        for (surface, list, _) in &end.output.frames {
            self.displays.insert(*surface, list.text());
            self.active_surface = *surface;
        }
        Ok(end.wait)
    }

    fn pending(&self) -> bool {
        self.shell.has_receipts()
    }

    fn next_deadline(&self) -> Option<MonoTime> {
        self.shell.next_deadline()
    }

    fn focus_stamp(&self, surface: SurfaceId) -> Option<Stamp> {
        self.shell.runtime().focus(surface).map(|(stamp, _)| stamp)
    }

    fn view(&self, out: &mut Vec<String>) {
        let counts = self.shell.runtime().counts();
        let region_gen = self.shell.runtime().region_gen(self.active_surface);
        out.push(format!(
            "focused {}",
            if self.shell.app().focused {
                "yes"
            } else {
                "no"
            }
        ));
        out.push(format!("text {:?}", self.shell.app().text));
        out.push(format!("region-gen {}", region_gen.get()));
        out.push(format!(
            "dropped epoch={} gen={} region-gen={} no-focus={}",
            counts.dropped_epoch,
            counts.dropped_generation,
            counts.dropped_region_generation,
            counts.dropped_no_focus
        ));
        out.push(format!("caps {}", self.last_caps));
        out.extend(self.observed.iter().cloned());
    }

    fn display(&self, surface: SurfaceId, out: &mut String) {
        if let Some(text) = self.displays.get(&surface) {
            out.push_str(text);
        }
    }
}

fn run_script(path: &str) -> (Record, ObservingBackend) {
    let script = Script::read(Path::new(path)).unwrap();
    let mut backend = ObservingBackend::new();
    let mut driver = ScriptDriver::new();
    let record = script.run(&mut backend, &mut driver).unwrap();
    (record, backend)
}

fn assert_deterministic_twice(path: &str) -> (Record, ObservingBackend) {
    let (first, backend) = run_script(path);
    let (second, _) = run_script(path);
    assert_eq!(first.checkpoints(), second.checkpoints());
    assert_eq!(first.text().as_bytes(), second.text().as_bytes());
    (first, backend)
}

#[test]
fn script_frame_and_feedback_is_deterministic_and_covers_presented_and_discarded() {
    let (record, _) = assert_deterministic_twice(SCRIPT_FRAME_FEEDBACK);
    let sections = record.checkpoints();
    assert_eq!(sections.len(), 4);

    // Checkpoint 1: initial present completed with commit_seq 1, zero frames requested.
    assert!(sections[0].contains("feedback 1 seq=1 presented 0\n"));
    assert!(!sections[0].contains("frame 1 "));
    assert!(sections[0].contains("pixels 1 64x48 stride=256 rgba8-premul sha256="));

    // Checkpoint 2: duplicate request_frame coalesced into exactly one Frame event.
    assert_eq!(
        sections[1]
            .matches("frame 1 target=16666667 interval=16666667\n")
            .count(),
        1
    );

    // Checkpoint 3: advancing to 16_666_667 ns and requesting again emits the second Frame.
    assert_eq!(
        sections[2]
            .matches("frame 1 target=33333334 interval=16666667\n")
            .count(),
        1
    );

    // Checkpoint 4: typing 'a' presents seq=2 at 20_000_000 ns alongside injected Discarded seq=99.
    assert!(sections[3].contains("text \"a\"\n"));
    assert!(sections[3].contains("feedback 1 seq=2 presented 20000000\n"));
    assert!(sections[3].contains("feedback 1 seq=99 discarded\n"));
    assert_ne!(
        sections[0].lines().last().unwrap(),
        sections[3].lines().last().unwrap()
    );
}

#[test]
fn script_surface_roles_is_deterministic_and_handles_close_and_destroy() {
    let (record, _) = assert_deterministic_twice(SCRIPT_SURFACE_ROLES);
    let sections = record.checkpoints();
    assert_eq!(sections.len(), 3);

    // Checkpoint 1: Main (1), Popup (2), Dialog (3) and Overlay (4) all rendered.
    assert!(sections[0].contains("pixels 1 64x48 stride=256 rgba8-premul sha256="));
    assert!(sections[0].contains("pixels 2 24x16 stride=96 rgba8-premul sha256="));
    assert!(sections[0].contains("pixels 3 32x24 stride=128 rgba8-premul sha256="));
    assert!(sections[0].contains("pixels 4 64x16 stride=256 rgba8-premul sha256="));

    // Checkpoint 2: SurfaceClosed delivered for popup surface 2.
    assert!(sections[1].contains("surface-closed 2\n"));

    // Checkpoint 3: surface 2 destroyed; remaining surfaces 1, 3, 4 rendered 'k'.
    assert!(sections[2].contains("text \"k\"\n"));
    assert!(!sections[2].contains("display 2 "));
    assert!(!sections[2].contains("pixels 2 "));
    assert!(sections[2].contains("pixels 1 64x48 stride=256 rgba8-premul sha256="));
    assert!(sections[2].contains("pixels 3 32x24 stride=128 rgba8-premul sha256="));
    assert!(sections[2].contains("pixels 4 64x16 stride=256 rgba8-premul sha256="));
}

#[test]
fn script_region_gen_is_deterministic_and_drops_same_round_tail_keys() {
    let (record, _) = assert_deterministic_twice(SCRIPT_REGION_GEN);
    let sections = record.checkpoints();
    assert_eq!(sections.len(), 3);

    // Checkpoint 1: initial key handled under RegionGen 0.
    assert!(sections[0].contains("text \"a\"\n"));
    assert!(sections[0].contains("region-gen 0\n"));
    assert!(sections[0].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=0\n"));

    // Checkpoint 2: page-down advanced RegionGen to 1; same-round tail keys 'b' and 'c' dropped.
    assert!(sections[1].contains("text \"a\"\n"));
    assert!(sections[1].contains("region-gen 1\n"));
    assert!(sections[1].contains("dropped epoch=0 gen=0 region-gen=2 no-focus=0\n"));

    // Checkpoint 3: next-round key 'd' receives fresh RegionGen 1 and is dispatched normally.
    assert!(sections[2].contains("text \"ad\"\n"));
    assert!(sections[2].contains("region-gen 1\n"));
    assert!(sections[2].contains("dropped epoch=0 gen=0 region-gen=2 no-focus=0\n"));
    assert_ne!(
        sections[0].lines().last().unwrap(),
        sections[2].lines().last().unwrap()
    );
}

#[test]
fn script_surface_lost_and_caps_is_deterministic_and_rebuilds_under_new_epoch() {
    let (record, backend) = assert_deterministic_twice(SCRIPT_SURFACE_LOST_CAPS);
    let sections = record.checkpoints();
    assert_eq!(sections.len(), 4);

    // Checkpoint 1: surface 1 rendered 'a'.
    assert!(sections[0].contains("text \"a\"\n"));
    assert!(sections[0].contains("pixels 1 64x48 stride=256 rgba8-premul sha256="));

    // Checkpoint 2: SurfaceLost observed with epoch=2.
    assert!(sections[1].contains("surface-lost 1 epoch=2\n"));

    // Checkpoint 3: surface 1 destroyed and rebuilt as surface 2 with a full-surface redraw.
    assert!(!sections[2].contains("pixels 1 "));
    assert!(sections[2].contains("focused yes\n"));
    assert!(sections[2].contains("present 2 0,0,64,48\n"));
    let px_after_rebuild = sections[2]
        .lines()
        .find(|line| line.starts_with("pixels 2 64x48 stride=256 rgba8-premul sha256="))
        .unwrap();

    // Checkpoint 4: stale epoch=1 key dropped, live epoch=2 key 'b' accepted, CapsChanged applied.
    assert!(sections[3].contains("text \"ab\"\n"));
    assert!(sections[3].contains("dropped epoch=1 gen=0 region-gen=0 no-focus=0\n"));
    assert!(sections[3].contains("caps-changed 128x96 rgba8-premul,xrgb8888\n"));
    assert!(sections[3].contains("caps 128x96 rgba8-premul,xrgb8888\n"));
    let px_after_key = sections[3]
        .lines()
        .find(|line| line.starts_with("pixels 2 64x48 stride=256 rgba8-premul sha256="))
        .unwrap();
    assert_ne!(px_after_rebuild, px_after_key);
    assert_eq!(backend.caps().output(), PixelSize::new(128, 96).unwrap());
    assert_eq!(
        backend.caps().formats(),
        &[PixelFormat::Rgba8Premul, PixelFormat::Xrgb8888]
    );
}

#[test]
fn runner_rejects_extended_lines_referencing_unknown_surfaces() {
    for (body, missing) in [
        ("request-frame 9\n", 9),
        ("feedback discarded 9 seq=1\n", 9),
        ("surface close 9\n", 9),
        ("surface destroy 9\n", 9),
        ("surface lost 9 epoch=2\n", 9),
        (
            "surface destroy 1\nat 1000 press 7:4 char:a mods=0000 stamp=1/1\n",
            1,
        ),
    ] {
        let text = format!("kosmo-script 1 surface 64x48 rgba8-premul\n{body}");
        let script = Script::parse(text.as_bytes()).unwrap();
        let mut backend = ObservingBackend::new();
        let mut driver = ScriptDriver::new();
        let err = script.run(&mut backend, &mut driver).unwrap_err();
        assert_eq!(err.problem, Problem::NoSurface(missing), "{body}");
    }
}

#[test]
fn surface_closed_clears_pushed_accessibility_state_in_runtime() {
    let mut backend = ObservingBackend::new();
    let main = backend
        .create_surface(SurfaceRequest {
            role: kosmo_platform::SurfaceRole::Main,
            size: PixelSize::new(64, 48).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let popup = backend
        .create_surface(SurfaceRequest {
            role: kosmo_platform::SurfaceRole::Popup {
                parent: main,
                anchor: DamageRect::new(0, 0, 16, 16).unwrap(),
            },
            size: PixelSize::new(24, 16).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();

    let mut shell = Shell::new(ScriptApp::default(), NoJobs);
    // Round 1 lays out both main and popup and pushes their initial full a11y trees.
    let end1 = shell
        .run_round(&mut backend, shell.next_deadline())
        .unwrap();
    assert!(
        end1.output
            .accessibility
            .iter()
            .any(|(s, u)| *s == popup && u.tree.is_some()),
        "initial configure must push full a11y tree for popup"
    );

    // Deliver SurfaceClosed for popup so Shell forgets its surface and pushed a11y state.
    backend
        .inject(PlatformEvent::SurfaceClosed { surface: popup })
        .unwrap();
    let end2 = shell
        .run_round(&mut backend, shell.next_deadline())
        .unwrap();
    assert!(end2.output.accessibility.iter().all(|(s, _)| *s != popup));

    // If popup receives a Configure again without any control-tree change, forgetting
    // its prior pushed state guarantees a fresh full TreeUpdate (`tree.is_some()`).
    backend
        .inject(PlatformEvent::Configure {
            surface: popup,
            size: PixelSize::new(24, 16).unwrap(),
        })
        .unwrap();
    let end3 = shell
        .run_round(&mut backend, shell.next_deadline())
        .unwrap();
    assert!(
        end3.output
            .accessibility
            .iter()
            .any(|(s, u)| *s == popup && u.tree.is_some()),
        "SurfaceClosed must clear Runtime::pushed so a later Configure emits a full tree update"
    );
}
