//! The focus core: its state, its one step function and its queries.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Bound;

use kosmo_types::{
    Epoch, FocusGen, HidUsage, InputRecord, KeyAction, KeyEvent, KeyState, RecordBody,
};

use crate::keys::{SessionKey, ViewKey};
use crate::reserved::{ReservedKey, ReservedKind};
use crate::step::{DropReason, Input, Outcome, Output, Rejection, Stamp, StopDecision, StopScope};

/// The maximum nesting depth of popup views accepted by
/// [`Input::RegisterPopupView`].
///
/// A direct popup child of a non-popup view has depth 1; a chain of four
/// nested popups has depth 4 and is accepted, while depth 5 is rejected with
/// [`Rejection::PopupDepthExceeded`].
pub const MAX_POPUP_DEPTH: usize = 4;

/// The bounds of a focus core, given when it is built. Every collection of
/// the core stays within them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Limits {
    /// The most sessions registered and open at once.
    pub sessions: usize,
    /// The most views registered at once, over all sessions.
    pub views: usize,
    /// The most keys that the holder of focus has pressed at once.
    pub pressed_keys: usize,
}

/// Why [`Focus::new`] refused to build a core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigError {
    /// The epoch is 0, which is no epoch.
    ZeroEpoch,
    /// The reserved key table lists this usage more than once.
    DuplicateReservedKey(HidUsage),
    /// A limit is 0, which would refuse every session, every view or every
    /// press.
    ZeroLimit,
}

/// Why the holder of focus changes, which decides whether the change may
/// use the generation `u64::MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// The holder's view was destroyed or its session closed.
    Disappearance,
    /// A decision of the window policy or a request.
    Decision,
}

/// The focus core of a display server: who holds focus, the focus
/// generation, the keys the holder has pressed, the foreground session,
/// the registered sessions and views, and the reserved key table.
///
/// The state changes only through [`step`](Focus::step). An input is
/// checked in full before anything changes, so a rejected input, a dropped
/// key event and a device record leave the core exactly as it was; since
/// the core is `Clone`, `Eq` and `Ord`, a test can compare it with a copy
/// taken before the step, and a search over its states can tell them
/// apart.
///
/// The epoch, the reserved key table and the limits are given when the
/// core is built and never change. Besides them, the core keeps the
/// holder, the generation, the pressed keys, the foreground session, the
/// open sessions, the live views with their sessions, the popup views'
/// parents, and the greatest session and view keys registered so far: no
/// counters, no clock and no history. Its collections never grow beyond the limits and the table,
/// and the outputs of a step never number more than the limit of pressed
/// keys and two.
///
/// Focus:
///
/// - At the start no view holds focus, and the generation is the one the
///   core was built with: 0 for a server, another value in tests.
/// - The holder changes only for an accepted [`Input::FocusDecision`], an
///   accepted [`Input::FocusRequest`], an accepted
///   [`Input::ShellFocusTransfer`], or the disappearance of the holder,
///   when its view (or an ancestor of a popup holder) is destroyed or its
///   session closes. When a focused popup disappears on
///   [`Input::DestroyView`] and an ancestor survives, focus returns to the
///   nearest surviving ancestor in the same step unless the new generation
///   would be `u64::MAX`, in which case the holder becomes none. Closing a
///   session or destroying a non-popup holder makes the holder none.
/// - Each change of holder, to none included, adds exactly 1 to the
///   generation; a decision that keeps the holder changes nothing. A
///   change by the holder's disappearance always takes place. Any other
///   change takes place only when the generation after it is below
///   `u64::MAX`, and is otherwise rejected as
///   [`Rejection::GenerationExhausted`]. So the generation reaches
///   `u64::MAX` only with no holder, and focus then never changes again in
///   this epoch.
/// - A change first gives a [`Output::SyntheticRelease`] for each key that
///   the leaving holder has pressed, in ascending order of usage, then
///   [`Output::Leave`], both with the stamp from before the change, and
///   then [`Output::Enter`] for the new holder with the stamp after it.
///   There is no `Enter` when the new holder is none, and no release and
///   no `Leave` when the old one is none. The pressed keys are then none.
/// - The foreground session is a separate item: only
///   [`Input::ForegroundDecision`] sets it, it becomes none when its
///   session closes, and changes of focus leave it as it is.
///
/// Keys:
///
/// - A delivered key event goes only to the holder, with the current
///   stamp, as [`Output::Key`]. It is dropped when its usage is in the
///   reserved key table, when no view holds focus, when it presses a key
///   that the holder has pressed already, and when it releases, repeats or
///   long-presses a key that the holder has not pressed. A delivered press
///   adds its key to the pressed keys and a delivered release removes it.
///   So no event of a key pressed before a change reaches the new holder.
/// - A device record is looked up in the reserved key table, and its time
///   is ignored. The press of a stop key gives one [`Output::Stop`], a
///   decision to stop the jobs of the foreground session, or
///   [`Output::NoForeground`] when there is none; its release gives
///   nothing. Every press is judged at once as one short press: the core
///   has no clock and no timer, never recognizes a long press of a
///   reserved key, and never merges two presses. The press and release of
///   a system key give one [`Output::GlobalKey`] each. A record that
///   misses the table, a key of another usage or a packet end or loss
///   mark, gives [`Output::NotReserved`]: it is for the key map engine.
///   Records never reach a view, never enter the pressed keys and never
///   change the generation.
///
/// The checks of each input, in the order in which they give the reason of
/// a rejection or a drop:
///
/// - [`Input::RegisterSession`]: the key is greater than every session key
///   registered before ([`Rejection::SessionKeyNotGreater`]); the core has
///   fewer open sessions than its limit ([`Rejection::SessionsFull`]).
/// - [`Input::RegisterView`]: the key is greater than every view key
///   registered before ([`Rejection::ViewKeyNotGreater`]); the session is
///   open ([`Rejection::UnknownSession`]); the core has fewer views than
///   its limit ([`Rejection::ViewsFull`]). A rejected registration does
///   not count as using its key.
/// - [`Input::RegisterPopupView`]: the key is greater than every view key
///   registered before ([`Rejection::ViewKeyNotGreater`]); the session is
///   open ([`Rejection::UnknownSession`]); the parent view is registered
///   ([`Rejection::UnknownParent`]) and belongs to the same session
///   ([`Rejection::ParentSessionMismatch`]); the popup's depth is at most
///   [`MAX_POPUP_DEPTH`] ([`Rejection::PopupDepthExceeded`]); the core has
///   fewer views than its limit ([`Rejection::ViewsFull`]).
/// - [`Input::DestroyView`]: the view is registered
///   ([`Rejection::UnknownView`]). Destroying a view also removes all of
///   its descendant popup views.
/// - [`Input::CloseSession`]: the session is open
///   ([`Rejection::UnknownSession`]). Its views go too.
/// - [`Input::FocusDecision`]: the view, when there is one, is registered
///   ([`Rejection::UnknownView`]); a change of holder keeps to the rule of
///   the generation ([`Rejection::GenerationExhausted`]).
/// - [`Input::ForegroundDecision`]: the session, when there is one, is
///   open ([`Rejection::UnknownSession`]).
/// - [`Input::FocusRequest`]: the session that asks holds focus, that is
///   the holder is a view of that session
///   ([`Rejection::RequesterNotFocused`]); the request carries the
///   current generation ([`Rejection::GenerationNotCurrent`]); the view is
///   registered ([`Rejection::UnknownView`]) and does not hold focus
///   already ([`Rejection::TargetIsHolder`]); the change keeps to the rule
///   of the generation ([`Rejection::GenerationExhausted`]).
/// - [`Input::ShellFocusTransfer`]: the transfer carries the current
///   generation ([`Rejection::GenerationNotCurrent`]); the view is
///   registered ([`Rejection::UnknownView`]) and does not hold focus
///   already ([`Rejection::TargetIsHolder`]); the change keeps to the rule
///   of the generation ([`Rejection::GenerationExhausted`]).
/// - [`Input::Key`]: the usage is not reserved ([`DropReason::Reserved`]);
///   a view holds focus ([`DropReason::NoHolder`]); a press is of a key
///   that the holder has not pressed ([`DropReason::AlreadyPressed`]) and
///   the holder has fewer keys pressed than the limit
///   ([`Rejection::PressedKeysFull`]); any other action is of a key that
///   the holder has pressed ([`DropReason::NotPressed`]).
/// - [`Input::Record`]: never rejected.
///
/// ```
/// use kosmo_focus::{
///     Focus, Input, Limits, Outcome, Output, ReservedKey, ReservedKind, SessionKey, Stamp,
///     StopDecision, StopScope, ViewKey,
/// };
/// use kosmo_types::{Epoch, FocusGen, HidUsage, InputRecord, KeyState, MonoTime, RecordBody};
///
/// let f12 = HidUsage::new(0x07, 0x45);
/// let reserved = [ReservedKey { usage: f12, kind: ReservedKind::Stop }];
/// let limits = Limits { sessions: 4, views: 8, pressed_keys: 8 };
/// let mut focus = Focus::new(Epoch::new(1), FocusGen::new(0), &reserved, limits).unwrap();
/// let (session, view) = (SessionKey::new(1), ViewKey::new(1));
/// assert_eq!(focus.step(Input::RegisterSession { session }), Outcome::Accepted(vec![]));
/// assert_eq!(focus.step(Input::RegisterView { view, session }), Outcome::Accepted(vec![]));
///
/// // The window policy gives focus to the view.
/// let stamp = Stamp { epoch: Epoch::new(1), generation: FocusGen::new(1) };
/// let enter = Output::Enter { view, stamp };
/// assert_eq!(focus.step(Input::FocusDecision { view: Some(view) }), Outcome::Accepted(vec![enter]));
///
/// // The stop key's press stops the foreground session's jobs.
/// let _ = focus.step(Input::ForegroundDecision { session: Some(session) });
/// let body = RecordBody::Key { usage: f12, state: KeyState::Press };
/// let press = InputRecord { time: MonoTime::ZERO, body };
/// let stop = StopDecision { session, scope: StopScope::FocusedJobs };
/// assert_eq!(focus.step(Input::Record(press)), Outcome::Accepted(vec![Output::Stop(stop)]));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Focus {
    /// The epoch of the server instance.
    epoch: Epoch,
    /// The reserved key table.
    reserved: BTreeMap<HidUsage, ReservedKind>,
    limits: Limits,
    /// The view that holds focus.
    holder: Option<ViewKey>,
    generation: FocusGen,
    /// The keys that the holder has pressed. Empty when no view holds
    /// focus.
    pressed: BTreeSet<HidUsage>,
    /// The live views with the sessions that own them, each an open
    /// session.
    views: BTreeMap<ViewKey, SessionKey>,
    /// The immediate parent of each live popup view, always a live view of
    /// the same session with a strictly smaller key.
    parents: BTreeMap<ViewKey, ViewKey>,
    /// The open sessions.
    sessions: BTreeSet<SessionKey>,
    /// The foreground session, an open session.
    foreground: Option<SessionKey>,
    /// The greatest session key registered so far.
    last_session: Option<SessionKey>,
    /// The greatest view key registered so far.
    last_view: Option<ViewKey>,
}

impl Focus {
    /// A focus core of the server instance `epoch`, starting at the
    /// generation `generation` with no holder, no foreground session, no
    /// session and no view, with the reserved key table `reserved` and the
    /// limits `limits`; or the first problem of the arguments in the order
    /// of [`ConfigError`]'s variants, and for a usage listed more than once
    /// the usage of the first entry that repeats an earlier one.
    ///
    /// ```
    /// use kosmo_focus::{ConfigError, Focus, Limits, ReservedKey, ReservedKind};
    /// use kosmo_types::{Epoch, FocusGen, HidUsage};
    ///
    /// let f12 = ReservedKey { usage: HidUsage::new(0x07, 0x45), kind: ReservedKind::Stop };
    /// let limits = Limits { sessions: 4, views: 8, pressed_keys: 8 };
    /// let focus = Focus::new(Epoch::new(2), FocusGen::new(u64::MAX - 2), &[f12], limits).unwrap();
    /// assert_eq!(focus.generation(), FocusGen::new(u64::MAX - 2));
    /// assert_eq!(focus.holder(), None);
    /// let zero = Focus::new(Epoch::new(0), FocusGen::new(0), &[f12], limits);
    /// assert_eq!(zero, Err(ConfigError::ZeroEpoch));
    /// ```
    pub fn new(
        epoch: Epoch,
        generation: FocusGen,
        reserved: &[ReservedKey],
        limits: Limits,
    ) -> Result<Focus, ConfigError> {
        if epoch.get() == 0 {
            return Err(ConfigError::ZeroEpoch);
        }
        let mut table = BTreeMap::new();
        for key in reserved {
            if table.insert(key.usage, key.kind).is_some() {
                return Err(ConfigError::DuplicateReservedKey(key.usage));
            }
        }
        if limits.sessions == 0 || limits.views == 0 || limits.pressed_keys == 0 {
            return Err(ConfigError::ZeroLimit);
        }
        Ok(Focus {
            epoch,
            reserved: table,
            limits,
            holder: None,
            generation,
            pressed: BTreeSet::new(),
            views: BTreeMap::new(),
            parents: BTreeMap::new(),
            sessions: BTreeSet::new(),
            foreground: None,
            last_session: None,
            last_view: None,
        })
    }

    /// Carries out `input` if it keeps to the rules, which the type's
    /// documentation lists, and leaves the core unchanged otherwise.
    pub fn step(&mut self, input: Input) -> Outcome {
        match input {
            Input::RegisterSession { session } => self.register_session(session),
            Input::RegisterView { view, session } => self.register_view(view, session),
            Input::RegisterPopupView {
                view,
                session,
                parent,
            } => self.register_popup_view(view, session, parent),
            Input::DestroyView { view } => self.destroy_view(view),
            Input::CloseSession { session } => self.close_session(session),
            Input::FocusDecision { view } => self.focus_decision(view),
            Input::ForegroundDecision { session } => self.foreground_decision(session),
            Input::FocusRequest {
                session,
                view,
                generation,
            } => self.focus_request(session, view, generation),
            Input::ShellFocusTransfer { view, generation } => {
                self.shell_focus_transfer(view, generation)
            }
            Input::Key(event) => self.key(event),
            Input::Record(record) => Outcome::Accepted(self.record(record)),
        }
    }

    /// The epoch of the server instance, which the core was built with.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// The current focus generation.
    pub fn generation(&self) -> FocusGen {
        self.generation
    }

    /// The current stamp: the epoch and the current generation.
    pub fn stamp(&self) -> Stamp {
        Stamp {
            epoch: self.epoch,
            generation: self.generation,
        }
    }

    /// The view that holds focus, or `None` when no view does.
    pub fn holder(&self) -> Option<ViewKey> {
        self.holder
    }

    /// The session of the view that holds focus, or `None` when no view
    /// does.
    pub fn holder_session(&self) -> Option<SessionKey> {
        self.holder.and_then(|view| self.view_session(view))
    }

    /// The foreground session, or `None` when there is none.
    pub fn foreground(&self) -> Option<SessionKey> {
        self.foreground
    }

    /// The keys that the holder has pressed, in ascending order of usage.
    /// None when no view holds focus.
    pub fn pressed_keys(&self) -> impl DoubleEndedIterator<Item = HidUsage> + '_ {
        self.pressed.iter().copied()
    }

    /// Whether the holder has pressed the key `usage`.
    pub fn is_pressed(&self, usage: HidUsage) -> bool {
        self.pressed.contains(&usage)
    }

    /// The session of the registered view `view`, or `None` when the view
    /// is not registered.
    pub fn view_session(&self, view: ViewKey) -> Option<SessionKey> {
        self.views.get(&view).copied()
    }

    /// The immediate parent of the registered popup view `view`, or `None`
    /// when `view` is not registered or is not a popup view.
    pub fn view_parent(&self, view: ViewKey) -> Option<ViewKey> {
        self.parents.get(&view).copied()
    }

    /// The registered views with their sessions, in ascending order of
    /// view key.
    pub fn views(&self) -> impl DoubleEndedIterator<Item = (ViewKey, SessionKey)> + '_ {
        self.views.iter().map(|(view, session)| (*view, *session))
    }

    /// Whether `session` is registered and open.
    pub fn is_open(&self, session: SessionKey) -> bool {
        self.sessions.contains(&session)
    }

    /// The open sessions, in ascending order of key.
    pub fn sessions(&self) -> impl DoubleEndedIterator<Item = SessionKey> + '_ {
        self.sessions.iter().copied()
    }

    /// What the reserved key `usage` does, or `None` when the usage is not
    /// in the reserved key table.
    pub fn reserved(&self, usage: HidUsage) -> Option<ReservedKind> {
        self.reserved.get(&usage).copied()
    }

    /// The reserved key table, in ascending order of usage.
    pub fn reserved_keys(&self) -> impl DoubleEndedIterator<Item = ReservedKey> + '_ {
        self.reserved.iter().map(|(usage, kind)| ReservedKey {
            usage: *usage,
            kind: *kind,
        })
    }

    /// The bounds that the core was built with.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    fn register_session(&mut self, session: SessionKey) -> Outcome {
        if self.last_session.is_some_and(|last| session <= last) {
            return Outcome::Rejected(Rejection::SessionKeyNotGreater);
        }
        if self.sessions.len() >= self.limits.sessions {
            return Outcome::Rejected(Rejection::SessionsFull);
        }
        self.sessions.insert(session);
        self.last_session = Some(session);
        Outcome::Accepted(Vec::new())
    }

    fn register_view(&mut self, view: ViewKey, session: SessionKey) -> Outcome {
        if self.last_view.is_some_and(|last| view <= last) {
            return Outcome::Rejected(Rejection::ViewKeyNotGreater);
        }
        if !self.sessions.contains(&session) {
            return Outcome::Rejected(Rejection::UnknownSession);
        }
        if self.views.len() >= self.limits.views {
            return Outcome::Rejected(Rejection::ViewsFull);
        }
        self.views.insert(view, session);
        self.last_view = Some(view);
        Outcome::Accepted(Vec::new())
    }

    fn register_popup_view(
        &mut self,
        view: ViewKey,
        session: SessionKey,
        parent: ViewKey,
    ) -> Outcome {
        if self.last_view.is_some_and(|last| view <= last) {
            return Outcome::Rejected(Rejection::ViewKeyNotGreater);
        }
        if !self.sessions.contains(&session) {
            return Outcome::Rejected(Rejection::UnknownSession);
        }
        let Some(&parent_session) = self.views.get(&parent) else {
            return Outcome::Rejected(Rejection::UnknownParent);
        };
        if parent_session != session {
            return Outcome::Rejected(Rejection::ParentSessionMismatch);
        }
        if self.popup_depth(parent) >= MAX_POPUP_DEPTH {
            return Outcome::Rejected(Rejection::PopupDepthExceeded);
        }
        if self.views.len() >= self.limits.views {
            return Outcome::Rejected(Rejection::ViewsFull);
        }
        self.views.insert(view, session);
        self.parents.insert(view, parent);
        self.last_view = Some(view);
        Outcome::Accepted(Vec::new())
    }

    fn destroy_view(&mut self, view: ViewKey) -> Outcome {
        if !self.views.contains_key(&view) {
            return Outcome::Rejected(Rejection::UnknownView);
        }
        let mut removed = BTreeSet::new();
        removed.insert(view);
        for (&candidate, &parent) in self
            .parents
            .range((Bound::Excluded(view), Bound::Unbounded))
        {
            if removed.contains(&parent) {
                removed.insert(candidate);
            }
        }
        let mut outputs = Vec::new();
        if let Some(holder) = self.holder
            && removed.contains(&holder)
        {
            match self.next_generation(Cause::Disappearance) {
                Ok(next) => {
                    let target = if next.get() < u64::MAX {
                        self.nearest_surviving_ancestor(holder, &removed)
                    } else {
                        None
                    };
                    outputs = self.change(target, next);
                }
                Err(rejection) => return Outcome::Rejected(rejection),
            }
        }
        for victim in removed {
            self.views.remove(&victim);
            self.parents.remove(&victim);
        }
        Outcome::Accepted(outputs)
    }

    fn close_session(&mut self, session: SessionKey) -> Outcome {
        if !self.sessions.contains(&session) {
            return Outcome::Rejected(Rejection::UnknownSession);
        }
        let mut outputs = Vec::new();
        if self.holder_session() == Some(session) {
            match self.next_generation(Cause::Disappearance) {
                Ok(next) => outputs = self.change(None, next),
                Err(rejection) => return Outcome::Rejected(rejection),
            }
        }
        self.views.retain(|_, owner| *owner != session);
        self.parents.retain(|view, _| self.views.contains_key(view));
        self.sessions.remove(&session);
        if self.foreground == Some(session) {
            self.foreground = None;
        }
        Outcome::Accepted(outputs)
    }

    fn focus_decision(&mut self, to: Option<ViewKey>) -> Outcome {
        if to.is_some_and(|view| !self.views.contains_key(&view)) {
            return Outcome::Rejected(Rejection::UnknownView);
        }
        if to == self.holder {
            return Outcome::Accepted(Vec::new());
        }
        match self.next_generation(Cause::Decision) {
            Ok(next) => Outcome::Accepted(self.change(to, next)),
            Err(rejection) => Outcome::Rejected(rejection),
        }
    }

    fn foreground_decision(&mut self, to: Option<SessionKey>) -> Outcome {
        if to.is_some_and(|session| !self.sessions.contains(&session)) {
            return Outcome::Rejected(Rejection::UnknownSession);
        }
        self.foreground = to;
        Outcome::Accepted(Vec::new())
    }

    fn focus_request(
        &mut self,
        session: SessionKey,
        view: ViewKey,
        generation: FocusGen,
    ) -> Outcome {
        if self.holder_session() != Some(session) {
            return Outcome::Rejected(Rejection::RequesterNotFocused);
        }
        if generation != self.generation {
            return Outcome::Rejected(Rejection::GenerationNotCurrent);
        }
        if !self.views.contains_key(&view) {
            return Outcome::Rejected(Rejection::UnknownView);
        }
        if self.holder == Some(view) {
            return Outcome::Rejected(Rejection::TargetIsHolder);
        }
        match self.next_generation(Cause::Decision) {
            Ok(next) => Outcome::Accepted(self.change(Some(view), next)),
            Err(rejection) => Outcome::Rejected(rejection),
        }
    }

    fn shell_focus_transfer(&mut self, view: ViewKey, generation: FocusGen) -> Outcome {
        if generation != self.generation {
            return Outcome::Rejected(Rejection::GenerationNotCurrent);
        }
        if !self.views.contains_key(&view) {
            return Outcome::Rejected(Rejection::UnknownView);
        }
        if self.holder == Some(view) {
            return Outcome::Rejected(Rejection::TargetIsHolder);
        }
        match self.next_generation(Cause::Decision) {
            Ok(next) => Outcome::Accepted(self.change(Some(view), next)),
            Err(rejection) => Outcome::Rejected(rejection),
        }
    }

    /// The popup nesting depth of `view`: 0 for a non-popup view, 1 for a
    /// direct child popup, bounded by `MAX_POPUP_DEPTH + 1` iterations.
    fn popup_depth(&self, mut view: ViewKey) -> usize {
        let mut depth = 0;
        while depth <= MAX_POPUP_DEPTH
            && let Some(&parent) = self.parents.get(&view)
        {
            depth += 1;
            view = parent;
        }
        depth
    }

    /// The nearest ancestor of `view` that is live and not in `removed`.
    fn nearest_surviving_ancestor(
        &self,
        mut view: ViewKey,
        removed: &BTreeSet<ViewKey>,
    ) -> Option<ViewKey> {
        for _ in 0..=MAX_POPUP_DEPTH {
            let parent = *self.parents.get(&view)?;
            if !removed.contains(&parent) && self.views.contains_key(&parent) {
                return Some(parent);
            }
            view = parent;
        }
        None
    }

    fn key(&mut self, event: KeyEvent) -> Outcome {
        if self.reserved.contains_key(&event.usage) {
            return Outcome::Dropped(DropReason::Reserved);
        }
        let Some(view) = self.holder else {
            return Outcome::Dropped(DropReason::NoHolder);
        };
        let pressed = self.pressed.contains(&event.usage);
        match event.action {
            KeyAction::Press => {
                if pressed {
                    return Outcome::Dropped(DropReason::AlreadyPressed);
                }
                if self.pressed.len() >= self.limits.pressed_keys {
                    return Outcome::Rejected(Rejection::PressedKeysFull);
                }
                self.pressed.insert(event.usage);
            }
            KeyAction::Release => {
                if !pressed {
                    return Outcome::Dropped(DropReason::NotPressed);
                }
                self.pressed.remove(&event.usage);
            }
            // Repeat and long press, and any action that a later version of
            // the shared types adds, leave the pressed keys as they are.
            _ => {
                if !pressed {
                    return Outcome::Dropped(DropReason::NotPressed);
                }
            }
        }
        Outcome::Accepted(vec![Output::Key {
            view,
            stamp: self.stamp(),
            event,
        }])
    }

    /// The outputs of a device record, which never changes the core.
    fn record(&self, record: InputRecord) -> Vec<Output> {
        let RecordBody::Key { usage, state } = record.body else {
            return vec![Output::NotReserved];
        };
        match (self.reserved.get(&usage), state) {
            (None, _) => vec![Output::NotReserved],
            (Some(ReservedKind::Stop), KeyState::Press) => match self.foreground {
                Some(session) => vec![Output::Stop(StopDecision {
                    session,
                    scope: StopScope::FocusedJobs,
                })],
                None => vec![Output::NoForeground],
            },
            (Some(ReservedKind::Stop), KeyState::Release) => Vec::new(),
            (Some(ReservedKind::System), state) => vec![Output::GlobalKey { usage, state }],
        }
    }

    /// The generation after a change of holder for `cause`, or the
    /// rejection of the change. The disappearance of the holder may use
    /// `u64::MAX`, and any other cause only the values below it. The
    /// generation is `u64::MAX` only with no holder, which cannot
    /// disappear, so a disappearance always finds the next value.
    fn next_generation(&self, cause: Cause) -> Result<FocusGen, Rejection> {
        let next = self
            .generation
            .get()
            .checked_add(1)
            .ok_or(Rejection::GenerationExhausted)?;
        if cause == Cause::Decision && next == u64::MAX {
            return Err(Rejection::GenerationExhausted);
        }
        Ok(FocusGen::new(next))
    }

    /// Moves focus to `to` with the generation `next` and gives the
    /// releases, the `Leave` and the `Enter` of the change.
    fn change(&mut self, to: Option<ViewKey>, next: FocusGen) -> Vec<Output> {
        let mut outputs = Vec::with_capacity(self.pressed.len().saturating_add(2));
        let before = self.stamp();
        if let Some(from) = self.holder {
            for usage in &self.pressed {
                outputs.push(Output::SyntheticRelease {
                    view: from,
                    stamp: before,
                    usage: *usage,
                });
            }
            outputs.push(Output::Leave {
                view: from,
                stamp: before,
            });
        }
        self.pressed.clear();
        self.holder = to;
        self.generation = next;
        if let Some(view) = to {
            outputs.push(Output::Enter {
                view,
                stamp: self.stamp(),
            });
        }
        outputs
    }
}
