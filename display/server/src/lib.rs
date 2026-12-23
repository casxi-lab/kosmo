//! Display server assembly: sessions, roles, quotas, window policy
//! integration, device/transport/stop ports, input pipeline, keymaps, 4-priority
//! server event loop, and server-side port conformance.

#![forbid(unsafe_code)]

extern crate alloc;

pub mod activation;
pub mod capture_gate;
pub mod frame_schedule;
pub mod input;
pub mod keymap;
pub mod port_conformance;
pub mod ports;
pub mod server_loop;
pub mod session;
pub mod trusted_presentation;

#[cfg(feature = "call-probes")]
pub use kosmo_compositor::{probe, probes};

pub use activation::{
    ActivationError, ActivationOutcome, ActivationTokenId, ActivationTokenSnapshot,
    ActivationTokenStatus, ActivationTracker, DEFAULT_ACTIVATION_TTL_NS,
    DEFAULT_MAX_ACTIVATION_TOKENS,
};
pub use capture_gate::CaptureGate;
#[cfg(feature = "test-capture")]
pub use capture_gate::{CAPTURE_SUBSTITUTE_RGBA, CaptureError, apply_uncapturable_mask};
pub use frame_schedule::{
    DEFAULT_COMP_ESTIMATE_NS, DEFAULT_HOST_PRESENTATION_CAPACITY, DEFAULT_SAFETY_MARGIN_NS,
    DEFAULT_TE_TRANSFER_WINDOW_NS, DEFAULT_TRACE_CAPACITY, HostFeedbackError,
    HostPresentationRecord, HostPresentationRing, MAX_FRAME_CREDITS, MAX_IN_FLIGHT_PER_OUTPUT,
    OutputScheduleState, PresentationHardwareFlags, SERVER_TRACE_POINTS, SyncSourceKind,
    TraceOutcome, TracePointDescriptor, TracePointKind, TraceRecord, TraceRing,
};
pub use input::{InputPipeline, PipelineAction};
pub use keymap::{
    DEFAULT_CHECK_KEY, DEFAULT_LONG_PRESS_THRESHOLD_NS, DEFAULT_REPEAT_DELAY_NS,
    DEFAULT_REPEAT_INTERVAL_NS, DEFAULT_STOP_KEY, DEFAULT_SWITCH_KEY, InputSettings, KeyEntry,
    Keymap, KeymapError, LayerKey, LayerKeyDef, LayerMask, LayerMode, LongPressParams,
    RepeatParams, TimingKind, encode_mod_set, host_us_keymap, pc_modifier_info,
};
pub use kosmo_clipboard::{
    DEFAULT_MAX_PENDING_READS, DEFAULT_PROVIDER_QUOTA_BYTES, Limits as ClipboardLimits,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES,
};
pub use kosmo_wm::{
    DEFAULT_STATUS_BAR_HEIGHT, DEFAULT_TRUSTED_BAR_HEIGHT, DialogModality, MAX_MODAL_DEPTH,
    MAX_PAGE_SLOTS, MAX_POPUP_DEPTH, NavigationAction, NoopPolicy, PageLayoutSpec, PageSlotId,
    PageSplit, PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer, PolicyOutputId,
    PolicyRect, PolicyRejectionReason, PolicyRole, PolicySessionId, PolicyViewId, PopupAnchor,
    RegionTarget, WindowPolicy,
};
pub use port_conformance::{
    PORT_CHECK_COUNT, PortCheckId, PortCheckReport, PortConformanceDriver, PortConformanceReport,
    run_port_conformance,
};
pub use ports::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DeviceEpoch, DeviceError,
    DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode, HostPartsMut,
    InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint, MAX_COMMIT_RECTS, MAX_OUTPUTS,
    MAX_PRESSED, OutputId, OutputInfo, PanelPower, PeerId, PixelFormatSet, ReservedKeyEntry,
    Scanout, ScanoutId, ScanoutRect, ServerHost, ServerWaitEnd, SessionTransport, StopError,
    StopId, StopPort, StopProgress, StopRejected, StopReport, StopRequest, StopScope, Transform,
    TransformSet, TransportError,
};
pub use server_loop::{
    DEFAULT_BG, REQ_PER_ROUND, RoundReport, ServerLoop, ServerLoopConfig, ServerLoopError,
};
pub use session::{
    CLIPBOARD_DELIVERY_TIMEOUT_NS, ConformanceServer, ConformanceStep,
    DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS, DEFAULT_VIRTUAL_REFRESH_MILLIHZ, LatchedSurfaceCopy,
    LogicalOutputMeta, MAX_RESERVED_SHELL_EVENTS, PeerPolicy, PendingOutputChange, PolicyTable,
    ReservedRecordOutcome, ServerCore, ServerError, ServerInitError, ServerSessionId, SessionState,
};
pub use trusted_presentation::{
    AppBitmapRegistry, BitmapRef, BlitReport, FALLBACK_APP_ID_TAG, FallbackAppIdRejected,
    OwnedBitmap, TrustedAssetError, TrustedAssets, TrustedPresentation, blit_output_plan,
    fallback_app_id, is_fallback_app_id,
};
