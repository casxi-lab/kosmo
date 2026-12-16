//! Conformance failure and report types.

use core::fmt;

use kosmo_proto::InterfaceId;

use crate::requirements::{ConformanceSide, requirement};

/// A failed conformance check for a numbered requirement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// 1-based requirement number (`1..=30`).
    pub requirement: u8,
    /// Human-readable description of what differed from the protocol contract.
    pub reason: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let title = requirement(self.requirement).map_or("unknown requirement", |req| req.title);
        write!(
            f,
            "requirement {} ({title}) failed: {}",
            self.requirement, self.reason
        )
    }
}

/// Outcome of checking one requirement on a conformance target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequirementReport {
    /// 1-based requirement number (`1..=30`).
    pub number: u8,
    /// Owning protocol object interface.
    pub object: InterfaceId,
    /// Peer side(s) covered by this requirement.
    pub side: ConformanceSide,
    /// `Ok(())` if passed, `Err(Failure)` if violated.
    pub outcome: Result<(), Failure>,
}

/// Ordered collection of conformance check outcomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConformanceReport {
    /// Reports in requirement number order.
    pub reports: Vec<RequirementReport>,
}

impl ConformanceReport {
    /// Total number of checks in this report.
    pub fn len(&self) -> usize {
        self.reports.len()
    }

    /// Whether the report contains no checks.
    pub fn is_empty(&self) -> bool {
        self.reports.is_empty()
    }

    /// Number of passing checks.
    pub fn passed_count(&self) -> usize {
        self.reports
            .iter()
            .filter(|report| report.outcome.is_ok())
            .count()
    }

    /// Whether every check in this report passed.
    pub fn all_passed(&self) -> bool {
        self.reports.iter().all(|report| report.outcome.is_ok())
    }

    /// Numbers of all failing checks, in order.
    pub fn failing(&self) -> Vec<u8> {
        self.reports
            .iter()
            .filter_map(|report| report.outcome.as_ref().err().map(|f| f.requirement))
            .collect()
    }

    /// Looks up the report for requirement `number`.
    pub fn get(&self, number: u8) -> Option<&RequirementReport> {
        self.reports.iter().find(|report| report.number == number)
    }
}
