//! The driver of the calculator for the script runner of `kosmo-testkit`.
//!
//! The driver runs the calculator of `kosmo-calc` in the shell of the
//! framework on the headless backend that `kosmo_calc::headless_backend`
//! builds, with the three fonts of `kosmo-text` as its resources. Its
//! execution port is the job layer with the controllable backend of
//! `kosmo-jobs`: the test gives each job, by its submission order, a plan
//! with the report of its request and the gates at which it waits, and a
//! release plan, each step of which releases a gate of a job once the event
//! handling record holds a number of key events. Neither plan looks at
//! virtual time, so a script holds only its input. When it releases a
//! step, the driver notes how many key events had been handled and the
//! gate at which the job waited.
//!
//! Around each round that delivers job reports to the calculator, the
//! driver keeps the current line of the Scratchpad from before and after
//! the round, which `Delivery::kept_the_line` compares, so that a test can
//! check that a result never changes the line or its cursor. It keeps the
//! accessibility tree of the main surface from before and after such a
//! round too, and each tree that a round leaves on the backend, so that a
//! test can query them by role and name and check every node of every
//! tree. The driver only keeps the trees: it queries none.
//!
//! The driver keeps the display list of the latest frame of the main
//! surface. A frame that the shell could not present, because the buffer
//! was not released yet, is drawn again and presented by a later round, so
//! at a checkpoint, where the framework is idle, the latest frame is the
//! one presented last.

#![allow(
    dead_code,
    reason = "each test file that uses the driver uses a part of it"
)]

use std::collections::BTreeSet;

use kosmo_calc::{Calculator, Jobs, headless_backend};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, Rejected, RequestReport,
};
use kosmo_sdk::kosmo_math_model::EditBuffer;
use kosmo_sdk::kosmo_platform::{AccessibilityTree, PlatformTestHooks, Stamp, SurfaceId, WaitEnd};
use kosmo_sdk::kosmo_render::DisplayList;
use kosmo_sdk::kosmo_scratchpad::GroupId;
use kosmo_sdk::kosmo_testkit::script::Driver;
use kosmo_sdk::kosmo_types::MonoTime;
use kosmo_sdk::kosmo_ui::Shell;

/// The main surface of a script on a new headless backend, which numbers
/// its surfaces from 1.
pub const MAIN: SurfaceId = SurfaceId::new(1);

/// The output line of kalyx 0.2.0 for the derivative of `x^2` with respect
/// to `x` at the source version 3, as the tests of the Scratchpad record it.
pub const OLD_LINE: &str = "value\t3\t0\t0\t2*x";

/// The output line of kalyx 0.2.0 for the derivative of `x^3` with respect
/// to `x` at the source version 5, as the tests of the Scratchpad record it.
pub const NEW_LINE: &str = "value\t5\t0\t0\t3*x^2";

/// The calculator over the controllable backend.
pub type Calc = Calculator<ControllableBackend>;

/// A headless backend for the calculator, with the output size and the
/// pixel format of its main surface and the three fonts as its resources.
pub fn backend() -> Result<HeadlessBackend, String> {
    headless_backend().ok_or_else(|| "the headless backend was not built".to_string())
}

/// The plan of a job whose one request reports `line`, an output line of
/// kalyx that holds a value, with a line feed added and the versions that
/// the line records echoed. The job does not wait unless the caller adds
/// gates to the plan.
pub fn reporting(line: &str) -> Result<Plan, String> {
    let fields: Vec<&str> = line.split('\t').collect();
    let version = |at: usize| {
        fields
            .get(at)
            .and_then(|field| field.parse::<u64>().ok())
            .ok_or_else(|| format!("{line:?} has no version in field {at}"))
    };
    let echoed = EchoedVersions::new(version(1)?, version(2)?, version(3)?);
    let report = RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(format!("{line}\n").into_bytes()),
        echoed,
    );
    Ok(Plan::new().request(report))
}

/// A step of a release plan: release `gate` of the job of submission order
/// `job` once the event handling record holds `keys` key events.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub job: usize,
    pub gate: Gate,
    pub keys: usize,
}

/// When the driver released a step of a release plan: the number of key
/// events that the event handling record held, and the gate at which the
/// job waited then, `None` if it waited at none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Released {
    pub keys: usize,
    pub waiting: Option<Gate>,
}

/// A round that delivered job reports to the calculator: the history entries
/// that took the outcome of their exact job in it, the current line of the
/// Scratchpad before and after it, and the accessibility tree that the
/// backend kept for the main surface before and after it, `None` before the
/// first update of the tree.
#[derive(Clone, Debug)]
pub struct Delivery {
    pub entries: Vec<GroupId>,
    pub before: EditBuffer,
    pub after: EditBuffer,
    pub tree_before: Option<AccessibilityTree>,
    pub tree_after: Option<AccessibilityTree>,
}

impl Delivery {
    /// Whether the round left the current line as it was: its items, its
    /// cursor and its versions equal those before the round.
    pub fn kept_the_line(&self) -> bool {
        self.after == self.before
    }
}

/// The accessibility tree that `platform` kept for the main surface, `None`
/// before its first update.
///
/// # Errors
///
/// The error of the test hook, which has no tree for a surface that does
/// not exist.
fn main_tree(platform: &HeadlessBackend) -> Result<Option<AccessibilityTree>, String> {
    platform
        .a11y_tree(MAIN)
        .map(Option::<&AccessibilityTree>::cloned)
        .map_err(|error| error.to_string())
}

/// The clock of the job layer. The job layer reads it only for a time
/// limit, and the calculator's submissions have none, so it is never read.
struct NoTimeLimits;

impl JobClock for NoTimeLimits {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(NoTimeLimits)
    }
}

/// The driver of the calculator for the script runner.
pub struct CalcDriver {
    shell: Shell<Calc>,
    /// Each step of the release plan with the number of key events that
    /// the event handling record held when the driver released it and the
    /// gate at which the job waited then, `None` before it did.
    release: Vec<(Step, Option<Released>)>,
    /// The key events of the event handling record so far.
    keys: usize,
    /// The reports of the backend that the job layer had when the latest
    /// round started, all of which that round applied.
    applied: usize,
    /// The display list of the latest frame of the main surface.
    latest: Option<DisplayList>,
    /// The rounds that delivered job reports, in order.
    deliveries: Vec<Delivery>,
    /// Each accessibility tree of the main surface that a round left on
    /// the backend, in order, without the tree of a round that left it as
    /// it was.
    trees: Vec<AccessibilityTree>,
}

impl CalcDriver {
    /// A driver of a new calculator whose jobs run as `plans` say, by
    /// submission order, released as `release` says.
    ///
    /// # Errors
    ///
    /// The refusal of the job layer when it opens no session.
    pub fn new(plans: Vec<Plan>, release: Vec<Step>) -> Result<CalcDriver, Rejected> {
        let mut backend = ControllableBackend::new();
        for (order, plan) in plans.into_iter().enumerate() {
            backend.plan(order, plan);
        }
        let jobs = Jobs::new(JobLayer::new(backend, Box::new(NoTimeLimits)))?;
        Ok(CalcDriver {
            shell: Shell::new(Calculator::new(jobs.session()), jobs),
            release: release.into_iter().map(|step| (step, None)).collect(),
            keys: 0,
            applied: 0,
            latest: None,
            deliveries: Vec::new(),
            trees: Vec::new(),
        })
    }

    /// The calculator.
    pub fn app(&self) -> &Calc {
        self.shell.app()
    }

    /// The job layer with the controllable backend.
    pub fn layer(&self) -> &JobLayer<ControllableBackend> {
        self.shell.port().layer()
    }

    /// For each step of the release plan, in its order, the number of key
    /// events that the event handling record held when the driver released
    /// it and the gate at which the job waited then, or `None` if it did
    /// not.
    pub fn releases(&self) -> Vec<Option<Released>> {
        self.release.iter().map(|(_, at)| *at).collect()
    }

    /// The rounds that delivered job reports, in order.
    pub fn deliveries(&self) -> &[Delivery] {
        &self.deliveries
    }

    /// Each accessibility tree of the main surface that a round left on
    /// the backend, in order, without repeating the tree of the round
    /// before. The backend changes the tree only when a round pushes an
    /// update, so the tree at each checkpoint is among them, the last one
    /// being the tree at the end of the run.
    pub fn trees(&self) -> &[AccessibilityTree] {
        &self.trees
    }

    /// The history entries that hold the outcome of their exact job.
    fn ended(&self) -> BTreeSet<GroupId> {
        self.app()
            .scratchpad()
            .history()
            .iter()
            .filter(|entry| entry.outcome().is_some())
            .map(|entry| entry.id())
            .collect()
    }
}

impl Driver<HeadlessBackend> for CalcDriver {
    type Error = String;

    fn round(&mut self, platform: &mut HeadlessBackend) -> Result<WaitEnd, String> {
        // The round takes every report that the backend has made so far.
        self.applied = self.layer().backend().sent().len();
        let before = self.app().scratchpad().line().clone();
        let tree_before = main_tree(platform)?;
        let ended = self.ended();
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(platform, deadline)
            .map_err(|error| error.to_string())?;
        let tree = main_tree(platform)?;
        let lines = end.output.record.lines();
        self.keys += lines.iter().filter(|line| line.starts_with("key ")).count();
        if lines.iter().any(|line| line.starts_with("report ")) {
            let entries = self.ended().difference(&ended).copied().collect();
            let after = self.app().scratchpad().line().clone();
            self.deliveries.push(Delivery {
                entries,
                before,
                after,
                tree_before,
                tree_after: tree.clone(),
            });
        }
        if let Some(tree) = tree
            && self.trees.last() != Some(&tree)
        {
            self.trees.push(tree);
        }
        for (surface, list, _) in &end.output.frames {
            if *surface == MAIN {
                self.latest = Some(list.clone());
            }
        }
        let keys = self.keys;
        let backend = self.shell.port_mut().layer_mut().controllable();
        for (step, at) in &mut self.release {
            if at.is_none() && keys >= step.keys && backend.received() > step.job {
                let waiting = backend.waiting_at(step.job);
                backend.release(step.job, step.gate);
                *at = Some(Released { keys, waiting });
            }
        }
        Ok(end.wait)
    }

    fn pending(&self) -> bool {
        self.shell.has_receipts() || self.layer().backend().sent().len() > self.applied
    }

    fn next_deadline(&self) -> Option<MonoTime> {
        self.shell.next_deadline()
    }

    fn focus_stamp(&self, surface: SurfaceId) -> Option<Stamp> {
        self.shell.runtime().focus(surface).map(|(stamp, _)| stamp)
    }

    fn view(&self, out: &mut Vec<String>) {
        out.extend(self.shell.app().record());
    }

    fn display(&self, surface: SurfaceId, out: &mut String) {
        if surface == MAIN
            && let Some(list) = &self.latest
        {
            out.push_str(&list.text());
        }
    }
}
