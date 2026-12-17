//! Conformance suite skeleton and Wayland table verification for display protocol v0.
//!
//! This crate defines the 36 numbered protocol requirements ([`REQUIREMENTS`]:
//! `1..=18` baseline core v1, `19..=30` compatible v2 and shell-v2 additions,
//! and `31..=36` reconnect and epoch rules),
//! server and client conformance traits ([`ServerConformance`], [`ClientConformance`],
//! [`ServerConformanceV2`], and [`ClientConformanceV2`]), per-object check runners,
//! and in-memory loopback stubs ([`LoopbackServer`] and [`LoopbackClient`]) that
//! verify all 36 requirements.

#![forbid(unsafe_code)]

pub mod checks;
pub mod harness;
pub mod report;
pub mod requirements;
pub mod stub;

pub use checks::{
    run_client_conformance, run_full_client_conformance, run_full_server_conformance,
    run_server_conformance, run_v2_client_conformance, run_v2_server_conformance,
};
pub use harness::{
    ClientConformance, ClientConformanceV2, ClientOutcome, ServerConformance, ServerConformanceV2,
    ServerStep,
};
pub use report::{ConformanceReport, Failure, RequirementReport};
pub use requirements::{
    BASE_REQUIREMENT_COUNT, ConformanceSide, REQUIREMENT_COUNT, REQUIREMENTS, Requirement,
    requirement,
};
pub use stub::{LoopbackClient, LoopbackServer};
