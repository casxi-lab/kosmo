//! The calculator on the headless backend: the backend with its resources,
//! the main surface and the rounds that run it until it is idle.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_platform::{
    PixelSize, Platform, PlatformCaps, ResourceId, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_text::{MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_sdk::kosmo_types::PixelFormat;
use kosmo_sdk::kosmo_ui::{Shell, ShellError};

use crate::app::Calculator;

/// The width of the calculator's main surface in pixels.
pub const SURFACE_WIDTH: u32 = 480;

/// The height of the calculator's main surface in pixels.
pub const SURFACE_HEIGHT: u32 = 200;

/// The pixel format of the buffer of the calculator's main surface.
pub const SURFACE_FORMAT: PixelFormat = PixelFormat::Xrgb8888;

/// The most rounds that [`run_to_idle`] runs: 65,536, as many as the
/// script runner of `kosmo-testkit` runs for one line of a script.
pub const MAX_ROUNDS: usize = 65_536;

/// The resources of a backend for the calculator: the bytes of the two
/// fonts of `kosmo-text`, which its constants embed, named by their files
/// in its asset manifest, as the shell fetches them before its first round.
pub fn resources() -> BTreeMap<ResourceId, Vec<u8>> {
    BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
    ])
}

/// A headless backend for the calculator: an output of the size of the
/// main surface, the pixel format [`SURFACE_FORMAT`] and the
/// [`resources`]. `None` only if the size were not a valid pixel size.
pub fn headless_backend() -> Option<HeadlessBackend> {
    let output = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT)?;
    let caps = PlatformCaps::new(vec![SURFACE_FORMAT], output);
    Some(HeadlessBackend::new(caps, resources()))
}

/// The request of the calculator's main surface: the role `Main`, the
/// size [`SURFACE_WIDTH`] by [`SURFACE_HEIGHT`] and the format
/// [`SURFACE_FORMAT`]. `None` only if the size were not a valid pixel size.
pub fn main_surface() -> Option<SurfaceRequest> {
    Some(SurfaceRequest {
        role: SurfaceRole::Main,
        size: PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT)?,
        format: SURFACE_FORMAT,
    })
}

/// Why [`run_to_idle`] stopped before the calculator was idle.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotIdle {
    /// A round failed with this error.
    Failed(ShellError),
    /// The calculator was not idle after [`MAX_ROUNDS`] rounds.
    TooManyRounds,
}

impl fmt::Display for NotIdle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotIdle::Failed(error) => write!(f, "a round failed: {error}"),
            NotIdle::TooManyRounds => {
                write!(f, "the calculator was not idle after {MAX_ROUNDS} rounds")
            }
        }
    }
}

impl Error for NotIdle {}

/// Runs rounds of `shell` on `platform` through the single-round entry,
/// each with the shell's deadline, until the calculator is idle.
///
/// The calculator is idle when a round that starts with no receipt
/// waiting and no deadline due finds no platform event, its wait returning
/// `Idle`, and leaves no receipt waiting, no deadline due and no job
/// accepted through the execution port whose terminal state has not been
/// taken. Only a driver advances the clock of the headless backend, and
/// this function does not, so a deadline in the future is never due here.
///
/// It is only for a calculator with no job running on a thread, as when
/// `kosmo calc` runs it: that subcommand submits no job. The rounds do not
/// wait for a job, and the wait of the headless backend never blocks, so
/// while a job of the host stub runs on its worker thread, each round ends
/// at once with the calculator not idle, and the rounds go on until the
/// job ends or [`MAX_ROUNDS`] have run, depending on how fast the thread
/// is.
///
/// # Errors
///
/// [`NotIdle::Failed`] with the error of a round, and
/// [`NotIdle::TooManyRounds`] when the calculator is not idle after
/// [`MAX_ROUNDS`] rounds.
pub fn run_to_idle<B: JobBackend, P: Platform>(
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
) -> Result<(), NotIdle> {
    for _ in 0..MAX_ROUNDS {
        let quiet = !shell.has_receipts() && !due(shell, platform);
        let deadline = shell.next_deadline();
        let end = shell
            .run_round(platform, deadline)
            .map_err(NotIdle::Failed)?;
        let done = !shell.has_receipts() && !due(shell, platform) && shell.port().unfinished() == 0;
        if quiet && end.wait == WaitEnd::Idle && done {
            return Ok(());
        }
    }
    Err(NotIdle::TooManyRounds)
}

/// Whether the shell's deadline is not later than the platform's clock.
fn due<B: JobBackend, P: Platform>(shell: &Shell<Calculator<B>>, platform: &P) -> bool {
    shell
        .next_deadline()
        .is_some_and(|deadline| deadline <= platform.now())
}
