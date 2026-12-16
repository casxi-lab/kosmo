//! The values of a step of the focus core: its inputs, its outputs and the
//! outcome that tells them apart from rejected and dropped inputs.

use alloc::vec::Vec;

use kosmo_types::{Epoch, FocusGen, HidUsage, InputRecord, KeyEvent, KeyState};

use crate::keys::{SessionKey, ViewKey};

/// The stamp of an event for a view: the epoch of the server and the focus
/// generation when the event is sent. The outer layer writes it into the
/// outer stamp of `Enter`, `Leave` and `Key`, with the protocol's
/// identifier of the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    /// The epoch of the server instance.
    pub epoch: Epoch,
    /// The focus generation.
    pub generation: FocusGen,
}

/// One input of [`Focus::step`](crate::Focus::step): a fact about the
/// client sessions and their views, a decision of the window policy, a
/// request that carries an input generation, a delivered key event or a
/// device record, which the outer layer of the display server passes on as
/// a plain value.
///
/// No input adds, removes or changes an entry of the reserved key table,
/// and none reads or sets a time: the core has no clock, no timer and no
/// input that carries a time other than the times inside key events and
/// device records, which it passes on or ignores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    /// A client session was set up.
    RegisterSession {
        /// The new session's key, greater than every session key
        /// registered before in this core.
        session: SessionKey,
    },
    /// A client created a view in `session`.
    RegisterView {
        /// The new view's key, greater than every view key registered
        /// before in this core.
        view: ViewKey,
        /// The registered session that owns the view.
        session: SessionKey,
    },
    /// A client created a popup view in `session`, anchored to `parent`.
    RegisterPopupView {
        /// The new popup view's key, greater than every view key registered
        /// before in this core.
        view: ViewKey,
        /// The registered session that owns the popup view.
        session: SessionKey,
        /// The live registered parent view in the same session.
        parent: ViewKey,
    },
    /// A client destroyed `view` and any descendant popup views.
    DestroyView {
        /// The destroyed view.
        view: ViewKey,
    },
    /// `session` closed, with all its views.
    CloseSession {
        /// The closed session.
        session: SessionKey,
    },
    /// The window policy decided which view holds focus: `Some` view, or
    /// `None` for no view. It is also how user input changes focus: the
    /// server reports a global key to the policy, and the policy decides.
    FocusDecision {
        /// The new holder.
        view: Option<ViewKey>,
    },
    /// The window policy decided which session is the foreground session,
    /// the target of the stop key's short press: `Some` session, or `None`
    /// for no session.
    ForegroundDecision {
        /// The new foreground session.
        session: Option<SessionKey>,
    },
    /// `session` asks to move focus to `view`, carrying the input
    /// generation it last saw.
    FocusRequest {
        /// The session that asks.
        session: SessionKey,
        /// The view that is to hold focus.
        view: ViewKey,
        /// The generation that the request carries.
        generation: FocusGen,
    },
    /// A privileged shell transfer moves focus to `view`, carrying the
    /// focus generation it last saw. Unlike [`FocusRequest`](Input::FocusRequest),
    /// the transfer does not require a requester session to hold focus. The
    /// core does not authenticate callers: the outer layer must translate only
    /// requests from the privileged shell extension (`ShellManager`) into
    /// `ShellFocusTransfer`, while ordinary client sessions continue to use
    /// `FocusRequest`.
    ShellFocusTransfer {
        /// The view that is to hold focus.
        view: ViewKey,
        /// The generation that the transfer carries.
        generation: FocusGen,
    },
    /// A key event that the key map engine delivers for the holder of
    /// focus, with its physical usage and its meaning already resolved.
    Key(KeyEvent),
    /// A device record, which the core only looks up in the reserved key
    /// table, before the key map engine sees it.
    Record(InputRecord),
}

/// The decision to stop the jobs of a session, a plain value that the
/// outer layer turns into a request through its stop-request port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StopDecision {
    /// The session whose jobs stop: the foreground session when the stop
    /// key was pressed.
    pub session: SessionKey,
    /// Which of its jobs stop.
    pub scope: StopScope,
}

/// Which jobs of a session a stop decision stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StopScope {
    /// The jobs in focus, which are the jobs of the session.
    FocusedJobs,
}

/// One output of an accepted input, in the order of the step's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Output {
    /// A release that the server makes up for `usage`, a key that `view`
    /// had pressed when focus left it, with the stamp from before the
    /// change. The core keeps only the usages of pressed keys; the outer
    /// layer completes the key event, as a release marked synthetic.
    SyntheticRelease {
        /// The view that focus leaves.
        view: ViewKey,
        /// The stamp from before the change.
        stamp: Stamp,
        /// The physical usage of the released key.
        usage: HidUsage,
    },
    /// Focus leaves `view`, with the stamp from before the change.
    Leave {
        /// The view that focus leaves.
        view: ViewKey,
        /// The stamp from before the change.
        stamp: Stamp,
    },
    /// Focus enters `view`, with the stamp after the change.
    Enter {
        /// The view that focus enters.
        view: ViewKey,
        /// The stamp after the change.
        stamp: Stamp,
    },
    /// The key event `event`, unchanged, for `view`, the holder of focus,
    /// with the current stamp.
    Key {
        /// The holder of focus.
        view: ViewKey,
        /// The current stamp.
        stamp: Stamp,
        /// The delivered key event.
        event: KeyEvent,
    },
    /// The press of a stop key's device record: one short press, and the
    /// decision to stop the jobs of the foreground session.
    Stop(StopDecision),
    /// The press of a stop key's device record while there is no
    /// foreground session: no stop decision. The outer layer counts it.
    NoForeground,
    /// The press or release of a system key's device record, which the
    /// outer layer reports to the window policy.
    GlobalKey {
        /// The physical usage of the system key.
        usage: HidUsage,
        /// Whether it went down or up.
        state: KeyState,
    },
    /// The device record misses the reserved key table: it is not the
    /// core's, and the outer layer passes it on to the key map engine.
    NotReserved,
}

/// What [`Focus::step`](crate::Focus::step) did with an input. The core
/// keeps no counts: the outer layer counts the rejections, the dropped key
/// events and the presses without a foreground session that it gets back.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// The input was carried out, giving these outputs in this order. The
    /// list may be empty, and it has at most two more outputs than the
    /// limit of pressed keys: the synthetic releases, a `Leave` and an
    /// `Enter`.
    Accepted(Vec<Output>),
    /// The key event was not delivered, for the reason given, and the core
    /// did not change.
    Dropped(DropReason),
    /// The input was rejected for the reason given, and the core did not
    /// change.
    Rejected(Rejection),
}

/// Why [`Focus::step`](crate::Focus::step) dropped a delivered key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DropReason {
    /// Its usage is in the reserved key table. Records of reserved keys
    /// never reach the key map engine, so such an event comes only from a
    /// fault of the engine; the core does not trust it.
    Reserved,
    /// No view holds focus.
    NoHolder,
    /// A press of a key that the holder has pressed already.
    AlreadyPressed,
    /// A release, repeat or long press of a key that the holder has not
    /// pressed: one pressed before focus came to it, or never pressed.
    NotPressed,
}

/// Why [`Focus::step`](crate::Focus::step) rejected an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rejection {
    /// A session's key is not greater than every session key registered
    /// before in this core: it is the key of an open or closed session, or
    /// lower than such a key.
    SessionKeyNotGreater,
    /// The core already holds as many open sessions as its limit allows.
    SessionsFull,
    /// A view's key is not greater than every view key registered before
    /// in this core: it is the key of a live or destroyed view, or lower
    /// than such a key.
    ViewKeyNotGreater,
    /// The core already holds as many views as its limit allows.
    ViewsFull,
    /// The session is not registered: it never was, or it has closed.
    UnknownSession,
    /// The view is not registered: it never was, or it has been destroyed
    /// or its session closed.
    UnknownView,
    /// The session that asks for focus does not hold it: no view holds
    /// focus, or the holder belongs to another session.
    RequesterNotFocused,
    /// The generation of a request is not the current one.
    GenerationNotCurrent,
    /// A request asks to move focus to the view that holds it already.
    TargetIsHolder,
    /// The change would make the generation `u64::MAX`, which only the
    /// disappearance of the holder may use, or the generation is `u64::MAX`
    /// already.
    GenerationExhausted,
    /// The holder already has as many keys pressed as the limit allows.
    PressedKeysFull,
    /// The parent view named by [`Input::RegisterPopupView`] is not
    /// registered: it never was, or it has been destroyed or its session
    /// closed.
    UnknownParent,
    /// The parent view named by [`Input::RegisterPopupView`] belongs to a
    /// different session than the popup view.
    ParentSessionMismatch,
    /// Registering the popup view would exceed
    /// [`MAX_POPUP_DEPTH`](crate::MAX_POPUP_DEPTH).
    PopupDepthExceeded,
}
