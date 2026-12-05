//! Display server assembly: sessions, roles, quotas, temporary window policy
//! interface, device/transport/stop ports, and server-side port conformance.

#![forbid(unsafe_code)]

pub mod policy;
pub mod port_conformance;
pub mod ports;
pub mod session;

pub use policy::{
    NoopPolicy, PolicyDecision, PolicyEvent, PolicyOutputId, PolicySessionId, PolicyViewId,
    WindowPolicy,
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
pub use session::{
    ConformanceServer, ConformanceStep, PeerPolicy, PolicyTable, ServerCore, ServerError,
    ServerInitError, ServerSessionId, SessionState,
};
