//! Event scripts of the formula editing control: the driver that the
//! script runner of `kosmo-testkit` drives, which runs the application in
//! the shell of `kosmo-ui` on the headless backend, and the runs of the
//! scripts in `tests/scripts/`.
//!
//! Each script is a `kosmo-script 1` file whose key lines give key
//! meanings and end with one checkpoint. The view model record of the
//! application is its line, its cursor, its source version and the number
//! of the edits that it applied.

use std::collections::BTreeMap;
use std::path::Path;

use kosmo_backend_headless::HeadlessBackend;
use kosmo_math_controls::PanelEntry;
use kosmo_math_model::EditBuffer;
use kosmo_platform::{PixelSize, PlatformCaps, ResourceId, Stamp, SurfaceId, WaitEnd};
use kosmo_render::DisplayList;
use kosmo_testkit::script::{Driver, Record, Script};
use kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
use kosmo_types::{MonoTime, PixelFormat};
use kosmo_ui::Shell;

use super::{Calc, Checked, MATH_BYTES, MONO_BYTES, NoJobs, SANS_BYTES, place_of_list, text_of};

/// The main surface of a script on a new headless backend, which numbers
/// its surfaces from 1.
pub const MAIN: SurfaceId = SurfaceId::new(1);

/// The directory of the scripts.
pub const SCRIPTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/scripts");

/// The driver of the application for the script runner.
pub struct LineDriver {
    pub shell: Shell<Calc>,
    /// The event handling record of every round so far.
    pub record: Vec<String>,
    /// The display list of the latest frame of the main surface.
    latest: Option<DisplayList>,
}

impl LineDriver {
    /// A driver of the application over `line`.
    pub fn over(line: EditBuffer) -> LineDriver {
        LineDriver {
            shell: Shell::new(Calc::over(line), NoJobs),
            record: Vec::new(),
            latest: None,
        }
    }

    /// The lines of the event handling record about key presses.
    pub fn presses(&self) -> Vec<&str> {
        self.record
            .iter()
            .filter(|line| line.starts_with("key ") && line.contains(" press "))
            .map(String::as_str)
            .collect()
    }
}

impl Driver<HeadlessBackend> for LineDriver {
    type Error = String;

    fn round(&mut self, platform: &mut HeadlessBackend) -> Result<WaitEnd, String> {
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(platform, deadline)
            .map_err(|error| error.to_string())?;
        let place = place_of_list(self.shell.runtime());
        self.shell.app_mut().tell_panel(place);
        self.record
            .extend(end.output.record.lines().iter().cloned());
        for (surface, list, _) in &end.output.frames {
            if *surface == MAIN {
                self.latest = Some(list.clone());
            }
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
        let app = self.shell.app();
        out.extend([
            format!("line {:?}", text_of(&app.line)),
            format!("cursor {}", app.line.cursor_path()),
            format!("version {}", app.line.version().get()),
            format!("edits {}", app.edits.len()),
        ]);
        if let Some(panel) = &app.panel {
            let selected = panel.selected().map(PanelEntry::title);
            out.extend([
                format!("query {:?}", panel.query().text()),
                format!("matches {} selected {selected:?}", panel.matches().len()),
            ]);
        }
    }

    fn display(&self, surface: SurfaceId, out: &mut String) {
        if surface == MAIN
            && let Some(list) = &self.latest
        {
            out.push_str(&list.text());
        }
    }
}

/// A headless backend for an output of `output` in `Xrgb8888`, with the three
/// fonts of `kosmo-text` from its asset directory as resources, which the
/// shell fetches before its first round.
fn backend(output: PixelSize) -> HeadlessBackend {
    let caps = PlatformCaps::new(vec![PixelFormat::Xrgb8888], output);
    let fonts = BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
        (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
    ]);
    HeadlessBackend::new(caps, fonts)
}

/// Runs the script `name` of the script directory on a new headless
/// backend with the application over `line`, and returns the driver after
/// the run and the record of its checkpoints.
pub fn run(name: &str, line: EditBuffer) -> Checked<(LineDriver, Record)> {
    let path = format!("{SCRIPTS}/{name}.script");
    let script = Script::read(Path::new(&path)).map_err(|error| error.to_string())?;
    let mut driver = LineDriver::over(line);
    let record = script
        .run(&mut backend(script.header().size), &mut driver)
        .map_err(|error| error.to_string())?;
    Ok((driver, record))
}

/// Runs the script `name` twice, each time on a new backend with the
/// application over a new empty line, and checks that the two records are
/// the same byte for byte; returns the driver of the first run.
pub fn run_twice(name: &str) -> Checked<LineDriver> {
    let (driver, first) = run(name, EditBuffer::new())?;
    let (_, second) = run(name, EditBuffer::new())?;
    if first.text() != second.text() {
        return Err(format!(
            "two runs of {name} wrote different records:\n{}\n{}",
            first.text(),
            second.text()
        ));
    }
    Ok(driver)
}
