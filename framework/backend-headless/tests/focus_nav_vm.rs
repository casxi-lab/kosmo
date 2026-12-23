//! Deterministic headless VM script tests covering framework multi-surface
//! management (`Popup`, `Dialog`, `Overlay`), per-surface two-level focus and
//! navigation, cascade closure, surface-closed cleanup, and stacking invariants.
//!
//! Each `.script` file in `tests/scripts/` is replayed twice on
//! `HeadlessBackend` and compared byte for byte against both runs and against
//! its committed `.expected` transcript. To regenerate the `.expected` files
//! after an intentional change, run:
//!
//! ```sh
//! cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-headless --features test-hooks --test focus_nav_vm -- --ignored write_expected
//! ```

#![cfg(feature = "test-hooks")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "headless VM script tests use deterministic fixtures and diagnostic assertions"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kosmo_backend_headless::HeadlessBackend;
use kosmo_platform::accesskit::TreeUpdate;
use kosmo_platform::{
    AccessibilitySink, AccessibilityTree, Capabilities, ClipboardData, ClipboardPort,
    ClipboardSnapshot, Clock, EventSource, FaultPort, PixelBufferMut, PixelSize, Platform,
    PlatformCaps, PlatformError, PlatformEvent, PlatformTestHooks, Presenter, ReadBack, ResourceId,
    ResourceProvider, Stamp, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_render::Command;
use kosmo_testkit::script::{Driver, Record, Script};
use kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
use kosmo_types::{DamageRect, Fx, MonoTime, PixelFormat, Point, Rect, Size};
use kosmo_ui::{
    App, Binding, CANCEL_JOB, ColorToken, Column, Context, Control, DISMISS_OVERLAY, DrawContext,
    FOCUS_NAV_BINDINGS, FocusManager, FocusNode, FocusTree, Handling, INSERT_TEXT, JobPort, Key,
    Kind, Node, OVERLAY_BINDINGS, Out, PageId, Phase, RegionId, Row, Runtime, ScopeId, ScopeWrap,
    Shell, ShellError, SurfaceError, SurfaceManager, View, WidgetId,
};

const SCRIPT_POPUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/popup-open-position-dismiss.script"
);
const EXPECTED_POPUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/popup-open-position-dismiss.expected"
);

const SCRIPT_NESTED_POPUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/nested-popup-cascade-close.script"
);
const EXPECTED_NESTED_POPUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/nested-popup-cascade-close.expected"
);

const SCRIPT_MODAL_DIALOG: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/modal-dialog-trap-and-return.script"
);
const EXPECTED_MODAL_DIALOG: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/modal-dialog-trap-and-return.expected"
);

const SCRIPT_OVERLAY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/overlay-open-reposition-close.script"
);
const EXPECTED_OVERLAY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/overlay-open-reposition-close.expected"
);

const SCRIPT_CLOSED_CLEANUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/surface-closed-focus-and-redraw-cleanup.script"
);
const EXPECTED_CLOSED_CLEANUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/scripts/surface-closed-focus-and-redraw-cleanup.expected"
);

const ALL_SCRIPTS: [(&str, &str); 5] = [
    (SCRIPT_POPUP, EXPECTED_POPUP),
    (SCRIPT_NESTED_POPUP, EXPECTED_NESTED_POPUP),
    (SCRIPT_MODAL_DIALOG, EXPECTED_MODAL_DIALOG),
    (SCRIPT_OVERLAY, EXPECTED_OVERLAY),
    (SCRIPT_CLOSED_CLEANUP, EXPECTED_CLOSED_CLEANUP),
];

const OUTPUT_W: u32 = 128;
const OUTPUT_H: u32 = 96;

const PAGE_MAIN: PageId = PageId::new(1);
const SCOPE_MAIN: ScopeId = ScopeId::new(1);
const SCOPE_POPUP: ScopeId = ScopeId::new(2);
const SCOPE_DIALOG: ScopeId = ScopeId::new(3);
const SCOPE_OVERLAY: ScopeId = ScopeId::new(4);

const REG_MAIN_0: RegionId = RegionId::new(1);
const REG_MAIN_1: RegionId = RegionId::new(2);
const REG_POPUP: RegionId = RegionId::new(3);
const REG_DIALOG: RegionId = RegionId::new(4);
const REG_OVERLAY: RegionId = RegionId::new(5);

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

#[derive(Clone, Copy, Debug)]
enum VmMsg {
    Insert(u64, char),
    DismissOverlay,
    CancelDialog,
}

#[derive(Debug, Default)]
struct VmApp {
    inputs: Vec<(u64, char)>,
    dismiss_count: u32,
    cancel_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellRole {
    Root,
    Row,
    Main,
    Popup,
    Dialog,
    Overlay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VmControl {
    id: u64,
    role: CellRole,
    input_len: usize,
}

impl Control<VmApp> for VmControl {
    type State = bool;

    fn kind(&self) -> Kind {
        Kind::new("vm-cell")
    }

    fn bindings(&self) -> &'static [Binding] {
        match self.role {
            CellRole::Root => FOCUS_NAV_BINDINGS,
            CellRole::Popup => OVERLAY_BINDINGS,
            _ => &[],
        }
    }

    fn handle(
        &self,
        phase: Phase,
        command: &kosmo_ui::Command,
        cx: &mut Context<'_, VmApp, bool>,
    ) -> Handling {
        if phase != Phase::Target {
            return Handling::Unhandled;
        }
        if command.id == INSERT_TEXT
            && let Some(ch) = command.text
        {
            cx.message(VmMsg::Insert(self.id, ch));
            return Handling::Handled;
        }
        if command.id == DISMISS_OVERLAY {
            cx.message(VmMsg::DismissOverlay);
            return Handling::Handled;
        }
        if command.id == CANCEL_JOB && self.role == CellRole::Dialog {
            cx.message(VmMsg::CancelDialog);
            return Handling::Handled;
        }
        Handling::Unhandled
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, VmApp, bool>) {
        *cx.state_mut() = holds;
    }

    fn layout(&self, _: &bool) -> Node<'_> {
        match self.role {
            CellRole::Root => Node::Column(Column::new()),
            CellRole::Row => Node::Row(Row::new()),
            _ => Node::Fixed(
                Size::new(Fx::from_pixels(8).unwrap(), Fx::from_pixels(8).unwrap()).unwrap(),
            ),
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, bool>) {
        if matches!(self.role, CellRole::Root | CellRole::Row) {
            return;
        }
        let color_token = if *cx.state() {
            ColorToken::Accent
        } else if self.input_len > 0 {
            ColorToken::Text
        } else {
            ColorToken::TextSecondary
        };
        let color = cx.color(color_token);
        cx.draw(Command::FillRect {
            rect: Rect::new(Point::new(Fx::ZERO, Fx::ZERO), cx.size()),
            color,
        });
    }
}

impl App for VmApp {
    type Message = VmMsg;
    type Control = VmControl;
    type Port = NoJobs;

    fn update(&mut self, message: kosmo_ui::Message<Self>, _: &mut Out<Self>) {
        match message {
            kosmo_ui::Message::Own(VmMsg::Insert(id, ch)) => self.inputs.push((id, ch)),
            kosmo_ui::Message::Own(VmMsg::DismissOverlay) => self.dismiss_count += 1,
            kosmo_ui::Message::Own(VmMsg::CancelDialog) => self.cancel_count += 1,
            _ => {}
        }
    }

    fn view(&self) -> View<VmControl> {
        let len = self.inputs.len();
        let cell = |id: u64, role: CellRole| {
            View::new(
                Key::new(id),
                VmControl {
                    id,
                    role,
                    input_len: len,
                },
            )
        };
        View::new(
            Key::new(0),
            VmControl {
                id: 0,
                role: CellRole::Root,
                input_len: len,
            },
        )
        .region()
        .child(
            View::new(
                Key::new(100),
                VmControl {
                    id: 100,
                    role: CellRole::Row,
                    input_len: len,
                },
            )
            .child(cell(1, CellRole::Main))
            .child(cell(2, CellRole::Main))
            .child(cell(3, CellRole::Popup))
            .child(cell(4, CellRole::Popup)),
        )
        .child(
            View::new(
                Key::new(200),
                VmControl {
                    id: 200,
                    role: CellRole::Row,
                    input_len: len,
                },
            )
            .child(cell(5, CellRole::Dialog))
            .child(cell(6, CellRole::Dialog))
            .child(cell(7, CellRole::Overlay)),
        )
    }

    fn command(&self, _: &kosmo_ui::Command) -> Option<VmMsg> {
        None
    }
}

fn make_headless(width: u32, height: u32) -> HeadlessBackend {
    let caps = PlatformCaps::new(
        vec![
            PixelFormat::Rgba8Premul,
            PixelFormat::Xrgb8888,
            PixelFormat::Rgb565,
            PixelFormat::Argb8888Premul,
        ],
        PixelSize::new(width, height).unwrap(),
    );
    let sans = include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
    let mono = include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
    let math = include_bytes!("../../text/assets/fonts/firamath/FiraMath-Regular.otf");
    let resources = BTreeMap::from([
        (ResourceId::new(SANS_FILE), sans.to_vec()),
        (ResourceId::new(MONO_FILE), mono.to_vec()),
        (ResourceId::new(MATH_FILE), math.to_vec()),
    ]);
    HeadlessBackend::new(caps, resources)
}

fn role_tag(role: SurfaceRole) -> &'static str {
    match role {
        SurfaceRole::Main => "main",
        SurfaceRole::Popup { .. } => "popup",
        SurfaceRole::Dialog { modal: true, .. } => "dialog-modal",
        SurfaceRole::Dialog { modal: false, .. } => "dialog",
        SurfaceRole::Overlay => "overlay",
        _ => "other",
    }
}

/// Platform wrapper pairing `HeadlessBackend` with `SurfaceManager` so surface
/// creation, anchored clamping, cascade closure, capability resize clamping,
/// and accessibility full-tree pushes are deterministically observed.
struct VmBackend {
    inner: HeadlessBackend,
    manager: SurfaceManager,
    pending_created: Vec<(SurfaceId, SurfaceRole)>,
    a11y_full_updates: BTreeMap<SurfaceId, u32>,
    a11y_delta_updates: BTreeMap<SurfaceId, u32>,
    observed: Vec<String>,
}

impl VmBackend {
    fn new() -> VmBackend {
        let output = PixelSize::new(OUTPUT_W, OUTPUT_H).unwrap();
        VmBackend {
            inner: make_headless(OUTPUT_W, OUTPUT_H),
            manager: SurfaceManager::new(output),
            pending_created: Vec::new(),
            a11y_full_updates: BTreeMap::new(),
            a11y_delta_updates: BTreeMap::new(),
            observed: Vec::new(),
        }
    }

    fn take_created(&mut self) -> Vec<(SurfaceId, SurfaceRole)> {
        std::mem::take(&mut self.pending_created)
    }

    fn take_observed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.observed)
    }

    fn manager(&self) -> &SurfaceManager {
        &self.manager
    }

    fn a11y_full_counts(&self) -> &BTreeMap<SurfaceId, u32> {
        &self.a11y_full_updates
    }
}

impl Platform for VmBackend {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.inner.shutdown()
    }
}

impl Capabilities for VmBackend {
    fn caps(&self) -> PlatformCaps {
        self.inner.caps()
    }
}

impl Clock for VmBackend {
    fn now(&self) -> MonoTime {
        self.inner.now()
    }
}

impl EventSource for VmBackend {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        let mut raw = Vec::new();
        let end = self.inner.wait(deadline, &mut raw)?;
        for event in raw {
            match event {
                PlatformEvent::SurfaceClosed { surface } => {
                    let closed = self.manager.close_surface(surface);
                    if closed.is_empty() {
                        self.observed.push(format!("closed {}", surface.get()));
                        out.push(PlatformEvent::SurfaceClosed { surface });
                    } else {
                        for id in closed {
                            self.observed.push(format!("closed {}", id.get()));
                            out.push(PlatformEvent::SurfaceClosed { surface: id });
                        }
                    }
                }
                PlatformEvent::CapsChanged { ref caps } => {
                    self.manager.set_output(caps.output());
                    self.observed.push(format!(
                        "caps {}x{}",
                        caps.output().width(),
                        caps.output().height()
                    ));
                    out.push(event);
                }
                other => out.push(other),
            }
        }
        Ok(end)
    }
}

impl SurfacePort for VmBackend {
    fn create_surface(&mut self, request: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        let id = self.inner.create_surface(request)?;
        let bounds = self
            .manager
            .track_created(id, request, None)
            .map_err(|_| PlatformError::InvalidArgument)?;
        self.pending_created.push((id, request.role));
        self.observed.push(format!(
            "created {} {} {} {} {}x{}",
            id.get(),
            role_tag(request.role),
            bounds.x(),
            bounds.y(),
            bounds.width(),
            bounds.height()
        ));
        Ok(id)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
        let closed = self.manager.close_surface(surface);
        for id in closed {
            let _ = self
                .inner
                .inject(PlatformEvent::SurfaceClosed { surface: id });
        }
        self.inner.destroy_surface(surface)
    }
}

impl Presenter for VmBackend {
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

impl ResourceProvider for VmBackend {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.inner.resource(id)
    }
}

impl AccessibilitySink for VmBackend {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        if update.tree.is_some() {
            *self.a11y_full_updates.entry(surface).or_insert(0) += 1;
        } else {
            *self.a11y_delta_updates.entry(surface).or_insert(0) += 1;
        }
        self.inner.update(surface, update)
    }
}

impl ClipboardPort for VmBackend {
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

impl PlatformTestHooks for VmBackend {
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

struct VmDriver {
    shell: Shell<VmApp>,
    displays: BTreeMap<SurfaceId, String>,
    surfaces_order: Vec<String>,
    observed: Vec<String>,
    a11y_full: BTreeMap<SurfaceId, u32>,
    full_redraws: BTreeMap<SurfaceId, u32>,
    unattached: Vec<(SurfaceId, SurfaceRole)>,
    all_seen_surfaces: Vec<SurfaceId>,
}

impl VmDriver {
    fn new() -> VmDriver {
        VmDriver {
            shell: Shell::new(VmApp::default(), NoJobs),
            displays: BTreeMap::new(),
            surfaces_order: Vec::new(),
            observed: Vec::new(),
            a11y_full: BTreeMap::new(),
            full_redraws: BTreeMap::new(),
            unattached: Vec::new(),
            all_seen_surfaces: Vec::new(),
        }
    }

    fn attach_pending_surfaces(&mut self) {
        let preorder = self.shell.runtime().tree().preorder();
        if preorder.len() != 10 {
            return;
        }
        // Preorder: [root, row1, m0, m1, p0, p1, row2, d0, d1, o0]
        let (root, m0, m1, p0, p1, d0, d1, o0) = (
            preorder[0],
            preorder[2],
            preorder[3],
            preorder[4],
            preorder[5],
            preorder[7],
            preorder[8],
            preorder[9],
        );

        let pending = std::mem::take(&mut self.unattached);
        for (id, role) in pending {
            let (scope, wrap, reg_a, reg_b, w_a, w_b, k_a, k_b) = match role {
                SurfaceRole::Main => (
                    SCOPE_MAIN,
                    ScopeWrap::Clamp,
                    REG_MAIN_0,
                    REG_MAIN_1,
                    m0,
                    Some(m1),
                    1_u64,
                    2_u64,
                ),
                SurfaceRole::Popup { parent, .. } => {
                    self.shell.register_surface_parent(id, parent);
                    (
                        SCOPE_POPUP,
                        ScopeWrap::Wrap,
                        REG_POPUP,
                        REG_POPUP,
                        p0,
                        Some(p1),
                        3_u64,
                        4_u64,
                    )
                }
                SurfaceRole::Dialog { parent, .. } => {
                    if let Some(p) = parent {
                        self.shell.register_surface_parent(id, p);
                    }
                    (
                        SCOPE_DIALOG,
                        ScopeWrap::Wrap,
                        REG_DIALOG,
                        REG_DIALOG,
                        d0,
                        Some(d1),
                        5_u64,
                        6_u64,
                    )
                }
                SurfaceRole::Overlay => (
                    SCOPE_OVERLAY,
                    ScopeWrap::Clamp,
                    REG_OVERLAY,
                    REG_OVERLAY,
                    o0,
                    None,
                    7_u64,
                    0_u64,
                ),
                _ => continue,
            };

            let mut tree = FocusTree::new();
            tree.push(
                FocusNode::new(root, Key::new(0), None, PAGE_MAIN, reg_a, scope)
                    .with_focusable(false),
            )
            .unwrap();
            tree.push(FocusNode::new(
                w_a,
                Key::new(k_a),
                Some(root),
                PAGE_MAIN,
                reg_a,
                scope,
            ))
            .unwrap();
            if let Some(wb) = w_b {
                tree.push(FocusNode::new(
                    wb,
                    Key::new(k_b),
                    Some(root),
                    PAGE_MAIN,
                    reg_b,
                    scope,
                ))
                .unwrap();
            }
            let init_stamp = self.shell.runtime().focus(id).map_or(
                Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(0)),
                |(st, _)| st,
            );
            let mut mgr = FocusManager::new(PAGE_MAIN, scope, init_stamp);
            mgr.set_scope_wrap(scope, wrap);
            mgr.request_focus(&tree, root, w_a).unwrap();
            self.shell.runtime_mut().attach_focus_nav(id, tree, mgr);
        }
    }

    fn widget_key_label(&self, surface: SurfaceId, widget: Option<WidgetId>) -> String {
        let Some(w) = widget else {
            return "none".to_string();
        };
        self.shell
            .runtime()
            .focus_tree(surface)
            .and_then(|t| t.get(w))
            .map_or_else(|| "?".to_string(), |n| format!("k{}", n.key.get()))
    }
}

impl Driver<VmBackend> for VmDriver {
    type Error = ShellError;

    fn round(&mut self, platform: &mut VmBackend) -> Result<WaitEnd, ShellError> {
        for (id, role) in platform.take_created() {
            if !self.all_seen_surfaces.contains(&id) {
                self.all_seen_surfaces.push(id);
            }
            self.unattached.push((id, role));
        }
        self.attach_pending_surfaces();

        let deadline = self.shell.next_deadline();
        let end = self.shell.run_round(platform, deadline)?;

        self.attach_pending_surfaces();
        self.observed.extend(platform.take_observed());
        self.a11y_full = platform.a11y_full_counts().clone();

        for (surface, list, damage) in &end.output.frames {
            self.displays.insert(*surface, list.text());
            if let Some(size) = self.shell.size(*surface) {
                let full = damage.rects().iter().any(|r| {
                    r.x() == 0
                        && r.y() == 0
                        && r.width() == size.width()
                        && r.height() == size.height()
                });
                if full {
                    *self.full_redraws.entry(*surface).or_insert(0) += 1;
                }
            }
        }

        self.surfaces_order = platform
            .manager()
            .stacking_order()
            .into_iter()
            .filter_map(|id| platform.manager().surface(id))
            .map(|s| {
                format!(
                    "{}:{}:{},{},{}x{}",
                    s.id.get(),
                    role_tag(s.role),
                    s.bounds.x(),
                    s.bounds.y(),
                    s.bounds.width(),
                    s.bounds.height()
                )
            })
            .collect();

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
        out.push(format!("stack {}", self.surfaces_order.join(" ")));
        let rt = self.shell.runtime();
        let mut focus_parts = Vec::new();
        let mut layouts = Vec::new();
        for &id in &self.all_seen_surfaces {
            let holds = rt.focus(id).is_some_and(|(_, h)| h);
            let entered = rt.focus(id).is_some();
            let rg = rt.region_gen(id).get();
            let w = rt.focus_manager(id).and_then(|m| m.focused());
            focus_parts.push(format!(
                "{}:e{}:h{}:rg{}:{}",
                id.get(),
                u8::from(entered),
                u8::from(holds),
                rg,
                self.widget_key_label(id, w)
            ));
            if rt.layout(id).is_some() {
                layouts.push(id.get().to_string());
            }
        }
        out.push(format!("focus {}", focus_parts.join(" ")));
        out.push(format!("layouts {}", layouts.join(",")));

        let counts = rt.counts();
        out.push(format!(
            "dropped epoch={} gen={} region-gen={} no-focus={}",
            counts.dropped_epoch,
            counts.dropped_generation,
            counts.dropped_region_generation,
            counts.dropped_no_focus
        ));

        let inputs: Vec<String> = self
            .shell
            .app()
            .inputs
            .iter()
            .map(|(k, c)| format!("k{k}:{c}"))
            .collect();
        out.push(format!(
            "app inputs=[{}] dismiss={} cancel={}",
            inputs.join(","),
            self.shell.app().dismiss_count,
            self.shell.app().cancel_count
        ));

        let a11y: Vec<String> = self
            .a11y_full
            .iter()
            .map(|(s, c)| format!("{}:{c}", s.get()))
            .collect();
        out.push(format!("a11y-full {}", a11y.join(" ")));

        let redraws: Vec<String> = self
            .full_redraws
            .iter()
            .map(|(s, c)| format!("{}:{c}", s.get()))
            .collect();
        out.push(format!("full-redraws {}", redraws.join(" ")));

        out.extend(self.observed.iter().cloned());
    }

    fn display(&self, surface: SurfaceId, out: &mut String) {
        if let Some(text) = self.displays.get(&surface) {
            out.push_str(text);
        }
    }
}

fn run_vm_script(path: &str) -> (Record, VmDriver, VmBackend) {
    let script = Script::read(Path::new(path)).unwrap();
    let mut backend = VmBackend::new();
    let mut driver = VmDriver::new();
    let record = script.run(&mut backend, &mut driver).unwrap();
    (record, driver, backend)
}

fn verify_script_matches_expected(
    script_path: &str,
    expected_path: &str,
) -> (Record, VmDriver, VmBackend) {
    let (first, driver, backend) = run_vm_script(script_path);
    let (second, _, _) = run_vm_script(script_path);
    assert_eq!(first.checkpoints(), second.checkpoints());
    assert_eq!(first.text().as_bytes(), second.text().as_bytes());

    let expected = fs::read_to_string(expected_path).unwrap_or_else(|err| {
        panic!(
            "missing expected transcript {expected_path} ({err}); regenerate with:\n\
             cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-headless --features test-hooks --test focus_nav_vm -- --ignored write_expected"
        )
    });
    assert_eq!(
        first.text().as_bytes(),
        expected.as_bytes(),
        "VM script transcript for {script_path} differs from {expected_path}"
    );
    (first, driver, backend)
}

#[test]
#[ignore = "regenerates committed headless VM script expected transcripts"]
fn write_expected() {
    for (script_path, expected_path) in ALL_SCRIPTS {
        let (first, _, _) = run_vm_script(script_path);
        let (second, _, _) = run_vm_script(script_path);
        assert_eq!(first.text().as_bytes(), second.text().as_bytes());
        fs::write(expected_path, first.text().as_bytes()).unwrap();
    }
}

#[test]
fn vm_popup_open_position_dismiss() {
    let (record, driver, _) = verify_script_matches_expected(SCRIPT_POPUP, EXPECTED_POPUP);
    let cp = record.checkpoints();
    assert_eq!(cp.len(), 4);

    // Checkpoint 1: Main moved focus from k1 -> k2.
    assert!(cp[0].contains("focus 1:e1:h1:rg1:k2\n"));
    // Checkpoint 2: Popup clamped inside 128x96 output (anchor near bottom-right flips above & clamps x=96, y=56),
    // stale Main key dropped as no-focus=1, Popup navigated k3 -> k4.
    assert!(cp[1].contains("stack 1:main:0,0,128x96 2:popup:96,56,32x24\n"));
    assert!(cp[1].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=1\n"));
    assert!(cp[1].contains("2:e1:h1:rg0:k4\n"));
    // Checkpoint 3: DISMISS_OVERLAY fired, Popup closed, stale Popup key dropped (no-focus=2),
    // layout(2) removed, focus returned to Main's saved k2 with RegionGen advanced (1 -> 2).
    assert!(cp[2].contains("dismiss=1 cancel=0\n"));
    assert!(cp[2].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=2\n"));
    assert!(cp[2].contains("layouts 1\n"));
    assert!(cp[2].contains("1:e1:h1:rg2:k2 2:e0:h0:rg0:none\n"));
    // Checkpoint 4: Main receives 'c' on restored k2.
    assert!(cp[3].contains("inputs=[k2:c] dismiss=1 cancel=0\n"));
    assert!(driver.shell.runtime().layout(SurfaceId::new(2)).is_none());
}

#[test]
fn vm_nested_popup_cascade_close() {
    let (record, driver, _) =
        verify_script_matches_expected(SCRIPT_NESTED_POPUP, EXPECTED_NESTED_POPUP);
    let cp = record.checkpoints();
    assert_eq!(cp.len(), 4);

    // Checkpoint 2: Main -> Popup A (2) -> Popup B (3) all live and stacked in order.
    assert!(cp[1].contains("stack 1:main:0,0,128x96 2:popup:16,20,32x24 3:popup:24,36,32x24\n"));
    assert!(cp[1].contains("3:e1:h1:rg0:k3\n"));
    // Checkpoint 3: Closing parent Popup A (2) cascaded deepest-first to Popup B (3) then A (2);
    // stale keys to both A and B dropped (no-focus=2), both removed from layouts, focus returned to Main
    // (3 -> 2 advanced 2's RegionGen to 1, then 2 -> 1 advanced Main's RegionGen to 1).
    assert!(cp[2].contains("closed 3\nclosed 2\n"));
    assert!(cp[2].contains("stack 1:main:0,0,128x96\n"));
    assert!(cp[2].contains("layouts 1\n"));
    assert!(cp[2].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=2\n"));
    assert!(cp[2].contains("1:e1:h1:rg1:k1 2:e0:h0:rg1:none 3:e0:h0:rg0:none\n"));
    // Checkpoint 4: Surviving Main accepts 'c' cleanly.
    assert!(cp[3].contains("inputs=[k1:c]"));
    assert!(driver.shell.runtime().layout(SurfaceId::new(2)).is_none());
    assert!(driver.shell.runtime().layout(SurfaceId::new(3)).is_none());
}

#[test]
fn vm_modal_dialog_trap_and_return() {
    let (record, driver, _) =
        verify_script_matches_expected(SCRIPT_MODAL_DIALOG, EXPECTED_MODAL_DIALOG);
    let cp = record.checkpoints();
    assert_eq!(cp.len(), 4);

    // Checkpoint 1: Main saved focus on k2.
    assert!(cp[0].contains("focus 1:e1:h1:rg1:k2\n"));
    // Checkpoint 2: Modal Dialog centered at (40, 32, 48x32); Main key 'a' dropped (no-focus=1, 0 inputs);
    // Tab wrapped k5 -> k6 -> k5 and spatial Right moved k5 -> k6 inside Dialog.
    assert!(cp[1].contains("stack 1:main:0,0,128x96 2:dialog-modal:40,32,48x32\n"));
    assert!(cp[1].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=1\n"));
    assert!(cp[1].contains("2:e1:h1:rg0:k6\n"));
    assert!(cp[1].contains("inputs=[] dismiss=0 cancel=0\n"));
    // Checkpoint 3: Cancel handled by Dialog, Dialog closed, stale tail key dropped (no-focus=2),
    // focus returned to Main's saved k2 with RegionGen advanced (1 -> 2).
    assert!(cp[2].contains("inputs=[] dismiss=0 cancel=1\n"));
    assert!(cp[2].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=2\n"));
    assert!(cp[2].contains("1:e1:h1:rg2:k2 2:e0:h0:rg0:none\n"));
    // Checkpoint 4: Main receives 'c' on saved k2.
    assert!(cp[3].contains("inputs=[k2:c] dismiss=0 cancel=1\n"));
    assert!(driver.shell.runtime().layout(SurfaceId::new(2)).is_none());
}

#[test]
fn vm_overlay_open_reposition_close() {
    let (record, driver, _) = verify_script_matches_expected(SCRIPT_OVERLAY, EXPECTED_OVERLAY);
    let cp = record.checkpoints();
    assert_eq!(cp.len(), 5);

    // Checkpoint 2: Overlay stacked above Main at full 128x20.
    assert!(cp[1].contains("stack 1:main:0,0,128x96 2:overlay:0,0,128x20\n"));
    // Checkpoint 3: CapsChanged shrinks output to 96x64 -> Overlay deterministically re-clamps to 96x20.
    assert!(cp[2].contains("stack 1:main:0,0,96x64 2:overlay:0,0,96x20\n"));
    // Checkpoint 4: Parentless Overlay closed, stale key dropped (no-focus=1), Overlay cleared.
    assert!(cp[3].contains("stack 1:main:0,0,96x64\n"));
    assert!(cp[3].contains("layouts 1\n"));
    assert!(cp[3].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=1\n"));
    assert!(cp[3].contains("1:e1:h0:rg0:k1 2:e0:h0:rg0:none\n"));
    // Checkpoint 5: Compositor restores focus to Main (stamp=1/3) and Main receives 'b' cleanly.
    assert!(cp[4].contains("1:e1:h1:rg0:k1 2:e0:h0:rg0:none\n"));
    assert!(cp[4].contains("inputs=[k1:b]"));
    assert!(driver.shell.runtime().layout(SurfaceId::new(2)).is_none());
}

#[test]
fn vm_surface_closed_focus_and_redraw_cleanup() {
    let (record, driver, _) =
        verify_script_matches_expected(SCRIPT_CLOSED_CLEANUP, EXPECTED_CLOSED_CLEANUP);
    let cp = record.checkpoints();
    assert_eq!(cp.len(), 3);

    // Checkpoint 1: Main (1), Popup (2), Dialog (3) all laid out, drawn, and pushed to a11y.
    assert!(cp[0].contains("layouts 1,2,3\n"));
    assert!(cp[0].contains("a11y-full 1:1 2:1 3:1\n"));
    assert!(cp[0].contains("full-redraws 1:2 2:1 3:1\n"));
    // Checkpoint 2: SurfaceClosed(2) clears FocusTable (key drops no-focus=1), removes layout(2),
    // and returns focus to Main (1) advancing its RegionGen (0 -> 1).
    assert!(cp[1].contains("layouts 1,3\n"));
    assert!(cp[1].contains("dropped epoch=0 gen=0 region-gen=0 no-focus=1\n"));
    assert!(cp[1].contains("focus 1:e1:h1:rg1:k1 2:e0:h0:rg0:none 3:e0:h0:rg0:k5\n"));
    // Checkpoint 3: Initial frame baseline for replacement auxiliary surface (4)
    // (full redraw + full a11y TreeUpdate); direct `drawn`/`pushed` distinction
    // on same-ID reconfigure is asserted directly below. Main accepts 'b'.
    assert!(cp[2].contains("layouts 1,3,4\n"));
    assert!(cp[2].contains("a11y-full 1:1 2:1 3:1 4:1\n"));
    assert!(cp[2].contains("full-redraws 1:4 2:1 3:3 4:2\n"));
    assert!(cp[2].contains("inputs=[k1:b]"));
    assert!(driver.shell.runtime().layout(SurfaceId::new(2)).is_none());

    // Direct re-configure check on the same surface ID after SurfaceClosed (before destroy):
    // proves Runtime::forget_surface cleared both `drawn` (forces full-surface damage redraw)
    // and `pushed` (forces a second full TreeUpdate with `tree.is_some()`).
    let mut backend = VmBackend::new();
    let mut shell = Shell::new(VmApp::default(), NoJobs);
    let main_id = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(64, 48).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let popup_id = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent: main_id,
                anchor: DamageRect::new(4, 4, 16, 8).unwrap(),
            },
            size: PixelSize::new(32, 24).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    shell.register_surface_parent(popup_id, main_id);
    backend
        .inject(PlatformEvent::FocusIn {
            surface: main_id,
            stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(1)),
        })
        .unwrap();
    backend
        .inject(PlatformEvent::FocusIn {
            surface: popup_id,
            stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(2)),
        })
        .unwrap();
    let first_round = shell.run_round(&mut backend, Some(MonoTime::ZERO)).unwrap();
    assert!(shell.runtime().layout(popup_id).is_some());
    assert_eq!(backend.a11y_full_counts().get(&popup_id).copied(), Some(1));
    assert!(
        first_round
            .output
            .frames
            .iter()
            .any(|(s, _, _)| *s == popup_id)
    );

    // Close popup: layout(popup_id) becomes None and focus returns to main_id.
    backend
        .inject(PlatformEvent::SurfaceClosed { surface: popup_id })
        .unwrap();
    shell.run_round(&mut backend, Some(MonoTime::ZERO)).unwrap();
    assert!(shell.runtime().layout(popup_id).is_none());
    assert_eq!(shell.runtime().focus(popup_id), None);
    assert!(shell.runtime().focus(main_id).is_some_and(|(_, h)| h));

    // Re-configure the same surface ID without mutating app state: because
    // `drawn` and `pushed` were cleared on SurfaceClosed, Runtime MUST emit a
    // full-surface redraw and a second full a11y TreeUpdate (`tree.is_some()`).
    backend
        .inject(PlatformEvent::Configure {
            surface: popup_id,
            size: PixelSize::new(32, 24).unwrap(),
        })
        .unwrap();
    let reconfig = shell.run_round(&mut backend, Some(MonoTime::ZERO)).unwrap();
    let frame = reconfig
        .output
        .frames
        .iter()
        .find(|(s, _, _)| *s == popup_id)
        .expect("reconfigured surface must emit a full redraw frame");
    assert!(
        frame
            .2
            .rects()
            .iter()
            .any(|r| r.x() == 0 && r.y() == 0 && r.width() == 32 && r.height() == 24)
    );
    assert_eq!(backend.a11y_full_counts().get(&popup_id).copied(), Some(2));
}

#[test]
fn app_dialog_never_stacks_above_system_overlay() {
    let output = PixelSize::new(OUTPUT_W, OUTPUT_H).unwrap();
    let mut backend = make_headless(OUTPUT_W, OUTPUT_H);
    let mut manager = SurfaceManager::new(output);
    let mut runtime = Runtime::<VmApp>::new();

    let main = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: output,
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    manager
        .track_created(
            main,
            SurfaceRequest {
                role: SurfaceRole::Main,
                size: output,
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();

    // Positive case 1: Overlay opened BEFORE Dialog still stacks strictly above Dialog.
    let overlay = manager
        .open_overlay(
            &mut backend,
            (0, 0),
            PixelSize::new(128, 20).unwrap(),
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    let dialog_after_overlay = manager
        .open_dialog(
            &mut backend,
            &mut runtime,
            Some(main),
            true,
            PixelSize::new(48, 32).unwrap(),
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    assert_eq!(manager.is_above(overlay, dialog_after_overlay), Some(true));
    assert_eq!(manager.is_above(dialog_after_overlay, overlay), Some(false));
    assert_eq!(manager.stacking_order().last().copied(), Some(overlay));

    // Positive case 2: Another Dialog opened even later still cannot stack above Overlay.
    let second_dialog = manager
        .open_dialog(
            &mut backend,
            &mut runtime,
            None,
            false,
            PixelSize::new(40, 24).unwrap(),
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    assert_eq!(manager.is_above(overlay, second_dialog), Some(true));
    assert_eq!(manager.is_above(second_dialog, overlay), Some(false));
    assert_eq!(manager.stacking_order().last().copied(), Some(overlay));

    // Negative case 1: Refuses opening a Dialog directly parented to an Overlay
    // in both SurfaceManager and HeadlessBackend.
    assert_eq!(
        manager.open_dialog(
            &mut backend,
            &mut runtime,
            Some(overlay),
            true,
            PixelSize::new(32, 24).unwrap(),
            PixelFormat::Rgba8Premul,
        ),
        Err(SurfaceError::DialogUnderOverlay)
    );
    assert_eq!(
        backend.create_surface(SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(overlay),
                modal: true,
            },
            size: PixelSize::new(32, 24).unwrap(),
            format: PixelFormat::Rgba8Premul,
        }),
        Err(PlatformError::InvalidArgument)
    );

    // Negative case 2: Refuses opening a Dialog parented to a Popup descendant of
    // an Overlay in both SurfaceManager and HeadlessBackend.
    let overlay_popup = manager
        .open_popup(
            &mut backend,
            &mut runtime,
            overlay,
            DamageRect::new(4, 4, 12, 8).unwrap(),
            PixelSize::new(24, 16).unwrap(),
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    assert_eq!(
        manager.open_dialog(
            &mut backend,
            &mut runtime,
            Some(overlay_popup),
            false,
            PixelSize::new(32, 24).unwrap(),
            PixelFormat::Rgba8Premul,
        ),
        Err(SurfaceError::DialogUnderOverlay)
    );
    assert_eq!(
        backend.create_surface(SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(overlay_popup),
                modal: false,
            },
            size: PixelSize::new(32, 24).unwrap(),
            format: PixelFormat::Rgba8Premul,
        }),
        Err(PlatformError::InvalidArgument)
    );
}

#[test]
fn destroy_surface_drives_runtime_cleanup_atomically_and_never_returns_focus_to_destroyed_parent() {
    let output = PixelSize::new(OUTPUT_W, OUTPUT_H).unwrap();
    let mut backend = make_headless(OUTPUT_W, OUTPUT_H);
    let mut manager = SurfaceManager::new(output);
    let mut runtime = Runtime::<VmApp>::new();
    let mut app = VmApp::default();

    let main = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: output,
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    manager
        .track_created(
            main,
            SurfaceRequest {
                role: SurfaceRole::Main,
                size: output,
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
    let parent_popup = manager
        .open_popup(
            &mut backend,
            &mut runtime,
            main,
            DamageRect::new(4, 4, 16, 8).unwrap(),
            PixelSize::new(32, 24).unwrap(),
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    // Create an untracked child surface parented to `parent_popup` in Runtime
    // to verify that destroying `parent_popup` via `SurfaceManager::destroy_surface`
    // clears `parent_popup` from Runtime so a subsequent child `SurfaceClosed`
    // never restores focus to the destroyed parent.
    let child_popup = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent: parent_popup,
                anchor: DamageRect::new(2, 2, 8, 8).unwrap(),
            },
            size: PixelSize::new(24, 16).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    runtime.register_surface_parent(child_popup, parent_popup);

    // Enter focus on main -> parent_popup -> child_popup.
    let mut init = kosmo_ui::Input::new(MonoTime::from_nanos(1));
    init.events.push(kosmo_ui::Event::FocusIn {
        surface: main,
        stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(1)),
    });
    init.events.push(kosmo_ui::Event::FocusIn {
        surface: parent_popup,
        stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(2)),
    });
    init.events.push(kosmo_ui::Event::FocusIn {
        surface: child_popup,
        stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(3)),
    });
    runtime.round(&mut app, init).finish(&app);
    assert!(runtime.focus(child_popup).is_some_and(|(_, h)| h));

    // Platform failure during destroy leaves SurfaceManager and Runtime intact.
    backend
        .inject_fault(FaultPort::DestroySurface, PlatformError::Backend)
        .unwrap();
    assert_eq!(
        manager.destroy_surface(&mut backend, &mut runtime, parent_popup),
        Err(SurfaceError::Platform(PlatformError::Backend))
    );
    assert!(manager.contains(parent_popup));
    assert!(runtime.focus(parent_popup).is_some());

    // Succeeding destroy removes `parent_popup` from manager and closes it in Runtime
    // (reparenting `child_popup` to surviving `main`).
    let destroyed = manager
        .destroy_surface(&mut backend, &mut runtime, parent_popup)
        .unwrap();
    assert_eq!(destroyed, vec![parent_popup]);
    assert!(!manager.contains(parent_popup));
    assert_eq!(runtime.focus(parent_popup), None);

    // Closing `child_popup` now MUST NOT return focus to destroyed `parent_popup`;
    // it falls through to surviving ancestor `main`.
    let mut close_child = kosmo_ui::Input::new(MonoTime::from_nanos(2));
    close_child.events.push(kosmo_ui::Event::SurfaceClosed {
        surface: child_popup,
    });
    runtime.round(&mut app, close_child).finish(&app);
    assert_eq!(runtime.focus(parent_popup), None);
    assert_eq!(runtime.focus(child_popup), None);
    assert!(runtime.focus(main).is_some_and(|(_, h)| h));
}

#[test]
fn destroy_focused_popup_matches_surface_closed_focus_notifications_record_and_region_gen() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct TrackControl;
    #[derive(Default)]
    struct TrackApp {
        focus_log: Vec<bool>,
    }
    impl Control<TrackApp> for TrackControl {
        type State = Vec<bool>;
        fn kind(&self) -> Kind {
            Kind::new("track")
        }
        fn focus(&self, holds: bool, cx: &mut Context<'_, TrackApp, Vec<bool>>) {
            cx.state_mut().push(holds);
            cx.message(holds);
        }
        fn draw(&self, _: &mut DrawContext<'_, Vec<bool>>) {}
    }
    impl App for TrackApp {
        type Message = bool;
        type Control = TrackControl;
        type Port = NoJobs;
        fn update(&mut self, message: kosmo_ui::Message<Self>, _: &mut Out<Self>) {
            if let kosmo_ui::Message::Own(holds) = message {
                self.focus_log.push(holds);
            }
        }
        fn view(&self) -> View<TrackControl> {
            View::new(Key::new(0), TrackControl).region().focused()
        }
        fn command(&self, _: &kosmo_ui::Command) -> Option<bool> {
            None
        }
    }

    let output = PixelSize::new(OUTPUT_W, OUTPUT_H).unwrap();
    let run_case = |via_destroy: bool| -> (Vec<bool>, Vec<String>, kosmo_ui::RegionGen) {
        let mut backend = make_headless(OUTPUT_W, OUTPUT_H);
        let mut manager = SurfaceManager::new(output);
        let mut runtime = Runtime::<TrackApp>::new();
        let mut app = TrackApp::default();

        // Build tree so the region root exists before focus notifications.
        runtime
            .round(&mut app, kosmo_ui::Input::new(MonoTime::ZERO))
            .finish(&app);

        let main = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: output,
                format: PixelFormat::Rgba8Premul,
            })
            .unwrap();
        manager
            .track_created(
                main,
                SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: output,
                    format: PixelFormat::Rgba8Premul,
                },
                None,
            )
            .unwrap();
        let popup = manager
            .open_popup(
                &mut backend,
                &mut runtime,
                main,
                DamageRect::new(4, 4, 16, 8).unwrap(),
                PixelSize::new(32, 24).unwrap(),
                PixelFormat::Rgba8Premul,
            )
            .unwrap();

        let mut focus_in = kosmo_ui::Input::new(MonoTime::from_nanos(1));
        focus_in.events.push(kosmo_ui::Event::FocusIn {
            surface: main,
            stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(1)),
        });
        focus_in.events.push(kosmo_ui::Event::FocusIn {
            surface: popup,
            stamp: Stamp::new(kosmo_types::Epoch::new(1), kosmo_types::FocusGen::new(2)),
        });
        runtime.round(&mut app, focus_in).finish(&app);
        app.focus_log.clear();

        let out = if via_destroy {
            manager
                .destroy_surface(&mut backend, &mut runtime, popup)
                .unwrap();
            assert_eq!(runtime.focus(popup), None);
            assert!(runtime.focus(main).is_some_and(|(_, h)| h));
            runtime
                .round(&mut app, kosmo_ui::Input::new(MonoTime::from_nanos(2)))
                .finish(&app)
        } else {
            let mut close = kosmo_ui::Input::new(MonoTime::from_nanos(2));
            close
                .events
                .push(kosmo_ui::Event::SurfaceClosed { surface: popup });
            runtime.round(&mut app, close).finish(&app)
        };
        (
            app.focus_log,
            out.record.lines().to_vec(),
            runtime.region_gen(main),
        )
    };

    let (destroy_focus, destroy_record, destroy_rg) = run_case(true);
    let (event_focus, event_record, event_rg) = run_case(false);

    // Both paths deliver Control::focus(false) for closed popup and Control::focus(true)
    // for restored parent, advance parent RegionGen identically, and emit matching
    // surface-closed / region-focus / focus-returned record lines.
    assert_eq!(destroy_focus, vec![false, true]);
    assert_eq!(destroy_focus, event_focus);
    assert_eq!(destroy_rg, event_rg);
    assert_eq!(destroy_rg.get(), 1);
    assert!(
        destroy_record
            .iter()
            .any(|l| l == "surface-closed surface 2")
    );
    assert!(
        destroy_record
            .iter()
            .any(|l| l == "focus-returned surface 1 region-gen 1")
    );
    assert_eq!(destroy_record, event_record);
}
