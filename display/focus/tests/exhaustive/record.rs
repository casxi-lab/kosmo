//! What one step shows: the outcome with its outputs, and the observable
//! state after it, as values of the scope's own names. The core's outcomes
//! and states are read into these values, the reference model gives them
//! directly, and the two are compared; the vectors hold their tokens.
//!
//! Tokens use only the names of inputs, outputs and the scope, never
//! Rust's `Debug` form of a type. Each token is a word of lowercase
//! letters, digits and `-`, or several such words joined with `:`, `/`,
//! `+` or `;`; the grammar is in the documentation of the functions that
//! write them.

use kosmo_focus::{
    DropReason, Focus, Outcome, Output, Rejection, SessionKey, Stamp, StopScope, ViewKey,
};
use kosmo_types::{HidUsage, KeyAction, KeyState};

use crate::{Checked, KEY_USAGES, SESSIONS, STOP, SYSTEM, VIEWS};

/// A key of the scope, by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Usage {
    /// The ordinary key `k<index>`.
    Key(usize),
    /// The stop key, `stop`.
    Stop,
    /// The system key, `sys`.
    System,
}

/// The action of a delivered key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Press,
    Release,
    Repeat,
    LongPress,
}

/// The edge of a device record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Press,
    Release,
}

/// An epoch and a generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamped {
    pub epoch: u64,
    pub generation: u64,
}

/// One output of an accepted input. Views and sessions are named by their
/// index: the view `v<i>` belongs to the session `s<i>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    SyntheticRelease {
        view: usize,
        usage: Usage,
        stamp: Stamped,
    },
    Leave {
        view: usize,
        stamp: Stamped,
    },
    Enter {
        view: usize,
        stamp: Stamped,
    },
    Key {
        view: usize,
        usage: Usage,
        act: Act,
        stamp: Stamped,
    },
    /// A stop decision for the session, for its jobs in focus.
    Stop {
        session: usize,
    },
    NoForeground,
    GlobalKey {
        usage: Usage,
        edge: Edge,
    },
    NotReserved,
}

/// The outcome of a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Accepted(Vec<Event>),
    /// A dropped key event, with the name of the reason.
    Dropped(&'static str),
    /// A rejected input, with the name of the reason.
    Rejected(&'static str),
}

/// The observable state: the holder, the generation, the pressed keys in
/// ascending order of usage and the foreground session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub holder: Option<usize>,
    pub generation: u64,
    pub pressed: Vec<Usage>,
    pub foreground: Option<usize>,
}

/// The token of a view of the scope: `v0`, `v1`, or `p0`.
pub fn view_token(view: usize) -> String {
    if view < SESSIONS {
        format!("v{view}")
    } else {
        format!("p{}", view - SESSIONS)
    }
}

/// The index of the view `view` of the scope.
pub fn view_index(view: ViewKey) -> Checked<usize> {
    usize::try_from(view.get())
        .ok()
        .filter(|index| *index < VIEWS)
        .ok_or_else(|| format!("the view {view:?} is not in the scope"))
}

/// The index of the session `session` of the scope.
pub fn session_index(session: SessionKey) -> Checked<usize> {
    usize::try_from(session.get())
        .ok()
        .filter(|index| *index < SESSIONS)
        .ok_or_else(|| format!("the session {session:?} is not in the scope"))
}

/// The key of the scope with the usage `usage`.
pub fn usage(usage: HidUsage) -> Checked<Usage> {
    if usage == STOP {
        return Ok(Usage::Stop);
    }
    if usage == SYSTEM {
        return Ok(Usage::System);
    }
    KEY_USAGES
        .iter()
        .position(|key| *key == usage)
        .map(Usage::Key)
        .ok_or_else(|| format!("the usage {usage:?} is not in the scope"))
}

fn stamped(stamp: Stamp) -> Stamped {
    Stamped {
        epoch: stamp.epoch.get(),
        generation: stamp.generation.get(),
    }
}

fn act(action: KeyAction) -> Checked<Act> {
    match action {
        KeyAction::Press => Ok(Act::Press),
        KeyAction::Release => Ok(Act::Release),
        KeyAction::Repeat => Ok(Act::Repeat),
        KeyAction::LongPress => Ok(Act::LongPress),
        other => Err(format!("the key action {other:?} is not in the scope")),
    }
}

fn edge(state: KeyState) -> Edge {
    match state {
        KeyState::Press => Edge::Press,
        KeyState::Release => Edge::Release,
    }
}

/// The name of a rejection: its variant's name in lowercase words joined
/// with `-`.
pub fn rejection_name(rejection: Rejection) -> &'static str {
    match rejection {
        Rejection::SessionKeyNotGreater => "session-key-not-greater",
        Rejection::SessionsFull => "sessions-full",
        Rejection::ViewKeyNotGreater => "view-key-not-greater",
        Rejection::ViewsFull => "views-full",
        Rejection::UnknownSession => "unknown-session",
        Rejection::UnknownView => "unknown-view",
        Rejection::RequesterNotFocused => "requester-not-focused",
        Rejection::GenerationNotCurrent => "generation-not-current",
        Rejection::TargetIsHolder => "target-is-holder",
        Rejection::GenerationExhausted => "generation-exhausted",
        Rejection::PressedKeysFull => "pressed-keys-full",
        Rejection::UnknownParent => "unknown-parent",
        Rejection::ParentSessionMismatch => "parent-session-mismatch",
        Rejection::PopupDepthExceeded => "popup-depth-exceeded",
    }
}

/// The name of the reason of a dropped key event, as [`rejection_name`].
pub fn drop_name(reason: DropReason) -> &'static str {
    match reason {
        DropReason::Reserved => "reserved",
        DropReason::NoHolder => "no-holder",
        DropReason::AlreadyPressed => "already-pressed",
        DropReason::NotPressed => "not-pressed",
    }
}

/// The output `output` of the core.
pub fn event(output: &Output) -> Checked<Event> {
    Ok(match *output {
        Output::SyntheticRelease {
            view,
            stamp,
            usage: key,
        } => Event::SyntheticRelease {
            view: view_index(view)?,
            usage: usage(key)?,
            stamp: stamped(stamp),
        },
        Output::Leave { view, stamp } => Event::Leave {
            view: view_index(view)?,
            stamp: stamped(stamp),
        },
        Output::Enter { view, stamp } => Event::Enter {
            view: view_index(view)?,
            stamp: stamped(stamp),
        },
        Output::Key { view, stamp, event } => Event::Key {
            view: view_index(view)?,
            usage: usage(event.usage)?,
            act: act(event.action)?,
            stamp: stamped(stamp),
        },
        Output::Stop(decision) => match decision.scope {
            StopScope::FocusedJobs => Event::Stop {
                session: session_index(decision.session)?,
            },
        },
        Output::NoForeground => Event::NoForeground,
        Output::GlobalKey { usage: key, state } => Event::GlobalKey {
            usage: usage(key)?,
            edge: edge(state),
        },
        Output::NotReserved => Event::NotReserved,
    })
}

/// The outcome `outcome` of the core.
pub fn seen(outcome: &Outcome) -> Checked<Seen> {
    Ok(match outcome {
        Outcome::Accepted(outputs) => {
            Seen::Accepted(outputs.iter().map(event).collect::<Checked<_>>()?)
        }
        Outcome::Dropped(reason) => Seen::Dropped(drop_name(*reason)),
        Outcome::Rejected(rejection) => Seen::Rejected(rejection_name(*rejection)),
    })
}

/// The observable state of `core`, read through its queries.
pub fn observed(core: &Focus) -> Checked<Observed> {
    Ok(Observed {
        holder: core.holder().map(view_index).transpose()?,
        generation: core.generation().get(),
        pressed: core.pressed_keys().map(usage).collect::<Checked<_>>()?,
        foreground: core.foreground().map(session_index).transpose()?,
    })
}

/// The token of a key: `k0`, `k1`, `stop` or `sys`.
pub fn usage_token(usage: Usage) -> String {
    match usage {
        Usage::Key(index) => format!("k{index}"),
        Usage::Stop => "stop".to_string(),
        Usage::System => "sys".to_string(),
    }
}

/// The token of a key action: `press`, `release`, `repeat` or
/// `long-press`.
pub fn act_token(act: Act) -> &'static str {
    match act {
        Act::Press => "press",
        Act::Release => "release",
        Act::Repeat => "repeat",
        Act::LongPress => "long-press",
    }
}

/// The token of an edge: `press` or `release`.
pub fn edge_token(edge: Edge) -> &'static str {
    match edge {
        Edge::Press => "press",
        Edge::Release => "release",
    }
}

/// The token of a stamp: the epoch and the generation in decimal, joined
/// with `/`, as `1/3`.
fn stamp_token(stamp: Stamped) -> String {
    format!("{}/{}", stamp.epoch, stamp.generation)
}

impl Event {
    /// The token of the output:
    ///
    /// - `synthetic-release:<view>:<key>:<stamp>`
    /// - `leave:<view>:<stamp>`
    /// - `enter:<view>:<stamp>`
    /// - `key:<view>:<key>:<action>:<stamp>`, for the delivered key event,
    ///   which is the input's event unchanged
    /// - `stop:<session>:focused-jobs`
    /// - `no-foreground`
    /// - `global-key:<key>:<edge>`
    /// - `not-reserved`
    pub fn token(&self) -> String {
        match *self {
            Event::SyntheticRelease { view, usage, stamp } => format!(
                "synthetic-release:{}:{}:{}",
                view_token(view),
                usage_token(usage),
                stamp_token(stamp)
            ),
            Event::Leave { view, stamp } => {
                format!("leave:{}:{}", view_token(view), stamp_token(stamp))
            }
            Event::Enter { view, stamp } => {
                format!("enter:{}:{}", view_token(view), stamp_token(stamp))
            }
            Event::Key {
                view,
                usage,
                act,
                stamp,
            } => format!(
                "key:{}:{}:{}:{}",
                view_token(view),
                usage_token(usage),
                act_token(act),
                stamp_token(stamp)
            ),
            Event::Stop { session } => format!("stop:s{session}:focused-jobs"),
            Event::NoForeground => "no-foreground".to_string(),
            Event::GlobalKey { usage, edge } => {
                format!("global-key:{}:{}", usage_token(usage), edge_token(edge))
            }
            Event::NotReserved => "not-reserved".to_string(),
        }
    }
}

impl Seen {
    /// The tokens of the outcome: the tokens of the outputs of an accepted
    /// input joined with `;`, or `-` when there are none;
    /// `dropped:<reason>` for a dropped key event and `rejected:<reason>`
    /// for a rejected input.
    pub fn tokens(&self) -> String {
        match self {
            Seen::Accepted(events) if events.is_empty() => "-".to_string(),
            Seen::Accepted(events) => events
                .iter()
                .map(Event::token)
                .collect::<Vec<_>>()
                .join(";"),
            Seen::Dropped(reason) => format!("dropped:{reason}"),
            Seen::Rejected(reason) => format!("rejected:{reason}"),
        }
    }
}

impl Observed {
    /// The tokens of the state: `<holder>:<generation>:<pressed>:<foreground>`,
    /// where the holder is a view or `none`, the generation is decimal, the
    /// pressed keys are keys in ascending order of usage joined with `+`,
    /// or `none`, and the foreground session is a session or `none`; as
    /// `v0:3:k0+k1:s1` or `none:0:none:none`.
    pub fn tokens(&self) -> String {
        let holder = self.holder.map_or("none".to_string(), view_token);
        let pressed = if self.pressed.is_empty() {
            "none".to_string()
        } else {
            let keys: Vec<String> = self.pressed.iter().map(|key| usage_token(*key)).collect();
            keys.join("+")
        };
        let foreground = self
            .foreground
            .map_or("none".to_string(), |session| format!("s{session}"));
        format!("{holder}:{}:{pressed}:{foreground}", self.generation)
    }
}
