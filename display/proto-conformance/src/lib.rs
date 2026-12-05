//! Conformance suite skeleton and Wayland table verification for display protocol v0.
//!
//! This crate defines the 18 numbered protocol requirements ([`REQUIREMENTS`]),
//! server and client conformance traits ([`ServerConformance`] and
//! [`ClientConformance`]), per-object check runners ([`run_server_conformance`]
//! and [`run_client_conformance`]), and in-memory loopback stubs
//! ([`LoopbackServer`] and [`LoopbackClient`]) that verify all 18 requirements.

#![forbid(unsafe_code)]

pub mod checks;
pub mod harness;
pub mod report;
pub mod requirements;
pub mod stub;

pub use checks::{run_client_conformance, run_server_conformance};
pub use harness::{ClientConformance, ClientOutcome, ServerConformance, ServerStep};
pub use report::{ConformanceReport, Failure, RequirementReport};
pub use requirements::{
    ConformanceSide, REQUIREMENT_COUNT, REQUIREMENTS, Requirement, requirement,
};
pub use stub::{LoopbackClient, LoopbackServer};
