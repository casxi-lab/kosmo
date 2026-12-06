//! Internal platform window interface and deterministic stand-in double.
//!
//! All state above [`HostWindow`] is independent of host windowing toolkits so
//! device semantics, input normalization, and port conformance run without
//! opening real windows.

use std::collections::{BTreeMap, VecDeque};

use kosmo_server::ScanoutRect;
use kosmo_server_headless::PixelDigest;
use kosmo_types::{BufferDesc, HidUsage, PixelFormat};

/// Required disclaimer phrase stating that host preview windows do not match
/// target hardware timing, isolation, or power characteristics.
pub const PREVIEW_DISCLAIMER_FRAGMENT: &str = "does not represent device behavior";

/// Default preview window title carrying the preview disclaimer.
pub const DEFAULT_WINDOW_TITLE: &str = "kosmo (preview — does not represent device behavior)";

/// Returns whether `title` carries both the `"preview"` marker and the
/// required device-behavior disclaimer (ASCII case-insensitive).
pub fn has_preview_disclaimer(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.contains("preview") && lower.contains(PREVIEW_DISCLAIMER_FRAGMENT)
}

/// Opaque handle identifying a host preview window opened via [`HostWindow::open`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u64);

/// Validated creation parameters for a host preview window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    width: u32,
    height: u32,
    scale: u32,
    title: String,
}

impl WindowSpec {
    /// Builds a validated [`WindowSpec`].
    ///
    /// Rejects zero dimensions, `scale == 0`, physical pixel size overflow, or
    /// any title omitting the preview disclaimer.
    pub fn new(
        width: u32,
        height: u32,
        scale: u32,
        title: impl Into<String>,
    ) -> Result<Self, HostWindowError> {
        let title = title.into();
        if width == 0 || height == 0 || scale == 0 {
            return Err(HostWindowError::InvalidSpec);
        }
        if width.checked_mul(scale).is_none() || height.checked_mul(scale).is_none() {
            return Err(HostWindowError::InvalidSpec);
        }
        if !has_preview_disclaimer(&title) {
            return Err(HostWindowError::InvalidSpec);
        }
        Ok(Self {
            width,
            height,
            scale,
            title,
        })
    }

    /// Builds a [`WindowSpec`] using [`DEFAULT_WINDOW_TITLE`].
    pub fn preview(width: u32, height: u32, scale: u32) -> Result<Self, HostWindowError> {
        Self::new(width, height, scale, DEFAULT_WINDOW_TITLE)
    }

    /// Logical output width in kosmo pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Logical output height in kosmo pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Integer nearest-neighbor scale factor (`>= 1`).
    pub const fn scale(&self) -> u32 {
        self.scale
    }

    /// Physical host window width in pixels (`width * scale`).
    pub const fn physical_width(&self) -> u32 {
        self.width * self.scale
    }

    /// Physical host window height in pixels (`height * scale`).
    pub const fn physical_height(&self) -> u32 {
        self.height * self.scale
    }

    /// Window title carrying the preview disclaimer.
    pub fn title(&self) -> &str {
        &self.title
    }
}

/// Borrowed `Xrgb8888` frame handed to [`HostWindow::present`].
#[derive(Clone, Copy, Debug)]
pub struct HostFrame<'a> {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row stride in bytes (`>= width * 4`).
    pub stride: u32,
    /// Raw `Xrgb8888` (`[B, G, R, X]`) pixel bytes.
    pub pixels: &'a [u8],
    /// Damage rectangles in output pixel coordinates.
    pub damage: &'a [ScanoutRect],
}

/// Host event delivered from below [`HostWindow`] into the nested backend.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostEvent {
    /// Physical key transition translated to a USB HID usage.
    Key {
        /// Physical HID usage.
        usage: HidUsage,
        /// `true` for key press, `false` for key release.
        down: bool,
        /// `true` when the host OS flagged this press as an auto-repeat.
        host_repeat: bool,
    },
    /// Host preview window lost keyboard focus.
    FocusLost,
    /// Host preview window gained keyboard focus.
    FocusGained,
    /// User or window manager requested closing the preview window.
    CloseRequested,
}

/// Error returned by [`HostWindow`] operations.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostWindowError {
    /// Window specification has invalid dimensions, scale, or missing disclaimer.
    InvalidSpec,
    /// Window identifier is unknown.
    UnknownWindow,
    /// Window has already been closed.
    Closed,
    /// Presented frame dimensions, stride, or slice length are invalid.
    InvalidFrame,
    /// Underlying host windowing backend failed.
    BackendFailed,
}

/// Internal platform window interface isolating windowing toolkits from the
/// nested display server device model.
pub trait HostWindow {
    /// Opens a host preview window matching `spec`.
    fn open(&mut self, spec: WindowSpec) -> Result<WindowId, HostWindowError>;

    /// Presents an `Xrgb8888` frame to `window`.
    fn present(&mut self, window: WindowId, frame: HostFrame<'_>) -> Result<(), HostWindowError>;

    /// Non-blockingly drains pending [`HostEvent`]s into `out`, returning the
    /// number appended.
    fn take_events(&mut self, out: &mut Vec<HostEvent>) -> usize;

    /// Closes an open preview window.
    fn close(&mut self, window: WindowId) -> Result<(), HostWindowError>;
}

/// Snapshot of a frame recorded by [`StandInWindow::present`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedFrame {
    /// Target window identifier.
    pub window: WindowId,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row stride in bytes.
    pub stride: u32,
    /// Copied `Xrgb8888` pixel bytes.
    pub pixels: Vec<u8>,
    /// Copied damage rectangles.
    pub damage: Vec<ScanoutRect>,
    /// Canonical SHA-256 digest of the presented `Xrgb8888` buffer.
    pub digest: PixelDigest,
}

/// Deterministic in-process [`HostWindow`] test double that never opens a
/// platform window.
#[derive(Clone, Debug)]
pub struct StandInWindow {
    next_id: u64,
    open_windows: BTreeMap<WindowId, WindowSpec>,
    closed_windows: Vec<WindowId>,
    presented: Vec<RecordedFrame>,
    events: VecDeque<HostEvent>,
    fail_open: Option<HostWindowError>,
    fail_present: Option<HostWindowError>,
    fail_close: Option<HostWindowError>,
}

impl StandInWindow {
    /// Creates an empty [`StandInWindow`].
    pub fn new() -> Self {
        Self {
            next_id: 1,
            open_windows: BTreeMap::new(),
            closed_windows: Vec::new(),
            presented: Vec::new(),
            events: VecDeque::new(),
            fail_open: None,
            fail_present: None,
            fail_close: None,
        }
    }

    /// Injects a single [`HostEvent`] to be returned by [`HostWindow::take_events`].
    pub fn push_event(&mut self, event: HostEvent) {
        self.events.push_back(event);
    }

    /// Injects multiple [`HostEvent`]s in order.
    pub fn push_events(&mut self, events: &[HostEvent]) {
        self.events.extend(events.iter().copied());
    }

    /// Configures an injected error for subsequent [`HostWindow::open`] calls.
    pub const fn set_fail_open(&mut self, err: Option<HostWindowError>) {
        self.fail_open = err;
    }

    /// Configures an injected error for subsequent [`HostWindow::present`] calls.
    pub const fn set_fail_present(&mut self, err: Option<HostWindowError>) {
        self.fail_present = err;
    }

    /// Configures an injected error for subsequent [`HostWindow::close`] calls.
    pub const fn set_fail_close(&mut self, err: Option<HostWindowError>) {
        self.fail_close = err;
    }

    /// Currently open windows and their validated specifications.
    pub const fn open_windows(&self) -> &BTreeMap<WindowId, WindowSpec> {
        &self.open_windows
    }

    /// Ordered history of closed window identifiers.
    pub fn closed_windows(&self) -> &[WindowId] {
        &self.closed_windows
    }

    /// Ordered history of presented frames.
    pub fn presented_frames(&self) -> &[RecordedFrame] {
        &self.presented
    }

    /// Most recent presented frame for `window`, if any.
    pub fn last_frame(&self, window: WindowId) -> Option<&RecordedFrame> {
        self.presented.iter().rev().find(|f| f.window == window)
    }

    /// Whether any injected [`HostEvent`]s are queued.
    pub fn has_pending_events(&self) -> bool {
        !self.events.is_empty()
    }
}

impl Default for StandInWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl HostWindow for StandInWindow {
    fn open(&mut self, spec: WindowSpec) -> Result<WindowId, HostWindowError> {
        if let Some(err) = self.fail_open {
            return Err(err);
        }
        let id = WindowId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.open_windows.insert(id, spec);
        Ok(id)
    }

    fn present(&mut self, window: WindowId, frame: HostFrame<'_>) -> Result<(), HostWindowError> {
        if let Some(err) = self.fail_present {
            return Err(err);
        }
        let Some(spec) = self.open_windows.get(&window) else {
            return if self.closed_windows.contains(&window) {
                Err(HostWindowError::Closed)
            } else {
                Err(HostWindowError::UnknownWindow)
            };
        };
        if frame.width != spec.width || frame.height != spec.height {
            return Err(HostWindowError::InvalidFrame);
        }
        let min_stride = frame
            .width
            .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
            .ok_or(HostWindowError::InvalidFrame)?;
        if frame.stride < min_stride {
            return Err(HostWindowError::InvalidFrame);
        }
        let byte_len = frame
            .stride
            .checked_mul(frame.height)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(HostWindowError::InvalidFrame)?;
        if frame.pixels.len() < byte_len {
            return Err(HostWindowError::InvalidFrame);
        }
        let desc = BufferDesc::new(
            frame.width,
            frame.height,
            frame.stride,
            PixelFormat::Xrgb8888,
        )
        .map_err(|_| HostWindowError::InvalidFrame)?;
        let frame_bytes = frame
            .pixels
            .get(..byte_len)
            .ok_or(HostWindowError::InvalidFrame)?;
        let digest = PixelDigest::of(desc, frame_bytes).ok_or(HostWindowError::InvalidFrame)?;
        self.presented.push(RecordedFrame {
            window,
            width: frame.width,
            height: frame.height,
            stride: frame.stride,
            pixels: frame_bytes.to_vec(),
            damage: frame.damage.to_vec(),
            digest,
        });
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<HostEvent>) -> usize {
        let mut count = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            count += 1;
        }
        count
    }

    fn close(&mut self, window: WindowId) -> Result<(), HostWindowError> {
        if let Some(err) = self.fail_close {
            return Err(err);
        }
        if self.open_windows.remove(&window).is_some() {
            self.closed_windows.push(window);
            Ok(())
        } else if self.closed_windows.contains(&window) {
            Err(HostWindowError::Closed)
        } else {
            Err(HostWindowError::UnknownWindow)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_spec_enforces_preview_disclaimer_and_positive_bounds() {
        let ok = WindowSpec::preview(800, 480, 2).unwrap();
        assert_eq!(ok.width(), 800);
        assert_eq!(ok.height(), 480);
        assert_eq!(ok.scale(), 2);
        assert_eq!(ok.physical_width(), 1600);
        assert_eq!(ok.physical_height(), 960);
        assert!(has_preview_disclaimer(ok.title()));

        assert_eq!(
            WindowSpec::new(800, 480, 1, "kosmo"),
            Err(HostWindowError::InvalidSpec)
        );
        assert_eq!(
            WindowSpec::new(800, 480, 1, "kosmo preview"),
            Err(HostWindowError::InvalidSpec)
        );
        assert_eq!(
            WindowSpec::new(800, 480, 1, "kosmo does not represent device behavior"),
            Err(HostWindowError::InvalidSpec)
        );
        assert_eq!(
            WindowSpec::preview(0, 480, 1),
            Err(HostWindowError::InvalidSpec)
        );
        assert_eq!(
            WindowSpec::preview(800, 0, 1),
            Err(HostWindowError::InvalidSpec)
        );
        assert_eq!(
            WindowSpec::preview(800, 480, 0),
            Err(HostWindowError::InvalidSpec)
        );
        assert_eq!(
            WindowSpec::preview(u32::MAX, 1, 2),
            Err(HostWindowError::InvalidSpec)
        );
    }

    #[test]
    fn stand_in_window_tracks_lifecycle_frames_and_errors() {
        let mut win = StandInWindow::new();
        let spec = WindowSpec::preview(2, 1, 1).unwrap();
        let id = win.open(spec).unwrap();
        assert_eq!(win.open_windows().len(), 1);

        let pixels = [0x10, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF];
        let damage = [ScanoutRect::new(0, 0, 2, 1)];
        win.present(
            id,
            HostFrame {
                width: 2,
                height: 1,
                stride: 8,
                pixels: &pixels,
                damage: &damage,
            },
        )
        .unwrap();
        assert_eq!(win.presented_frames().len(), 1);
        let rec = win.last_frame(id).unwrap();
        assert_eq!(rec.pixels, pixels);
        assert_eq!(rec.damage, damage);

        // Wrong dimensions rejected.
        assert_eq!(
            win.present(
                id,
                HostFrame {
                    width: 4,
                    height: 1,
                    stride: 16,
                    pixels: &[0; 16],
                    damage: &[],
                }
            ),
            Err(HostWindowError::InvalidFrame)
        );

        // Injected failure propagates.
        win.set_fail_present(Some(HostWindowError::BackendFailed));
        assert_eq!(
            win.present(
                id,
                HostFrame {
                    width: 2,
                    height: 1,
                    stride: 8,
                    pixels: &pixels,
                    damage: &damage,
                }
            ),
            Err(HostWindowError::BackendFailed)
        );
        win.set_fail_present(None);

        win.close(id).unwrap();
        assert!(win.open_windows().is_empty());
        assert_eq!(win.closed_windows(), &[id]);
        assert_eq!(win.close(id), Err(HostWindowError::Closed));
        assert_eq!(win.close(WindowId(99)), Err(HostWindowError::UnknownWindow));
    }

    #[test]
    fn stand_in_window_default_matches_new_initial_window_id() {
        let mut from_new = StandInWindow::new();
        let mut from_default = StandInWindow::default();
        let spec = WindowSpec::preview(4, 2, 1).unwrap();
        assert_eq!(from_new.open(spec.clone()).unwrap(), WindowId(1));
        assert_eq!(from_default.open(spec).unwrap(), WindowId(1));
    }
}
