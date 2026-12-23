//! Integration tests for [`TextInput`]: AccessKit `Role::TextInput` + synthetic
//! `Role::TextRun` child and `text_selection`, `TimerTable` + `FrameClock`
//! caret blink (1 frame per 500 ms focused, 0 frames after `FocusOut`),
//! injected segmenter and shaper seams, and local undo scoping.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]

mod support;

use std::collections::{BTreeMap, VecDeque};

use kosmo_controls::{CARET_BLINK_PERIOD_NS, TextEdit, TextInput};
use kosmo_platform::accesskit::{NodeId, Role, TreeUpdate};
use kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, FrameHint, PixelBufferMut, PixelSize, Platform, PlatformCaps, PlatformError,
    PlatformEvent, PresentationOutcome, Presenter, ResourceId, ResourceProvider, SurfaceId,
    SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
use kosmo_types::{
    BufferDesc, DamageRect, Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
    MonoTime, PixelFormat,
};
use kosmo_ui::{
    App, DEVICE_KEY_MAP, GraphemeSegmenter, HOST_KEY_MAP, JobPort, Key, Line, Message, Out,
    Paragraph, Shell, Stamp, TOKENS, TextError, TextModel, TextSelection, TextShaper, TextStyle,
    View, resolve, text_run_node_id,
};

use support::{
    MATH_BYTES, MONO_BYTES, Piece, Ran, SANS_BYTES, SURFACE, font_set, text_input_caret_scene,
    text_input_selection_scene,
};

const FRAME_INTERVAL_NS: u64 = 16_666_667;
const CTRL_MOD: ModSet = ModSet::from_bits(0x01);
const ALT_MOD: ModSet = ModSet::from_bits(0x04);

// ---------------------------------------------------------------------------
// AccessKit TextInput + synthetic TextRun child
// ---------------------------------------------------------------------------

#[test]
fn text_input_accesskit_exposes_text_run_child_and_grapheme_selection() {
    let mut fonts = font_set().unwrap();

    // Scene 1: "x^2+1" with caret after '^' (byte offset 2 -> grapheme index 2).
    let (ran, output) = Ran::first(text_input_caret_scene(), 180, 48, Vec::new(), &mut fonts)
        .expect("caret scene runs");
    let widget = ran.control(&[]).unwrap();
    let expected_run_id = text_run_node_id(widget);
    let (_, tree) = output
        .accessibility
        .into_iter()
        .find(|(s, _)| *s == SURFACE)
        .expect("accessibility update emitted");
    assert_eq!(tree.focus, NodeId(widget.to_bits()));

    let nodes: BTreeMap<NodeId, &kosmo_platform::accesskit::Node> =
        tree.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let input_node = nodes.get(&NodeId(widget.to_bits())).unwrap();
    assert_eq!(input_node.role(), Role::TextInput);
    assert_eq!(input_node.value(), Some("x^2+1"));
    assert_eq!(input_node.label(), Some("Type a command..."));
    assert!(input_node.children().contains(&expected_run_id));
    let sel = input_node.text_selection().expect("text_selection present");
    assert_eq!(sel.anchor.node, expected_run_id);
    assert_eq!(sel.focus.node, expected_run_id);
    assert_eq!(
        (sel.anchor.character_index, sel.focus.character_index),
        (2, 2)
    );

    let run_node = nodes.get(&expected_run_id).expect("TextRun child present");
    assert_eq!(run_node.role(), Role::TextRun);
    assert_eq!(run_node.value(), Some("x^2+1"));
    assert_eq!(run_node.character_lengths(), &[1, 1, 1, 1, 1]);

    // Scene 2: "a+e\u{0301}+\u{1F600}" with selection bytes 2..10 -> graphemes 2..5.
    let (ran2, output2) = Ran::first(
        text_input_selection_scene(),
        200,
        48,
        Vec::new(),
        &mut fonts,
    )
    .expect("selection scene runs");
    let widget2 = ran2.control(&[]).unwrap();
    let expected_run_id2 = text_run_node_id(widget2);
    let (_, tree2) = output2
        .accessibility
        .into_iter()
        .find(|(s, _)| *s == SURFACE)
        .expect("accessibility update emitted");
    assert_eq!(tree2.focus, NodeId(widget2.to_bits()));

    let nodes2: BTreeMap<NodeId, &kosmo_platform::accesskit::Node> =
        tree2.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let input_node2 = nodes2.get(&NodeId(widget2.to_bits())).unwrap();
    assert_eq!(input_node2.role(), Role::TextInput);
    assert_eq!(input_node2.value(), Some("a+e\u{0301}+\u{1F600}"));
    let sel2 = input_node2
        .text_selection()
        .expect("selection text_selection present");
    assert_eq!(sel2.anchor.node, expected_run_id2);
    assert_eq!(sel2.focus.node, expected_run_id2);
    assert_eq!(
        (sel2.anchor.character_index, sel2.focus.character_index),
        (2, 5)
    );

    let run_node2 = nodes2
        .get(&expected_run_id2)
        .expect("TextRun child present");
    assert_eq!(run_node2.role(), Role::TextRun);
    assert_eq!(run_node2.value(), Some("a+e\u{0301}+\u{1F600}"));
    // Byte lengths: 'a' (1), '+' (1), "e\u{0301}" (3), '+' (1), "\u{1F600}" (4).
    assert_eq!(run_node2.character_lengths(), &[1, 1, 3, 1, 4]);
}

// ---------------------------------------------------------------------------
// Caret blink via TimerTable + FrameClock under injected fake clock
// ---------------------------------------------------------------------------

#[derive(Default)]
struct NoJobs;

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

struct BlinkApp {
    focused: bool,
}

impl App for BlinkApp {
    type Message = ();
    type Control = Piece;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Piece> {
        View::new(
            Key::new(1),
            Piece::TextInput(
                TextInput::new("Query", "x+1")
                    .caret(1)
                    .focused(self.focused),
            ),
        )
        .region()
        .focused()
    }
}

struct FakePlatform {
    clock: MonoTime,
    events: VecDeque<PlatformEvent>,
    resources: BTreeMap<ResourceId, Vec<u8>>,
    desc: BufferDesc,
    buffer: Vec<u8>,
    commit_seq: u64,
    frame_requests: u64,
    presented_frames: Vec<Vec<u8>>,
}

impl FakePlatform {
    fn new(width: u32, height: u32) -> Self {
        let format = PixelFormat::Rgba8Premul;
        let desc =
            BufferDesc::new(width, height, width * format.bytes_per_pixel(), format).unwrap();
        let resources = BTreeMap::from([
            (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
            (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
            (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
        ]);
        Self {
            clock: MonoTime::ZERO,
            events: VecDeque::new(),
            resources,
            desc,
            buffer: vec![0; desc.byte_len() as usize],
            commit_seq: 0,
            frame_requests: 0,
            presented_frames: Vec::new(),
        }
    }

    fn push(&mut self, event: PlatformEvent) {
        self.events.push_back(event);
    }

    fn advance(&mut self, delta_ns: u64) {
        self.clock = self.clock.saturating_add_nanos(delta_ns);
    }

    fn present_count(&self) -> usize {
        self.presented_frames.len()
    }
}

impl Clock for FakePlatform {
    fn now(&self) -> MonoTime {
        self.clock
    }
}

impl EventSource for FakePlatform {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        if !self.events.is_empty() {
            out.extend(self.events.drain(..));
            return Ok(WaitEnd::Events);
        }
        if deadline.is_some_and(|d| d <= self.clock) {
            Ok(WaitEnd::Deadline)
        } else {
            Ok(WaitEnd::Idle)
        }
    }
}

impl SurfacePort for FakePlatform {
    fn create_surface(&mut self, _: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        Ok(SURFACE)
    }

    fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl Presenter for FakePlatform {
    fn buffer(&mut self, _: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        Ok(PixelBufferMut {
            desc: self.desc,
            bytes: &mut self.buffer,
        })
    }

    fn present(&mut self, surface: SurfaceId, _: &[DamageRect]) -> Result<(), PlatformError> {
        self.commit_seq = self.commit_seq.saturating_add(1);
        self.presented_frames.push(self.buffer.clone());
        self.events.push_back(PlatformEvent::Released { surface });
        self.events.push_back(PlatformEvent::PresentationFeedback {
            surface,
            commit_seq: self.commit_seq,
            outcome: PresentationOutcome::Presented { time: self.clock },
        });
        Ok(())
    }

    fn request_frame(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
        self.frame_requests = self.frame_requests.saturating_add(1);
        let hint = FrameHint {
            target_time: self.clock.saturating_add_nanos(FRAME_INTERVAL_NS),
            interval_ns: FRAME_INTERVAL_NS,
        };
        self.events
            .push_back(PlatformEvent::Frame { surface, hint });
        Ok(())
    }
}

impl AccessibilitySink for FakePlatform {
    fn update(&mut self, _: SurfaceId, _: TreeUpdate) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl ResourceProvider for FakePlatform {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.resources
            .get(&id)
            .map(Vec::as_slice)
            .ok_or(PlatformError::NotFound)
    }
}

impl Capabilities for FakePlatform {
    fn caps(&self) -> PlatformCaps {
        let size = PixelSize::new(self.desc.width(), self.desc.height()).unwrap();
        PlatformCaps::new(vec![self.desc.format()], size)
    }
}

impl ClipboardPort for FakePlatform {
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

impl Platform for FakePlatform {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[test]
fn caret_blink_produces_one_frame_per_period_focused_and_zero_after_focus_out() {
    let mut platform = FakePlatform::new(180, 48);
    let mut shell = Shell::new(BlinkApp { focused: true }, NoJobs);

    // Initial Configure round builds the tree and configures the surface.
    platform.push(PlatformEvent::Configure {
        surface: SURFACE,
        size: PixelSize::new(180, 48).unwrap(),
    });
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();

    // FocusIn arms one blink timer at now + 500 ms.
    let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));
    platform.push(PlatformEvent::FocusIn {
        surface: SURFACE,
        stamp: stamp1,
    });
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();
    // Settle Released/PresentationFeedback from FocusIn frame.
    shell
        .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
        .unwrap();

    assert_eq!(
        shell.next_deadline(),
        Some(MonoTime::from_nanos(CARET_BLINK_PERIOD_NS))
    );
    assert!(shell.frame_clock().is_idle());

    // Focused idle over 10 blink periods: exact 1 frame per period, 0 frames between fires.
    let before_frames = platform.present_count();
    let before_reqs = platform.frame_requests;
    let mut prev_pixels = platform.presented_frames.last().unwrap().clone();

    for period in 0..10u64 {
        // Half-period check: 0 frames between fires.
        platform.advance(CARET_BLINK_PERIOD_NS / 2);
        let mid_before = platform.present_count();
        let mid_end = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert!(mid_end.output.frames.is_empty());
        assert_eq!(
            platform.present_count(),
            mid_before,
            "unexpected frame at mid-period {period}"
        );
        assert!(shell.frame_clock().is_idle());

        // Reach exact blink deadline: timer fires -> request_frame -> FrameClock pulse.
        platform.advance(CARET_BLINK_PERIOD_NS / 2);
        let fire_before = platform.present_count();
        shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(
            platform.present_count(),
            fire_before,
            "paced blink tick should wait for frame hint"
        );

        // Next round consumes the single Frame hint -> draws exactly 1 frame, then idle.
        shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(
            platform.present_count(),
            fire_before + 1,
            "period {period} must present exactly 1 frame"
        );
        let curr_pixels = platform.presented_frames.last().unwrap();
        assert_ne!(
            curr_pixels, &prev_pixels,
            "caret visibility must toggle pixels on period {period}"
        );
        prev_pixels = curr_pixels.clone();
        assert!(shell.frame_clock().is_idle());

        // Drain Released without extra frames.
        shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(platform.present_count(), fire_before + 1);
    }

    assert_eq!(platform.present_count() - before_frames, 10);
    assert_eq!(platform.frame_requests - before_reqs, 10);

    #[cfg(feature = "call-probes")]
    {
        let probes = kosmo_testkit::probes::recorded();
        for probe in [
            "kosmo-controls::text_input",
            "kosmo-ui::timer_fire",
            "kosmo-ui::request_frame",
        ] {
            assert!(
                probes.contains(&probe),
                "expected {probe} probe, got {probes:?}"
            );
        }
    }

    // FocusOut quiescence: start a fresh focused session, run 3 blink periods,
    // and deliver FocusOut at period 3 while 1 blink timer is queued.
    let mut platform2 = FakePlatform::new(180, 48);
    let mut shell2 = Shell::new(BlinkApp { focused: true }, NoJobs);
    platform2.push(PlatformEvent::Configure {
        surface: SURFACE,
        size: PixelSize::new(180, 48).unwrap(),
    });
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();
    platform2.push(PlatformEvent::FocusIn {
        surface: SURFACE,
        stamp: stamp1,
    });
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();

    for _ in 0..3 {
        platform2.advance(CARET_BLINK_PERIOD_NS);
        shell2
            .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
            .unwrap();
        shell2
            .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
            .unwrap();
        shell2
            .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
            .unwrap();
    }

    platform2.push(PlatformEvent::FocusOut {
        surface: SURFACE,
        stamp: stamp1,
    });
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();
    let widget = shell2.runtime().tree().root().unwrap();
    assert!(
        shell2
            .runtime()
            .tree()
            .state(widget)
            .unwrap()
            .caret_hidden()
    );
    // Drain Released from FocusOut repaint.
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();

    // 10 subsequent periods: stale timer expires cleanly on period 1 with 0 frames,
    // no re-registration, Shell::next_deadline() == None, FrameClock idle.
    let after_focus_out_frames = platform2.present_count();
    let after_focus_out_reqs = platform2.frame_requests;
    for p in 0..10 {
        platform2.advance(CARET_BLINK_PERIOD_NS);
        let end = shell2
            .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
            .unwrap();
        assert!(end.output.frames.is_empty());
        assert_eq!(
            platform2.present_count(),
            after_focus_out_frames,
            "unexpected frame after FocusOut at period {p}"
        );
        assert_eq!(platform2.frame_requests, after_focus_out_reqs);
        assert!(shell2.frame_clock().is_idle());
        assert_eq!(shell2.next_deadline(), None);
    }

    // FocusIn re-arms one timer and the next period yields exactly 1 frame.
    let stamp2 = Stamp::new(Epoch::new(1), FocusGen::new(2));
    platform2.push(PlatformEvent::FocusIn {
        surface: SURFACE,
        stamp: stamp2,
    });
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();
    assert!(
        !shell2
            .runtime()
            .tree()
            .state(widget)
            .unwrap()
            .caret_hidden()
    );
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();

    let rearm_frames = platform2.present_count();
    platform2.advance(CARET_BLINK_PERIOD_NS);
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();
    shell2
        .step_frame_round(&mut platform2, shell2.next_deadline(), |_, _| {})
        .unwrap();
    assert_eq!(platform2.present_count(), rearm_frames + 1);
    assert!(shell2.frame_clock().is_idle());
}

// ---------------------------------------------------------------------------
// Replaceable GraphemeSegmenter & TextShaper seams injected into TextInput
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct CodePointSegmenter;

impl GraphemeSegmenter for CodePointSegmenter {
    fn boundaries(&self, text: &str) -> Vec<usize> {
        let mut bounds: Vec<usize> = text.char_indices().map(|(idx, _)| idx).collect();
        bounds.push(text.len());
        bounds
    }
}

struct MockLineBreakingShaper {
    advance_per_char: Fx,
    last_max_width: Option<Option<Fx>>,
}

impl MockLineBreakingShaper {
    fn new(advance_per_char: Fx) -> Self {
        Self {
            advance_per_char,
            last_max_width: None,
        }
    }
}

impl TextShaper for MockLineBreakingShaper {
    fn shape_paragraph(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<Fx>,
    ) -> Result<Paragraph, TextError> {
        self.last_max_width = Some(max_width);
        let line_h = style.size();
        let Some(limit) = max_width else {
            let w = Fx::from_units(
                self.advance_per_char
                    .units()
                    .saturating_mul(text.chars().count() as i32),
            );
            let lines = vec![Line::new(0..text.len(), line_h, Vec::new())];
            return Ok(Paragraph::new(style, w, line_h, lines));
        };

        let max_chars = (limit.units() / self.advance_per_char.units().max(1)).max(1) as usize;
        let mut lines = Vec::new();
        let mut line_start = 0usize;
        let mut chars_in_line = 0usize;
        let mut widest = Fx::ZERO;
        for (idx, _ch) in text.char_indices() {
            if chars_in_line == max_chars {
                let w = Fx::from_units(self.advance_per_char.units() * (chars_in_line as i32));
                widest = widest.max(w);
                let baseline = Fx::from_units(line_h.units() * ((lines.len() as i32) + 1));
                lines.push(Line::new(line_start..idx, baseline, Vec::new()));
                line_start = idx;
                chars_in_line = 0;
            }
            chars_in_line += 1;
        }
        let w = Fx::from_units(self.advance_per_char.units() * (chars_in_line as i32));
        widest = widest.max(w);
        let baseline = Fx::from_units(line_h.units() * ((lines.len() as i32) + 1));
        lines.push(Line::new(line_start..text.len(), baseline, Vec::new()));
        let total_h = Fx::from_units(line_h.units() * (lines.len() as i32));
        Ok(Paragraph::new(style, widest, total_h, lines))
    }

    fn caret_x(
        &mut self,
        text: &str,
        _style: TextStyle,
        byte_offset: usize,
    ) -> Result<Fx, TextError> {
        let prefix = text.get(..byte_offset.min(text.len())).unwrap_or(text);
        let count = prefix.chars().count() as i32;
        Ok(Fx::from_units(
            self.advance_per_char.units().saturating_mul(count),
        ))
    }
}

#[test]
fn injected_segmenter_and_shaper_seams_control_steps_caret_x_and_line_breaks() {
    let sample = "e\u{0301}a"; // 4 bytes: 'e' (0..1), combining acute (1..3), 'a' (3..4)

    // Default ICU4X segmenter treats "e\u{0301}" as 1 grapheme cluster.
    let icu_input = TextInput::new("Query", sample).caret(1);
    assert_eq!(icu_input.current_selection(), TextSelection::collapsed(0));
    assert_eq!(icu_input.grapheme_byte_lengths(), &[3, 1]);

    // Injected code-point segmenter splits "e" and "\u{0301}" into 2 steps, and
    // subsequent `.caret()` / `.selection()` builder calls preserve that
    // injected segmenter instead of silently reverting to ICU4X.
    let cp_seg = CodePointSegmenter;
    let cp_input = TextInput::with_segmenter("Query", sample, TextSelection::collapsed(1), &cp_seg);
    assert_eq!(cp_input.current_selection(), TextSelection::collapsed(1));
    assert_eq!(cp_input.grapheme_byte_lengths(), &[1, 2, 1]);
    assert_eq!(cp_input.selection_graphemes(), (1, 1));
    let moved_cp = cp_input.clone().caret(1);
    assert_eq!(moved_cp.current_selection(), TextSelection::collapsed(1));
    assert_eq!(moved_cp.grapheme_byte_lengths(), &[1, 2, 1]);
    assert_eq!(moved_cp.selection_graphemes(), (1, 1));
    let selected_cp = cp_input.clone().selection(1, 3);
    assert_eq!(selected_cp.current_selection(), TextSelection::new(1, 3));
    assert_eq!(selected_cp.selection_graphemes(), (1, 2));

    // Injected fixed-advance shaper changes caret_x exactly as predicted and confirms
    // single-line TextInput always passes max_width = None.
    let adv = Fx::from_pixels(10).unwrap();
    let mut mock = MockLineBreakingShaper::new(adv);
    let metrics = cp_input.measure_with_shaper(&mut mock, &TOKENS).unwrap();
    assert_eq!(mock.last_max_width, Some(None));
    assert_eq!(metrics.paragraph.lines().len(), 1);
    assert_eq!(metrics.paragraph.lines()[0].text(), 0..sample.len());
    assert_eq!(metrics.anchor_x, Fx::from_pixels(10).unwrap());
    assert_eq!(metrics.focus_x, Fx::from_pixels(10).unwrap());

    // Calling the same mock shaper with Some(max_width) exercises line-breaking replaceability.
    let style = metrics.paragraph.style();
    let wrapped = mock
        .shape_paragraph("abcdef", style, Some(Fx::from_pixels(20).unwrap()))
        .unwrap();
    let ranges: Vec<_> = wrapped.lines().iter().map(Line::text).collect();
    assert_eq!(ranges, vec![0..2, 2..4, 4..6]);

    // Constructing a new TextInput restores defaults with no global state leaked.
    let restored = TextInput::new("Query", sample).caret(1);
    assert_eq!(restored.current_selection(), TextSelection::collapsed(0));
    assert_eq!(restored.grapheme_byte_lengths(), &[3, 1]);
}

// ---------------------------------------------------------------------------
// Local undo via shared UNDO/REDO commands (Host & Device profiles)
// ---------------------------------------------------------------------------

#[test]
fn text_edit_handles_shared_undo_redo_across_host_and_device_maps() {
    let mut model: TextModel = TextModel::new();
    let ev_char = |ch: char, t: u64| KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char(ch),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(t),
        synthetic: false,
    };
    for (i, ch) in ['a', 'b', 'c'].into_iter().enumerate() {
        let cmd = resolve(&ev_char(ch, (i as u64) * 100_000_000), [HOST_KEY_MAP]).unwrap();
        let edit = TextEdit::of(&cmd).unwrap();
        assert!(edit.apply(&mut model, MonoTime::from_nanos((i as u64) * 100_000_000)));
    }
    assert_eq!(model.text().as_ref(), "abc");

    // Host Ctrl+Z -> UNDO, Ctrl+Y -> REDO; Device Alt+Z -> UNDO, Alt+Y -> REDO.
    for (map, mods) in [(HOST_KEY_MAP, CTRL_MOD), (DEVICE_KEY_MAP, ALT_MOD)] {
        let undo_ev = KeyEvent {
            usage: HidUsage::new(0x07, 0x1d),
            meaning: KeyMeaning::Char('z'),
            mods,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(300_000_000),
            synthetic: false,
        };
        let undo_cmd = resolve(&undo_ev, [map]).unwrap();
        assert!(
            TextEdit::of(&undo_cmd)
                .unwrap()
                .apply(&mut model, MonoTime::from_nanos(300_000_000))
        );
        assert_eq!(model.text().as_ref(), "");

        let redo_ev = KeyEvent {
            usage: HidUsage::new(0x07, 0x1c),
            meaning: KeyMeaning::Char('y'),
            mods,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(310_000_000),
            synthetic: false,
        };
        let redo_cmd = resolve(&redo_ev, [map]).unwrap();
        assert!(
            TextEdit::of(&redo_cmd)
                .unwrap()
                .apply(&mut model, MonoTime::from_nanos(310_000_000))
        );
        assert_eq!(model.text().as_ref(), "abc");
    }
}

#[test]
fn text_input_fills_width_scrolls_long_text_and_clips_under_double_font_tier() {
    use kosmo_render::Command as RenderCommand;
    use kosmo_ui::{Appearance, ContrastMode, FontTier, Tokens};

    let mut fonts = font_set().unwrap();
    let long = "differentiate(x^5 + 3*x^4 - 7*x^3 + 2*x^2 - 11*x + 42, x)";
    let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, FontTier::Double));
    let width = 220u32;
    let height = 96u32;
    let view = View::new(
        Key::new(0),
        Piece::TextInput(
            TextInput::new("Query", long)
                .caret(long.len())
                .focused(true),
        ),
    )
    .region()
    .focused();

    let (ran, output) = Ran::first_with_tokens(view, width, height, tokens, Vec::new(), &mut fonts)
        .expect("long text input lays out and draws");
    let laid = ran.laid().unwrap();
    let root_box = &laid.boxes()[0];
    assert_eq!(
        root_box.size.width(),
        Fx::from_pixels(width as i32).unwrap()
    );
    assert!(
        !root_box.overflow.x && !root_box.overflow.y,
        "long TextInput must horizontally scroll/clip with zero overflow: {root_box:?}"
    );

    let [(_, list, _)] = output.frames.as_slice() else {
        panic!("expected one drawn frame");
    };
    let mut saw_clip = false;
    let mut saw_scrolled_glyphs = false;
    let mut saw_caret_inside = false;
    let pad = tokens.space(kosmo_ui::Space::S);
    let focus_inset = tokens.size(kosmo_ui::SizeToken::FocusRingWidth);
    let inner_right = Fx::from_units(root_box.size.width().units() - pad.units());
    for cmd in list.commands() {
        match cmd {
            RenderCommand::PushClip { rect, .. }
                if rect.origin().x == pad && rect.origin().y == focus_inset =>
            {
                saw_clip = true;
            }
            RenderCommand::Glyphs { glyphs, .. } if glyphs.iter().any(|g| g.origin.x < pad) => {
                saw_scrolled_glyphs = true;
            }
            RenderCommand::FillRect { rect, color }
                if *color == tokens.color(kosmo_ui::ColorToken::Text)
                    && rect.origin().x >= pad
                    && rect.origin().x.units() + rect.size().width().units()
                        <= inner_right.units() =>
            {
                saw_caret_inside = true;
            }
            _ => {}
        }
    }
    assert!(saw_clip, "TextInput must push an inner clip rectangle");
    assert!(
        saw_scrolled_glyphs,
        "long text with caret at end must scroll glyphs left"
    );
    assert!(
        saw_caret_inside,
        "caret must remain strictly inside the padded inner viewport"
    );
}

#[test]
fn first_round_focus_in_and_view_driven_focus_switch_arm_and_disarm_blink() {
    use kosmo_controls::Stack;
    use kosmo_ui::{Event, Input, Runtime};

    struct TwoInputApp {
        focus_second: bool,
    }

    impl App for TwoInputApp {
        type Message = ();
        type Control = Piece;
        type Port = NoJobs;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<Piece> {
            let mut first = View::new(
                Key::new(1),
                Piece::TextInput(TextInput::new("First", "a").focused(!self.focus_second)),
            );
            let mut second = View::new(
                Key::new(2),
                Piece::TextInput(TextInput::new("Second", "b").focused(self.focus_second)),
            );
            if self.focus_second {
                second = second.focused();
            } else {
                first = first.focused();
            }
            View::new(Key::new(0), Piece::Stack(Stack::column()))
                .region()
                .child(first)
                .child(second)
        }
    }

    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut app = TwoInputApp {
        focus_second: false,
    };
    let mut rt = Runtime::new();

    // Round 1: FocusIn arrives BEFORE the first view has been built. Once the
    // initial view builds on the focused surface, the focused TextInput must
    // immediately arm its 500 ms blink timer.
    let mut first_input = Input::new(MonoTime::ZERO);
    first_input.events.push(Event::FocusIn {
        surface: SURFACE,
        stamp,
    });
    let out1 = rt.round(&mut app, first_input).finish(&app);
    assert_eq!(
        out1.next_deadline,
        Some(MonoTime::from_nanos(CARET_BLINK_PERIOD_NS))
    );
    let first_w = rt.tree().focused().expect("first TextInput focused");
    assert!(!rt.tree().state(first_w).unwrap().caret_hidden());

    // Move `.focused()` to the second TextInput via view rebuild while the
    // surface holds focus: first input disarms (`caret_hidden == true`) and
    // second input arms a fresh blink timer at t + 500 ms.
    app.focus_second = true;
    rt.mark_view_dirty();
    let out2 = rt
        .round(&mut app, Input::new(MonoTime::from_nanos(100_000_000)))
        .finish(&app);
    let second_w = rt.tree().focused().expect("second TextInput focused");
    assert_ne!(first_w, second_w);
    assert!(
        rt.tree().state(first_w).unwrap().caret_hidden(),
        "previous TextInput must disarm caret blink when view moves focus away"
    );
    assert!(
        !rt.tree().state(second_w).unwrap().caret_hidden(),
        "newly focused TextInput must arm caret blink immediately"
    );
    assert!(out2.next_deadline.is_some());
}
