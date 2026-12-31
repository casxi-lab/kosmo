//! The shell: the single-round entry, which drives the round function
//! through the platform interface, the presentation of frames, and `run`.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use kosmo_platform::{
    PixelSize, Platform, PlatformError, PlatformEvent, PresentationOutcome, Presenter, ResourceId,
    SurfaceId, SurfaceRequest, WaitEnd,
};
use kosmo_render::{
    DisplayList, GlyphCoverage, ImageStore, NoGlyphs, Rasterizer, RenderError, RenderTarget,
    VelloRasterizer, WorkCount,
};
use kosmo_text::{FontSet, FontSetError, GlyphError, MATH_FILE, MONO_FILE, SANS_FILE};
use kosmo_types::{BufferDesc, ConvertError, Damage, Epoch, MonoTime, PixelFormat};

use crate::app::App;
use crate::focus::Event;
use crate::frame_clock::{AnimationSpec, FrameClock, FrameDecision, FrameTick};
use crate::meter::{Reading, Readings, StoreClass};
use crate::port::{JobPort, Receipt, execute};
use crate::round::{Input, LayoutInput, Output, Round, Runtime};
use crate::tokens::{FontSize, Tokens};

/// Fira Sans, the first resource that the shell fetches before its first
/// round, named by its file in the asset manifest of `kosmo-text`.
const SANS_RESOURCE: ResourceId = ResourceId::new(SANS_FILE);

/// Fira Mono, the second resource that the shell fetches before its first
/// round, named by its file in the asset manifest of `kosmo-text`.
const MONO_RESOURCE: ResourceId = ResourceId::new(MONO_FILE);

/// Fira Math, the third resource that the shell fetches before its first
/// round, named by its file in the asset manifest of `kosmo-text`.
const MATH_RESOURCE: ResourceId = ResourceId::new(MATH_FILE);

/// The number that names the shell's font set in the layout input of its
/// rounds. A shell builds one font set and keeps it, so the number never
/// changes.
const FONTS_ID: u64 = 0;

/// The shell of an application: its [`Runtime`], the application and its
/// execution port, the receipts that wait for the next round, the font set
/// of `kosmo-text`, which it builds before its first round and hands to the
/// layout pass of each round, and the size, the previous frame and the
/// pending region of each surface, which it keeps for layout, drawing and
/// presentation.
///
/// [`Shell::run_round`], the single-round entry, runs one round through a
/// platform, and [`run`] runs rounds until the platform disconnects. The
/// shell holds no platform: each call borrows it, so a driver keeps its
/// backend between rounds. The shell creates and destroys no surface; the
/// application's assembly or the driver creates them through `SurfacePort`.
pub struct Shell<A: App> {
    runtime: Runtime<A>,
    app: A,
    port: A::Port,
    /// The font set, from the first round on.
    fonts: Option<FontSet>,
    receipts: Vec<Receipt<A::Port>>,
    next_deadline: Option<MonoTime>,
    surfaces: BTreeMap<SurfaceId, Surface>,
    frame_clock: FrameClock,
    frame_ticks: Vec<FrameTick>,
    last_tokens: Tokens,
    rasterizer: VelloRasterizer,
    /// Cumulative presentation work per surface across successful presentations.
    /// Never cleared on surface close so totals stay monotonic.
    #[cfg(feature = "call-probes")]
    render_work: BTreeMap<SurfaceId, RenderWork>,
    /// Cumulative glyph masks filled and evicted during `fonts.prepare`.
    #[cfg(feature = "call-probes")]
    glyph_counts: GlyphCounts,
}

/// Cumulative rasterization work of frames presented by a [`Shell`].
///
/// It exists only with the feature `call-probes`, which only the command line
/// turns on, for tests; without it nothing is counted.
#[cfg(feature = "call-probes")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderWork {
    /// Total damage rectangles drawn across presented frames.
    pub rects: u64,
    /// Total display-list commands executed across presented frames.
    pub commands: u64,
    /// Total pixels rasterized across presented frames.
    pub pixels: u64,
}

/// Cumulative glyph cache fills and evictions recorded during frame
/// preparation in [`Shell`].
///
/// Clearing the whole glyph cache on a font-size change (`discard_caches`
/// calling `FontSet::clear_glyphs`) does not go through `prepare` and is not
/// counted as `evicted`.
///
/// It exists only with the feature `call-probes`, which only the command line
/// turns on, for tests; without it nothing is counted.
#[cfg(feature = "call-probes")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphCounts {
    /// Total glyph coverage masks rasterized and inserted into the cache.
    pub filled: u64,
    /// Total glyph cache entries evicted to make room during preparation.
    pub evicted: u64,
}

/// Drops the caches that a round fills again: the masks of glyphs, and the
/// layouts and latest drawings of all surfaces. The shell calls it when the
/// sizes of the fonts change, since nothing in them is used again then, and
/// before the round draws. What is drawn is the same as without it.
///
/// With the feature `call-probes`, which only the command line turns on, each
/// call records the call probe `kosmo-ui::discard_caches` of `kosmo-testkit`;
/// without it no probe code is compiled.
fn discard_caches<A: App>(fonts: &mut FontSet, round: &mut Round<'_, A>) {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-ui::discard_caches");
    fonts.clear_glyphs();
    round.discard_layouts();
}

/// What the shell knows of a surface.
#[derive(Debug, Default)]
struct Surface {
    /// The size of its latest `Configure`.
    size: Option<PixelSize>,
    /// The previous frame: a tightly packed `Rgba8Premul` buffer of the
    /// size of the surface's buffer.
    frame: Option<RenderTarget>,
    /// Its buffer is presented and not released yet.
    presented: bool,
    /// The region of the frames that it could not present, because its
    /// buffer was presented or the presentation failed, and the whole
    /// surface after a new size or a dropped frame, which the next round
    /// in which its buffer is not presented draws again.
    pending: Option<Damage>,
    /// Monotonic count of successful presentations on this surface (1-based
    /// `commit_seq` matching backend presentation feedback).
    present_seq: u64,
    /// Scheduled `(target_time, interval_ns)` of an animated tick waiting to
    /// be presented on this surface. The next round in which its buffer is
    /// not presented must give it a frame.
    pending_animated_draw: Option<(MonoTime, u64)>,
    /// A tick of the platform that the frame clock skipped waits for a
    /// presentation on this surface, as a drawn one does.
    skipped_tick: bool,
}

/// How a round of [`Shell::run_round`] ended.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct RoundEnd {
    /// How the round's wait ended.
    pub wait: WaitEnd,
    /// The output of the round's second step.
    pub output: Output,
    /// Surfaces lost during this round together with the server's new display epoch.
    pub lost_surfaces: Vec<(SurfaceId, Epoch)>,
    /// Surfaces closed by the platform during this round (`PlatformEvent::SurfaceClosed`).
    pub closed_surfaces: Vec<SurfaceId>,
}

/// Why the shell stopped.
///
/// An error of [`Shell::run_round`] comes from fetching the fonts before the
/// first round, from the wait, from a port of the later steps or from
/// presentation. A round whose fonts or wait failed runs no later step; one
/// that failed later has run both steps of the round.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellError {
    /// A port of the platform returned this error.
    Platform(PlatformError),
    /// A font that the shell fetches before the first round does not
    /// exist: the platform returned `NotFound` for it.
    MissingResource(ResourceId),
    /// The bytes that the platform returned for the fonts before the first
    /// round were refused by the font set of `kosmo-text`: one of them is
    /// not one font with TrueType or CFF outlines, two are of one family, or
    /// the math font lacks what formulas are set with. The shell does not
    /// check which fonts they are; whoever builds the platform's resource
    /// table keeps them those of the asset directory.
    Fonts(FontSetError),
    /// The glyph cache could not prepare the coverage masks of the glyph
    /// runs of a frame, so nothing was drawn: a font or a size outside the
    /// font set, a glyph without an outline, or masks of the frame beyond
    /// the cache.
    Glyphs(GlyphError),
    /// The rasterizer drew nothing and returned this error: a damage region
    /// that does not fit the surface's previous frame, a glyph without
    /// coverage, a command that it does not draw, offsets out of range or
    /// an input beyond its limits.
    Render(RenderError),
    /// The buffer that the platform handed out did not take the frame: its
    /// bytes are not as many as its description says.
    Convert(ConvertError),
    /// A previous frame of the size of the surface's buffer, 4 bytes per
    /// pixel, would exceed the buffer limits of `kosmo-types`.
    FrameTooLarge,
}

impl From<PlatformError> for ShellError {
    fn from(error: PlatformError) -> ShellError {
        ShellError::Platform(error)
    }
}

impl From<RenderError> for ShellError {
    fn from(error: RenderError) -> ShellError {
        ShellError::Render(error)
    }
}

impl From<ConvertError> for ShellError {
    fn from(error: ConvertError) -> ShellError {
        ShellError::Convert(error)
    }
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShellError::Platform(error) => write!(f, "the platform failed: {error}"),
            ShellError::MissingResource(id) => {
                write!(f, "the resource {} does not exist", id.name())
            }
            ShellError::Fonts(error) => write!(f, "the fonts were not taken: {error}"),
            ShellError::Glyphs(error) => {
                write!(f, "the glyphs of the frame were not prepared: {error}")
            }
            ShellError::Render(error) => write!(f, "the frame was not drawn: {error:?}"),
            ShellError::Convert(error) => {
                write!(f, "the frame was not written into the buffer: {error:?}")
            }
            ShellError::FrameTooLarge => f.write_str("the previous frame would be too large"),
        }
    }
}

impl Error for ShellError {}

impl<A: App> Shell<A> {
    /// The shell of `app` with its execution port `port`, with an empty
    /// control tree and no receipts, which fetches the fonts before its
    /// first round.
    pub fn new(app: A, port: A::Port) -> Shell<A> {
        let last_tokens = Tokens::for_appearance(app.appearance());
        Shell {
            runtime: Runtime::new(),
            app,
            port,
            fonts: None,
            receipts: Vec::new(),
            next_deadline: Some(MonoTime::ZERO),
            surfaces: BTreeMap::new(),
            frame_clock: FrameClock::default(),
            frame_ticks: Vec::new(),
            last_tokens,
            rasterizer: VelloRasterizer::new(),
            #[cfg(feature = "call-probes")]
            render_work: BTreeMap::new(),
            #[cfg(feature = "call-probes")]
            glyph_counts: GlyphCounts::default(),
        }
    }

    /// The runtime, with the control tree.
    pub fn runtime(&self) -> &Runtime<A> {
        &self.runtime
    }

    /// The runtime, mutably, for attaching per-surface navigation state or
    /// querying runtime transitions in a shell driver.
    pub fn runtime_mut(&mut self) -> &mut Runtime<A> {
        &mut self.runtime
    }

    /// Dispatches a semantic [`Command`](crate::Command) (for example from a
    /// command palette execution) through [`App::command`] and [`App::update`]
    /// on the shell's application and runtime, executing any produced job
    /// effects against the shell's execution port and queuing their receipts
    /// for the next round.
    ///
    /// Returns `true` when `app.command` accepted the command.
    pub fn dispatch_command(&mut self, command: &crate::command::Command, time: MonoTime) -> bool {
        let Some(effects) = self.runtime.dispatch_command(&mut self.app, command, time) else {
            return false;
        };
        let mut receipts = execute(&mut self.port, effects);
        self.receipts.append(&mut receipts);
        self.next_deadline = Some(time);
        true
    }

    /// Registers `parent` as the parent surface of auxiliary surface `child`
    /// so closing `child` returns focus along its surviving parent chain.
    pub fn register_surface_parent(&mut self, child: SurfaceId, parent: SurfaceId) {
        self.runtime.register_surface_parent(child, parent);
    }

    /// Removes a locally closed auxiliary `surface` from shell presentation
    /// and frame-clock tracking after closing it in `Runtime` and destroying
    /// it on the platform port.
    pub fn forget_surface(&mut self, surface: SurfaceId) {
        self.surfaces.remove(&surface);
        self.frame_clock.remove_surface(surface);
        self.runtime.forget_surface(surface);
    }

    /// The application.
    pub fn app(&self) -> &A {
        &self.app
    }

    /// Mutable reference to the application for frame-tick or driver updates.
    pub fn app_mut(&mut self) -> &mut A {
        &mut self.app
    }

    /// The unified frame clock and animation scheduler owned by this shell.
    pub fn frame_clock(&self) -> &FrameClock {
        &self.frame_clock
    }

    /// Mutable access to the unified frame clock and animation scheduler.
    pub fn frame_clock_mut(&mut self) -> &mut FrameClock {
        &mut self.frame_clock
    }

    /// Coalesced animation ticks produced during the most recent round.
    pub fn frame_ticks(&self) -> &[FrameTick] {
        &self.frame_ticks
    }

    /// The execution port.
    pub fn port(&self) -> &A::Port {
        &self.port
    }

    /// The execution port, for a driver that controls the jobs behind it.
    pub fn port_mut(&mut self) -> &mut A::Port {
        &mut self.port
    }

    /// Whether receipts of the last round's effects wait for the next round.
    pub fn has_receipts(&self) -> bool {
        !self.receipts.is_empty()
    }

    /// The deadline for the next round's wait: the round's time while
    /// receipts or deferred keys wait, so that the wait does not block;
    /// otherwise the earliest of the last round's timer/job deadline and
    /// [`FrameClock::next_deadline`].
    /// Paced surfaces with an in-flight `request_frame` contribute no deadline
    /// so the loop wakes on `PlatformEvent::Frame` rather than spinning on a
    /// stale timestamp. Before the first round it is `MonoTime::ZERO`, so the
    /// first round runs at once and builds the view.
    pub fn next_deadline(&self) -> Option<MonoTime> {
        match (self.next_deadline, self.frame_clock.next_deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// How often the font set of the shell shaped text and broke it into
    /// lines since the first round, none before it. It exists only with the
    /// feature `call-probes`, which only the command line turns on.
    #[cfg(feature = "call-probes")]
    pub fn layout_counts(&self) -> kosmo_text::LayoutCounts {
        self.fonts
            .as_ref()
            .map_or_else(Default::default, FontSet::layout_counts)
    }

    /// Cumulative rasterization work across all surfaces that this shell has
    /// successfully presented, monotonic even after surfaces close. It exists
    /// only with the feature `call-probes`, which only the command line turns on.
    #[cfg(feature = "call-probes")]
    pub fn render_work(&self) -> RenderWork {
        let mut total = RenderWork::default();
        for work in self.render_work.values() {
            total.rects = total.rects.saturating_add(work.rects);
            total.commands = total.commands.saturating_add(work.commands);
            total.pixels = total.pixels.saturating_add(work.pixels);
        }
        total
    }

    /// Cumulative rasterization work of frames successfully presented on
    /// `surface`, monotonic even after `surface` closes. It exists only with
    /// the feature `call-probes`, which only the command line turns on.
    #[cfg(feature = "call-probes")]
    pub fn surface_render_work(&self, surface: SurfaceId) -> RenderWork {
        self.render_work.get(&surface).copied().unwrap_or_default()
    }

    /// Cumulative glyph masks filled and evicted during frame preparation in
    /// this shell. Clearing the glyph cache on a font-size change
    /// (`discard_caches` calling `FontSet::clear_glyphs`) does not go through
    /// `prepare` and is not counted in `evicted`. It exists only with the
    /// feature `call-probes`, which only the command line turns on.
    #[cfg(feature = "call-probes")]
    pub fn glyph_counts(&self) -> GlyphCounts {
        self.glyph_counts
    }

    /// How much the shell and its application keep between rounds of each
    /// [class](StoreClass), with the bounds. They are for tests and for whoever
    /// watches the memory of an application; no window shows them.
    pub fn readings(&self) -> Readings {
        Readings::each(|class| {
            let own = match class {
                StoreClass::Glyphs => {
                    let glyphs = self.fonts.as_ref().map(FontSet::glyphs);
                    glyphs.map_or_else(Reading::default, |glyphs| Reading {
                        entries: glyphs.entries(),
                        bytes: glyphs.bytes(),
                        most_entries: glyphs.most_entries(),
                        most_bytes: glyphs.most_bytes(),
                    })
                }
                StoreClass::Layouts => self.runtime.layout_reading(),
                StoreClass::History | StoreClass::Undo => Reading::default(),
            };
            own.plus(self.app.reading(class))
        })
    }

    /// The size of the surface's latest `Configure`, or `None` before one.
    pub fn size(&self, surface: SurfaceId) -> Option<PixelSize> {
        self.surfaces.get(&surface).and_then(|known| known.size)
    }

    /// The single-round entry: runs one round through `platform`.
    ///
    /// Before its first round the shell fetches the three fonts through
    /// `ResourceProvider`, Fira Sans, then Fira Mono and then Fira Math,
    /// named by their files `SANS_FILE`, `MONO_FILE` and `MATH_FILE` in the
    /// asset manifest of `kosmo-text`, and builds its font set from their
    /// bytes with `FontSet::new`. A font that does not exist gives
    /// [`ShellError::MissingResource`], and bytes that the font set refuses
    /// give [`ShellError::Fonts`]; then no round runs, and the next
    /// call fetches the fonts again. Then the round:
    ///
    /// 1. waits once for platform events with `deadline`; a backend that
    ///    never blocks, such as the headless backend, returns at once;
    /// 2. reads the clock once, the round's time;
    /// 3. takes the job reports through the execution port;
    /// 4. runs the first step of the round, with the receipts of the last
    ///    round, the events and the reports: `Key`, `FocusIn` and
    ///    `FocusOut` become the round's [`Event`]s in their order, while
    ///    the shell handles `Configure`, which sets the surface's size,
    ///    drops a previous frame of another size and, when the size
    ///    changes or it drops the frame, makes the whole surface its
    ///    pending region, and
    ///    `Released`, which makes the surface's buffer available again,
    ///    `SurfaceLost`, which drops the lost surface and forwards
    ///    `Event::SurfaceLost`, `SurfaceClosed`, which drops the closed
    ///    surface and forwards `Event::SurfaceClosed` so the runtime clears
    ///    focus, layout, previous-frame, frame-clock and accessibility state,
    ///    `Frame`, which advances [`FrameClock`] and, while the surface has
    ///    an animation, has the surface presented and, on a tick that the
    ///    clock does not skip, the view built again, and
    ///    `PresentationFeedback`, which updates
    ///    [`FrameClock`] throttling state, except for commit 0, and makes the
    ///    whole surface its pending region when the frame was discarded; other
    ///    platform events are ignored.
    ///    Note: `run_round` discards the coalesced [`FrameTick`] slice passed
    ///    to the application callback; applications driving animations should
    ///    call [`Shell::step_frame_round`] instead;
    /// 5. hands the effects to the execution port, which keeps the
    ///    receipts for the next round;
    /// 6. runs the second step with the layout, drawing and accessibility
    ///    passes, handing its own font set, the token table derived via
    ///    [`Tokens::for_appearance`](crate::Tokens::for_appearance) from
    ///    [`App::appearance`](crate::App::appearance) (defaulting to
    ///    [`TOKENS`](crate::TOKENS)), the size of each surface whose
    ///    `Configure` it took, so that each such surface is laid out under
    ///    its size and drawn, and, of each such surface whose buffer is not
    ///    presented, the pending region and whether a tick waits to be
    ///    presented, which gives the surface a frame of one pixel when
    ///    nothing else is to be drawn; the round builds no font set of its
    ///    own, and [`Runtime::layout`] gives the layouts;
    /// 7. pushes the output's accessibility updates through
    ///    `AccessibilitySink`, in their order. When a push fails, the
    ///    runtime learns through [`Runtime::push_failed`] that the
    ///    platform took neither that update nor the ones after it, so that
    ///    the next update of each of their surfaces holds the whole tree;
    ///    no frame of the round is presented, and every frame joins the
    ///    pending region of its surface, as a frame that fails to present
    ///    does, before the error returns;
    /// 8. presents each frame of the output as [`Shell::present`] does, in
    ///    their order, except a frame for a surface whose buffer is
    ///    presented and not released: its damage region joins the pending
    ///    region of the surface, at most 16 rectangles and beyond them
    ///    their bounding rectangle, and the first round after the release
    ///    draws that region together with its own update region and
    ///    presents it. Of a surface that is configured larger than its
    ///    buffer, only the part inside the buffer is drawn and presented.
    ///    A presented frame ends the pending region. A frame
    ///    that fails to present, and the frames after it, join the pending
    ///    regions of their surfaces, so that the next round draws them
    ///    again.
    ///
    /// With the feature `call-probes`, which only the command line turns
    /// on, each call records the call probe `kosmo-ui::run_round` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    ///
    /// # Errors
    ///
    /// A port's error, [`PlatformError::Disconnected`] among them, and the
    /// errors of presentation, as [`ShellError`] states; an error of a push
    /// or of presentation comes after both steps, and the frames that it
    /// leaves unpresented wait in the pending regions of their surfaces. A
    /// frame for a surface whose buffer is presented and not released
    /// gives no error.
    pub fn run_round<P: Platform>(
        &mut self,
        platform: &mut P,
        deadline: Option<MonoTime>,
    ) -> Result<RoundEnd, ShellError> {
        self.step_frame_round(platform, deadline, |_, _| {})
    }

    /// Runs one round through `platform`, invoking `on_frame_ticks` with any
    /// coalesced [`FrameTick`]s produced by `PlatformEvent::Frame` before the
    /// round's view, layout, and draw passes run, and issuing coalesced
    /// `Presenter::request_frame` calls only for surfaces with active animations.
    pub fn step_frame_round<P: Platform>(
        &mut self,
        platform: &mut P,
        deadline: Option<MonoTime>,
        mut on_frame_ticks: impl FnMut(&mut A, &[FrameTick]),
    ) -> Result<RoundEnd, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::run_round");
        self.start(platform)?;
        self.frame_ticks.clear();
        let mut events = Vec::new();
        let wait = platform.wait(deadline, &mut events)?;
        let time = platform.now();
        let mut input = Input::new(time);
        input.unfinished_jobs = self.port.take_reports(&mut input.reports);
        input.receipts = std::mem::take(&mut self.receipts);
        let mut lost_surfaces = Vec::new();
        let mut closed_surfaces = Vec::new();
        for event in events {
            match event {
                PlatformEvent::Key {
                    surface,
                    stamp,
                    event,
                } => input.events.push(Event::Key {
                    surface,
                    stamp,
                    event,
                }),
                PlatformEvent::FocusIn { surface, stamp } => {
                    input.events.push(Event::FocusIn { surface, stamp });
                }
                PlatformEvent::FocusOut { surface, stamp } => {
                    input.events.push(Event::FocusOut { surface, stamp });
                }
                PlatformEvent::Configure { surface, size } => {
                    let known = self.surfaces.entry(surface).or_default();
                    let resized = known.size.is_some_and(|old| old != size);
                    known.size = Some(size);
                    let other = |frame: &RenderTarget| {
                        (frame.desc().width(), frame.desc().height())
                            != (size.width(), size.height())
                    };
                    let dropped = known.frame.as_ref().is_some_and(other);
                    if dropped {
                        known.frame = None;
                    }
                    // A region of another size is clipped wrongly, and a
                    // dropped one is drawn by no round: the next frame
                    // after a new size is whole.
                    if resized || dropped {
                        known.pending = whole(size);
                    }
                }
                PlatformEvent::Released { surface } => {
                    self.surfaces.entry(surface).or_default().presented = false;
                }
                PlatformEvent::SurfaceLost { surface, new_epoch } => {
                    self.surfaces.remove(&surface);
                    self.frame_clock.remove_surface(surface);
                    lost_surfaces.push((surface, new_epoch));
                    input.events.push(Event::SurfaceLost { surface, new_epoch });
                }
                PlatformEvent::SurfaceClosed { surface } => {
                    self.surfaces.remove(&surface);
                    self.frame_clock.remove_surface(surface);
                    closed_surfaces.push(surface);
                    input.events.push(Event::SurfaceClosed { surface });
                }
                PlatformEvent::Frame { surface, hint } => {
                    match self.frame_clock.on_frame_hint(surface, hint) {
                        FrameDecision::Draw(tick) => {
                            if let Some(known) = self.surfaces.get_mut(&surface) {
                                known.pending_animated_draw =
                                    Some((tick.hint.target_time, tick.hint.interval_ns));
                            }
                            self.frame_ticks.push(tick);
                        }
                        // The platform gives a tick for each presentation, so
                        // without one it would stop. The frame is not
                        // recorded as an animated one: when it is shown says
                        // nothing about how fast the animation can be drawn.
                        FrameDecision::Skipped { .. } => {
                            if let Some(known) = self.surfaces.get_mut(&surface) {
                                known.skipped_tick = true;
                            }
                        }
                        FrameDecision::Idle => {}
                    }
                }
                PlatformEvent::PresentationFeedback {
                    surface,
                    commit_seq,
                    outcome,
                } => {
                    // Commit 0 is no commit: the backend lost events and does
                    // not know what the surface shows. That says nothing about
                    // how fast its frames can be drawn.
                    if commit_seq != 0 {
                        self.frame_clock
                            .on_presentation_feedback(surface, commit_seq, outcome);
                    }
                    if matches!(outcome, PresentationOutcome::Discarded)
                        && let Some(known) = self.surfaces.get_mut(&surface)
                        && let Some(size) = known.size
                    {
                        known.pending = whole(size);
                    }
                }
                PlatformEvent::CapsChanged { .. } => {}
                _ => {}
            }
        }
        for surface in self.frame_clock.due_unpaced_surfaces(time) {
            if let FrameDecision::Draw(tick) =
                self.frame_clock.synthesize_unpaced_tick(surface, time)
            {
                if let Some(known) = self.surfaces.get_mut(&surface) {
                    known.pending_animated_draw =
                        Some((tick.hint.target_time, tick.hint.interval_ns));
                }
                self.frame_ticks.push(tick);
            }
        }
        if !self.frame_ticks.is_empty() {
            on_frame_ticks(&mut self.app, &self.frame_ticks);
        }
        let mut round = self.runtime.round(&mut self.app, input);
        if !self.frame_ticks.is_empty() {
            round.mark_view_dirty();
        }
        let (requested_surfaces, request_any_surface) = round.take_frame_requests();
        let pulse_targets: Vec<SurfaceId> = if request_any_surface {
            self.surfaces
                .iter()
                .filter_map(|(&surface, known)| known.size.is_some().then_some(surface))
                .collect()
        } else {
            requested_surfaces
                .into_iter()
                .filter(|surface| self.surfaces.get(surface).is_some_and(|k| k.size.is_some()))
                .collect()
        };
        if !pulse_targets.is_empty() {
            round.clear_paced_changed();
        }
        self.receipts = execute(&mut self.port, round.take_effects());
        let tokens = Tokens::for_appearance(self.app.appearance());
        if self.last_tokens != tokens {
            #[cfg(feature = "call-probes")]
            kosmo_testkit::probe!("kosmo-ui::appearance_switch");
            for known in self.surfaces.values_mut() {
                if let Some(size) = known.size {
                    known.pending = whole(size);
                }
            }
            let sizes = |tokens: &Tokens| {
                [FontSize::Small, FontSize::Body, FontSize::Large]
                    .map(|size| tokens.font_size(size))
            };
            if sizes(&self.last_tokens) != sizes(&tokens)
                && let Some(fonts) = &mut self.fonts
            {
                discard_caches(fonts, &mut round);
            }
            self.last_tokens = tokens;
        }
        // The fonts exist once `start` has returned.
        let output = match self.fonts.as_mut() {
            Some(fonts) => {
                let mut layout = LayoutInput::new(fonts, FONTS_ID, tokens);
                for (&surface, known) in &self.surfaces {
                    if let Some(size) = known.size {
                        layout = layout.surface(surface, size);
                        if known.presented {
                            continue;
                        }
                        if let Some(pending) = known.pending {
                            layout.pending.insert(surface, pending);
                        }
                        // Each tick ends in one presentation, also when it
                        // changed nothing.
                        if known.skipped_tick || known.pending_animated_draw.is_some() {
                            layout.present.insert(surface);
                        }
                    }
                }
                round.finish_with(&self.app, layout)
            }
            None => round.finish(&self.app),
        };
        for surface in pulse_targets {
            if self
                .frame_clock
                .start(surface, AnimationSpec::once(time, 0))
                .is_err()
                && let Some(known) = self.surfaces.get_mut(&surface)
                && let Some(size) = known.size
            {
                known.pending = whole(size);
            }
        }
        let deliver_res = self.deliver(platform, &output);
        let sched_res = if deliver_res.is_ok() {
            self.schedule_frame_requests_at(platform, time)
        } else {
            Ok(0)
        };
        self.next_deadline = if self.receipts.is_empty() {
            output.next_deadline
        } else {
            Some(time)
        };
        deliver_res?;
        sched_res?;
        Ok(RoundEnd {
            wait,
            output,
            lost_surfaces,
            closed_surfaces,
        })
    }

    /// Issues coalesced `Presenter::request_frame` calls for every paced surface
    /// that currently has active animations and no frame request in flight.
    ///
    /// If `platform.request_frame(surface)` returns [`PlatformError::Unsupported`]
    /// (for example against a v1 display server), the surface falls back to
    /// unpaced virtual-clock scheduling via [`FrameClock::next_deadline`] instead
    /// of failing the round. When the frame clock is idle, issues zero calls and
    /// returns `Ok(0)`.
    pub fn schedule_frame_requests<P: Platform>(
        &mut self,
        platform: &mut P,
    ) -> Result<usize, ShellError> {
        let now = platform.now();
        self.schedule_frame_requests_at(platform, now)
    }

    fn schedule_frame_requests_at<P: Presenter>(
        &mut self,
        platform: &mut P,
        now: MonoTime,
    ) -> Result<usize, ShellError> {
        let targets = self.frame_clock.surfaces_needing_frame();
        let mut requested = 0_usize;
        for surface in targets {
            if self.frame_clock.begin_frame_request(surface) {
                #[cfg(feature = "call-probes")]
                kosmo_testkit::probe!("kosmo-ui::request_frame");
                match platform.request_frame(surface) {
                    Ok(()) => {
                        requested = requested.saturating_add(1);
                    }
                    Err(PlatformError::Unsupported) => {
                        self.frame_clock.mark_unpaced(surface, now);
                    }
                    Err(err) => {
                        self.frame_clock.abort_frame_request(surface);
                        return Err(err.into());
                    }
                }
            }
        }
        Ok(requested)
    }

    /// Fetches the fonts and builds the font set once, before the first
    /// round.
    fn start<P: Platform>(&mut self, platform: &P) -> Result<(), ShellError> {
        if self.fonts.is_some() {
            return Ok(());
        }
        let fetch = |id| {
            platform.resource(id).map_err(|error| match error {
                PlatformError::NotFound => ShellError::MissingResource(id),
                error => ShellError::Platform(error),
            })
        };
        let (sans, mono) = (fetch(SANS_RESOURCE)?, fetch(MONO_RESOURCE)?);
        let math = fetch(MATH_RESOURCE)?;
        self.fonts = Some(FontSet::new(sans, mono, math).map_err(ShellError::Fonts)?);
        Ok(())
    }

    /// Pushes the accessibility updates of `output` and presents its
    /// frames. A frame for a surface whose buffer is presented and not
    /// released is not presented: its damage joins the surface's pending
    /// region, which the next round after the release draws again. When a
    /// frame fails to present, its damage and that of the frames after it
    /// join the pending regions of their surfaces before the error
    /// returns, so that the next round draws them again. When a push
    /// fails, the next update of its surface and of the surfaces of the
    /// updates after it holds the whole tree, and every frame joins the
    /// pending region of its surface before the error returns.
    fn deliver<P: Platform>(
        &mut self,
        platform: &mut P,
        output: &Output,
    ) -> Result<(), ShellError> {
        for (index, (surface, update)) in output.accessibility.iter().enumerate() {
            if let Err(error) = platform.update(*surface, update.clone()) {
                for (surface, _) in output.accessibility.get(index..).unwrap_or(&[]) {
                    self.runtime.push_failed(*surface);
                }
                for (surface, _, damage) in &output.frames {
                    self.defer(*surface, damage);
                }
                return Err(error.into());
            }
        }
        for (index, (surface, list, damage)) in output.frames.iter().enumerate() {
            if self
                .surfaces
                .get(surface)
                .is_some_and(|known| known.presented)
            {
                self.defer(*surface, damage);
                continue;
            }
            let inside = self.inside_buffer(*surface, damage);
            if let Err(error) = self.present_frame(platform, *surface, list, &inside) {
                for (surface, _, damage) in output.frames.get(index..).unwrap_or(&[]) {
                    self.defer(*surface, damage);
                }
                return Err(error);
            }
            // The frame drew the pending region too.
            if let Some(known) = self.surfaces.get_mut(surface) {
                known.pending = None;
            }
        }
        Ok(())
    }

    /// The part of `damage`, a region of a frame of `surface`, inside the
    /// surface's buffer, which may be smaller than the surface. When nothing
    /// is left, 1 pixel: a frame ends in one presentation all the same.
    fn inside_buffer(&self, surface: SurfaceId, damage: &Damage) -> Damage {
        // Without a previous frame the buffer is drawn whole.
        let known = self.surfaces.get(&surface);
        let Some(frame) = known.and_then(|known| known.frame.as_ref()) else {
            return *damage;
        };
        let mut inside = cut(damage, frame.desc());
        if inside.is_empty() {
            inside.add(0, 0, 1, 1);
        }
        inside
    }

    /// Joins `damage` to the pending region of `surface`, at most 16
    /// rectangles and beyond them their bounding rectangle.
    fn defer(&mut self, surface: SurfaceId, damage: &Damage) {
        let known = self.surfaces.entry(surface).or_default();
        match &mut known.pending {
            Some(pending) => {
                for rect in damage.rects() {
                    pending.add(rect.x(), rect.y(), rect.width(), rect.height());
                }
            }
            None => known.pending = Some(*damage),
        }
    }

    /// Presents `list` on `surface` inside `damage`, and returns the work
    /// of drawing it.
    ///
    /// The shell keeps a previous frame for each surface, a tightly packed
    /// `Rgba8Premul` buffer of the size of the surface's buffer. It draws
    /// `list` into that frame inside `damage` with `kosmo-render`'s
    /// rasterizer, converts the rectangles of `damage` into the buffer that
    /// `Presenter::buffer` hands out with
    /// [`RenderTarget::convert_into`], and presents them. The first frame
    /// of a surface, and the first after a `Configure` with a new size or a
    /// buffer of another size, starts as transparent black and is drawn,
    /// converted and presented whole, whatever `damage` holds, so that the
    /// buffer is the conversion of the frame, with X of `Xrgb8888` always
    /// `0xFF`. Until a wait returns `Released` for the surface, it is not
    /// presented again.
    ///
    /// Before it asks for the buffer, the shell prepares the coverage masks
    /// of the glyph runs of `list` in the glyph cache of its font set, as
    /// one frame of the cache, and the rasterizer draws the glyphs from the
    /// cache. Before a round has fetched the fonts, the shell has no font
    /// set, and glyph runs fail with a missing glyph. The frames of rounds
    /// lay their text out with the shell's font set; a frame that a driver
    /// builds from text laid out with a font set of its own matches the
    /// glyph cache only when that font set holds the same fonts in the
    /// same places. An empty `damage` presents nothing, prepares nothing
    /// and returns no work.
    ///
    /// The rounds do not know what `list` drew. So the next frame that a
    /// round gives for `surface`, once something asks for one, is whole;
    /// this call asks for none.
    ///
    /// # Errors
    ///
    /// [`PlatformError::Busy`] for a buffer presented and not released, and
    /// [`ShellError::Glyphs`] for glyph runs that the glyph cache cannot
    /// prepare, both before anything changes; the errors of `buffer` and
    /// `present`; and [`ShellError::Render`], [`ShellError::Convert`] and
    /// [`ShellError::FrameTooLarge`]. After an error of `buffer`, of the
    /// frame, of the rasterizer or of the conversion of a new frame, the
    /// frame and the buffer are as they were; after a later error, the
    /// frame holds the drawing.
    pub fn present<P: Presenter>(
        &mut self,
        platform: &mut P,
        surface: SurfaceId,
        list: &DisplayList,
        damage: &Damage,
    ) -> Result<WorkCount, ShellError> {
        if damage.is_empty() {
            return Ok(WorkCount::default());
        }
        if self
            .surfaces
            .get(&surface)
            .is_some_and(|known| known.presented)
        {
            return Err(PlatformError::Busy.into());
        }
        self.runtime.drew_foreign(surface);
        self.present_frame(platform, surface, list, damage)
    }

    /// Presents `list` on `surface` inside `damage`, as [`Shell::present`]
    /// states, for a `damage` that is not empty and a buffer that is not
    /// presented.
    fn present_frame<P: Presenter>(
        &mut self,
        platform: &mut P,
        surface: SurfaceId,
        list: &DisplayList,
        damage: &Damage,
    ) -> Result<WorkCount, ShellError> {
        if let Some(fonts) = &mut self.fonts {
            let _prepared = fonts
                .prepare(list, &mut self.rasterizer)
                .map_err(ShellError::Glyphs)?;
            #[cfg(feature = "call-probes")]
            {
                self.glyph_counts.filled = self
                    .glyph_counts
                    .filled
                    .saturating_add(_prepared.filled as u64);
                self.glyph_counts.evicted = self
                    .glyph_counts
                    .evicted
                    .saturating_add(_prepared.evicted as u64);
            }
        }
        let buffer = platform.buffer(surface)?;
        let desc = buffer.desc;
        let known = self.surfaces.entry(surface).or_default();
        let mut fresh = None;
        // A new frame is drawn, converted and presented whole, so that the
        // buffer holds the conversion of the frame everywhere.
        let (frame, whole) = match known.frame.as_mut() {
            Some(frame)
                if frame.desc().width() == desc.width()
                    && frame.desc().height() == desc.height() =>
            {
                (frame, None)
            }
            _ => {
                let frame = fresh.insert(new_frame(desc)?);
                let whole = frame.whole();
                (frame, Some(whole))
            }
        };
        let rebased;
        let damage = match whole.as_ref() {
            Some(whole) => whole,
            None if frame.accepts(damage) => damage,
            None => {
                // Server `Configure` / `PopupConfigure` may clamp a surface's
                // logical size smaller than the platform's allocated buffer;
                // project damage rectangles into `frame.desc()` when every
                // rectangle still fits within the buffer.
                let fits = damage.rects().iter().all(|rect| {
                    u64::from(rect.x()) + u64::from(rect.width()) <= u64::from(frame.desc().width())
                        && u64::from(rect.y()) + u64::from(rect.height())
                            <= u64::from(frame.desc().height())
                });
                if fits {
                    rebased = cut(damage, frame.desc());
                    &rebased
                } else {
                    damage
                }
            }
        };
        let glyphs: &dyn GlyphCoverage = match &self.fonts {
            Some(fonts) => fonts.glyphs(),
            None => &NoGlyphs,
        };
        let work = self
            .rasterizer
            .render(list, damage, glyphs, &ImageStore::EMPTY, frame)?;
        frame.convert_into(damage, desc, buffer.bytes)?;
        if let Some(fresh) = fresh {
            known.frame = Some(fresh);
        }
        platform.present(surface, damage.rects())?;
        #[cfg(feature = "call-probes")]
        {
            let entry = self.render_work.entry(surface).or_default();
            entry.rects = entry.rects.saturating_add(u64::from(work.rects));
            entry.commands = entry.commands.saturating_add(work.commands);
            entry.pixels = entry.pixels.saturating_add(work.pixels);
        }
        known.presented = true;
        known.skipped_tick = false;
        known.present_seq = known.present_seq.saturating_add(1);
        let commit_seq = known.present_seq;
        if let Some((target_time, interval_ns)) = known.pending_animated_draw.take() {
            self.frame_clock
                .record_animated_commit(surface, commit_seq, target_time, interval_ns);
        }
        Ok(work)
    }
}

/// The whole of a surface of `size` as a damage region of a frame of 4
/// bytes per pixel; `None` beyond the buffer limits.
fn whole(size: PixelSize) -> Option<Damage> {
    let stride = size.width().checked_mul(4)?;
    let desc = BufferDesc::new(
        size.width(),
        size.height(),
        stride,
        PixelFormat::Rgba8Premul,
    )
    .ok()?;
    let mut damage = Damage::new(desc);
    damage.add(0, 0, size.width(), size.height());
    Some(damage)
}

/// The part of `damage` inside a buffer of `desc`.
fn cut(damage: &Damage, desc: BufferDesc) -> Damage {
    let mut inside = Damage::new(desc);
    for rect in damage.rects() {
        inside.add(rect.x(), rect.y(), rect.width(), rect.height());
    }
    inside
}

/// A new previous frame for a buffer of `desc`: transparent black, tightly
/// packed `Rgba8Premul` of the same width and height.
fn new_frame(desc: BufferDesc) -> Result<RenderTarget, ShellError> {
    let tight = BufferDesc::new(
        desc.width(),
        desc.height(),
        desc.width().saturating_mul(4),
        PixelFormat::Rgba8Premul,
    )
    .map_err(|_| ShellError::FrameTooLarge)?;
    RenderTarget::new(tight).ok_or(ShellError::FrameTooLarge)
}

/// Why [`run`] returned.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitReason {
    /// A port returned [`PlatformError::Disconnected`]: the platform is
    /// gone. Applications of the first release do not request exit, so
    /// this is how they end.
    Disconnected,
    /// A font did not exist before the first round.
    MissingResource(ResourceId),
    /// The shell stopped with this error, of another kind.
    Failed(ShellError),
}

/// The exit status of [`run`]: why it returned, and what the platform's
/// `shutdown` returned. Exit codes exist only at the entry of a program,
/// which maps the status to one.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitStatus {
    /// Why the shell stopped.
    pub reason: ExitReason,
    /// What `shutdown` returned.
    pub shutdown: Result<(), PlatformError>,
}

impl ExitStatus {
    /// Constructs an [`ExitStatus`] from its stop reason and platform shutdown result.
    pub const fn new(reason: ExitReason, shutdown: Result<(), PlatformError>) -> Self {
        Self { reason, shutdown }
    }
}

/// Runs `app` with its execution port `port` on `platform`, creating its main
/// surface from `main` before the first round and destroying it before
/// calling `shutdown` once when the shell stops.
///
/// Before entering the round loop it calls `SurfacePort::create_surface` with
/// `main`; if creating the surface fails with
/// [`PlatformError::Disconnected`] it shuts the platform down at once and
/// returns [`ExitReason::Disconnected`], and any other surface error shuts
/// down and returns [`ExitReason::Failed`] with [`ShellError::Platform`].
/// Before the first round it fetches the three fonts through
/// `ResourceProvider`, as [`Shell::run_round`] states; when one does not
/// exist, it destroys the main surface, shuts the platform down at once and
/// returns [`ExitReason::MissingResource`], and when the font set refuses
/// their bytes, [`ExitReason::Failed`] with [`ShellError::Fonts`]. Then it
/// runs rounds with [`Shell::run_round`], each waiting with the
/// [`Shell::next_deadline`] that the round before left. When a port returns
/// [`PlatformError::Disconnected`] it returns
/// [`ExitReason::Disconnected`]; any other error ends it with
/// [`ExitReason::Failed`]. On exit from the loop it destroys the main
/// surface with `SurfacePort::destroy_surface` (ignoring any error such as
/// [`PlatformError::Disconnected`]) immediately before `platform.shutdown()`.
/// `run` runs on the thread that calls it and creates no threads. With a
/// backend that never blocks, such as the headless backend, a wait without
/// events returns at once, so `run` keeps running rounds until the platform
/// disconnects; a driver of such a backend runs rounds with
/// [`Shell::run_round`] instead.
pub fn run<P: Platform, A: App>(
    platform: &mut P,
    app: A,
    port: A::Port,
    main: SurfaceRequest,
) -> ExitStatus {
    let mut surface = match platform.create_surface(main) {
        Ok(surface) => surface,
        Err(PlatformError::Disconnected) => {
            return ExitStatus {
                reason: ExitReason::Disconnected,
                shutdown: platform.shutdown(),
            };
        }
        Err(error) => {
            return ExitStatus {
                reason: ExitReason::Failed(ShellError::Platform(error)),
                shutdown: platform.shutdown(),
            };
        }
    };
    let mut shell = Shell::new(app, port);
    let reason = loop {
        let deadline = shell.next_deadline();
        match shell.run_round(platform, deadline) {
            Ok(end) => {
                if end.lost_surfaces.iter().any(|&(lost, _)| lost == surface) {
                    let _ = platform.destroy_surface(surface);
                    match platform.create_surface(main) {
                        Ok(rebuilt) => {
                            surface = rebuilt;
                        }
                        Err(PlatformError::Disconnected) => {
                            break ExitReason::Disconnected;
                        }
                        Err(error) => {
                            break ExitReason::Failed(ShellError::Platform(error));
                        }
                    }
                }
            }
            Err(ShellError::Platform(PlatformError::Disconnected)) => {
                break ExitReason::Disconnected;
            }
            Err(ShellError::MissingResource(id)) => break ExitReason::MissingResource(id),
            Err(error) => break ExitReason::Failed(error),
        }
    };
    let _ = platform.destroy_surface(surface);
    ExitStatus {
        reason,
        shutdown: platform.shutdown(),
    }
}

#[cfg(test)]
mod tests;
