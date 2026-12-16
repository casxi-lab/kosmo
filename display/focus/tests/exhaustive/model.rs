//! The reference model: the rules of focus over a small state of its own,
//! written from the rules that the core's documentation and the display
//! stack's architecture state, not from the core's code. The test steps it
//! in lockstep with the core and compares what each step shows.
//!
//! The view `v<i>` belongs to the session `s<i>`, and popup `p0` belongs
//! to `s0` with parent `v0`. The model has no registration: the scope's
//! sessions and views exist from the start, and sessions close and views go
//! only through the actions.

use std::collections::BTreeSet;

use crate::record::{Act, Edge, Event, Observed, Seen, Stamped, Usage};
use crate::{Action, Checked, POPUP_PARENT, POPUP_VIEW, Reserved, Root, SESSIONS, VIEWS, carried};

/// Why the holder changes, which decides whether the change may use the
/// generation `u64::MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// The holder's view went or its session closed.
    Disappearance,
    /// A decision of the window policy, a request, or a privileged shell
    /// transfer.
    Decision,
}

/// The state of the model.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    /// The epoch of the server instance, which never changes.
    epoch: u64,
    /// The index of the view that holds focus.
    holder: Option<usize>,
    generation: u64,
    /// The indices of the ordinary keys that the holder has pressed. The
    /// keys' usages ascend with their indices.
    pressed: BTreeSet<usize>,
    /// Whether each view is live (`v0`, `v1`, `p0`).
    live: [bool; VIEWS],
    /// Whether each session is open.
    open: [bool; SESSIONS],
    /// The index of the foreground session.
    foreground: Option<usize>,
}

impl Model {
    /// The model at `root`: every session open with its view live, no
    /// holder, no foreground session and no key pressed.
    pub fn root(root: &Root) -> Model {
        Model {
            epoch: root.epoch,
            holder: None,
            generation: root.generation,
            pressed: BTreeSet::new(),
            live: [true; VIEWS],
            open: [true; SESSIONS],
            foreground: None,
        }
    }

    /// The observable state.
    pub fn observed(&self) -> Observed {
        Observed {
            holder: self.holder,
            generation: self.generation,
            pressed: self.pressed.iter().map(|key| Usage::Key(*key)).collect(),
            foreground: self.foreground,
        }
    }

    fn stamp(&self) -> Stamped {
        Stamped {
            epoch: self.epoch,
            generation: self.generation,
        }
    }

    /// The session that owns the view `view`.
    fn owner(view: usize) -> usize {
        if view == POPUP_VIEW {
            POPUP_PARENT
        } else {
            view
        }
    }

    /// The immediate parent of a popup view, or `None` for non-popup views.
    fn parent(view: usize) -> Option<usize> {
        (view == POPUP_VIEW).then_some(POPUP_PARENT)
    }

    /// Steps the model with `action` and gives what the step shows. An
    /// error is a state that the rules say cannot occur.
    pub fn step(&mut self, action: Action) -> Checked<Seen> {
        match action {
            // The window policy decides the holder; a decision for a view
            // that is not live is rejected, one that keeps the holder
            // changes nothing.
            Action::Focus(target) => {
                if target.is_some_and(|view| !self.live[view]) {
                    return Ok(Seen::Rejected("unknown-view"));
                }
                if target == self.holder {
                    return Ok(Seen::Accepted(Vec::new()));
                }
                self.change(target, Cause::Decision)
            }
            // The foreground session is a separate item that the policy
            // sets to an open session or to none.
            Action::Foreground(target) => {
                if target.is_some_and(|session| !self.open[session]) {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                self.foreground = target;
                Ok(Seen::Accepted(Vec::new()))
            }
            // A request is accepted when the session that asks holds focus,
            // that is the holder is a view of that session, it carries the
            // current generation and it names another live view;
            // otherwise it is rejected.
            Action::Request {
                session,
                view,
                generation,
            } => {
                if self.holder.map(Model::owner) != Some(session) {
                    return Ok(Seen::Rejected("requester-not-focused"));
                }
                if carried(generation, self.generation) != self.generation {
                    return Ok(Seen::Rejected("generation-not-current"));
                }
                if !self.live[view] {
                    return Ok(Seen::Rejected("unknown-view"));
                }
                if self.holder == Some(view) {
                    return Ok(Seen::Rejected("target-is-holder"));
                }
                self.change(Some(view), Cause::Decision)
            }
            // A privileged shell transfer checks generation, target liveness
            // and holder distinctness without requiring a focused requester.
            Action::ShellTransfer { view, generation } => {
                if carried(generation, self.generation) != self.generation {
                    return Ok(Seen::Rejected("generation-not-current"));
                }
                if !self.live[view] {
                    return Ok(Seen::Rejected("unknown-view"));
                }
                if self.holder == Some(view) {
                    return Ok(Seen::Rejected("target-is-holder"));
                }
                self.change(Some(view), Cause::Decision)
            }
            // Destroying a view removes it and any descendant popup views.
            // If the holder disappears and is a popup with a surviving
            // ancestor, focus returns to that ancestor in the same step
            // unless the new generation would reach `u64::MAX`.
            Action::Destroy(view) => {
                if !self.live[view] {
                    return Ok(Seen::Rejected("unknown-view"));
                }
                let mut removed = [false; VIEWS];
                removed[view] = true;
                for candidate in 0..VIEWS {
                    if self.live[candidate]
                        && Model::parent(candidate).is_some_and(|parent| removed[parent])
                    {
                        removed[candidate] = true;
                    }
                }
                let seen = if let Some(holder) = self.holder
                    && removed[holder]
                {
                    let restored = Model::parent(holder)
                        .filter(|parent| self.live[*parent] && !removed[*parent]);
                    let target = if self.generation.checked_add(1) == Some(u64::MAX) {
                        None
                    } else {
                        restored
                    };
                    self.change(target, Cause::Disappearance)?
                } else {
                    Seen::Accepted(Vec::new())
                };
                for (index, gone) in removed.into_iter().enumerate() {
                    if gone {
                        self.live[index] = false;
                    }
                }
                Ok(seen)
            }
            // A session that closes takes its view with it, and focus when
            // its view holds it; it stops being the foreground session.
            Action::Close(session) => {
                if !self.open[session] {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                let seen = if self.holder.map(Model::owner) == Some(session) {
                    self.change(None, Cause::Disappearance)?
                } else {
                    Seen::Accepted(Vec::new())
                };
                for (view, live) in self.live.iter_mut().enumerate() {
                    if Model::owner(view) == session {
                        *live = false;
                    }
                }
                self.open[session] = false;
                if self.foreground == Some(session) {
                    self.foreground = None;
                }
                Ok(seen)
            }
            // A delivered key event goes only to the holder with the
            // current stamp. It is dropped with no holder; a press is
            // dropped when the key is pressed already, and enters the
            // pressed keys otherwise; a release, repeat or long press is
            // dropped when the key is not pressed, and a release leaves
            // the pressed keys.
            Action::Key { key, act } => {
                let Some(holder) = self.holder else {
                    return Ok(Seen::Dropped("no-holder"));
                };
                let pressed = self.pressed.contains(&key);
                match act {
                    Act::Press if pressed => return Ok(Seen::Dropped("already-pressed")),
                    Act::Press => {
                        self.pressed.insert(key);
                    }
                    _ if !pressed => return Ok(Seen::Dropped("not-pressed")),
                    Act::Release => {
                        self.pressed.remove(&key);
                    }
                    Act::Repeat | Act::LongPress => {}
                }
                Ok(Seen::Accepted(vec![Event::Key {
                    view: holder,
                    usage: Usage::Key(key),
                    act,
                    stamp: self.stamp(),
                }]))
            }
            // Device records of reserved keys change nothing and reach no
            // view: the press of the stop key gives a stop decision for the
            // foreground session, or the report that there is none; its
            // release gives nothing; the system key's records give global
            // key reports.
            Action::Record {
                key: Reserved::Stop,
                edge: Edge::Press,
            } => Ok(Seen::Accepted(vec![match self.foreground {
                Some(session) => Event::Stop { session },
                None => Event::NoForeground,
            }])),
            Action::Record {
                key: Reserved::Stop,
                edge: Edge::Release,
            } => Ok(Seen::Accepted(Vec::new())),
            Action::Record {
                key: Reserved::System,
                edge,
            } => Ok(Seen::Accepted(vec![Event::GlobalKey {
                usage: Usage::System,
                edge,
            }])),
        }
    }

    /// Moves focus to `to` for `cause`: the generation grows by 1, which
    /// only the disappearance of the holder may take to `u64::MAX`; the
    /// leaving holder gets a synthetic release of each pressed key in
    /// ascending order of usage and then `Leave`, both with the old stamp,
    /// and the new holder gets `Enter` with the new one; no key is then
    /// pressed.
    fn change(&mut self, to: Option<usize>, cause: Cause) -> Checked<Seen> {
        let next = match (self.generation.checked_add(1), cause) {
            (Some(next), Cause::Disappearance) => next,
            (Some(next), Cause::Decision) if next < u64::MAX => next,
            (_, Cause::Decision) => return Ok(Seen::Rejected("generation-exhausted")),
            (None, Cause::Disappearance) => {
                return Err("a holder at the generation u64::MAX disappeared".to_string());
            }
        };
        let before = self.stamp();
        let mut events = Vec::new();
        if let Some(from) = self.holder {
            for key in &self.pressed {
                events.push(Event::SyntheticRelease {
                    view: from,
                    usage: Usage::Key(*key),
                    stamp: before,
                });
            }
            events.push(Event::Leave {
                view: from,
                stamp: before,
            });
        }
        self.pressed.clear();
        self.holder = to;
        self.generation = next;
        if let Some(view) = to {
            events.push(Event::Enter {
                view,
                stamp: self.stamp(),
            });
        }
        Ok(Seen::Accepted(events))
    }
}
