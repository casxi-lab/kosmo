//! Independent reference model of the trusted indicator pure core.
//!
//! Written directly from the trusted indicator specification rules using plain
//! scope indices and `BTreeSet`, without calling into `kosmo_indicator`'s
//! internal state machine or layout helpers.

use std::collections::BTreeSet;

use crate::Action;
use crate::record::{AssetToken, Observed, OutputSummary, ScopePolicy, ScopeShell, Seen};

/// Independent reference state of the trusted indicator within the finite scope.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    policy: ScopePolicy,
    capture_active: bool,
    foreground_app: Option<usize>,
    shell_health: ScopeShell,
    check_key_held: bool,
    outputs: BTreeSet<usize>,
}

impl Model {
    /// Initial fail-closed root state: `Unknown`, capture inactive, no
    /// foreground application, healthy shell, verification key released, and
    /// no configured outputs.
    pub fn root() -> Model {
        Model {
            policy: ScopePolicy::Unknown,
            capture_active: false,
            foreground_app: None,
            shell_health: ScopeShell::Healthy,
            check_key_held: false,
            outputs: BTreeSet::new(),
        }
    }

    /// Applies `action` according to the specification rules and returns the
    /// expected canonical outcome.
    pub fn step(&mut self, action: Action) -> Seen {
        match action {
            Action::PolicyUnknown | Action::PolicyDisconnect => {
                self.policy = ScopePolicy::Unknown;
            }
            Action::PolicyNormal => {
                self.policy = ScopePolicy::Normal;
            }
            Action::PolicyRestricted => {
                self.policy = ScopePolicy::Restricted7F3A42;
            }
            Action::PolicyInvalidShortCode => {
                return Seen::Rejected("invalid-short-code-char");
            }
            Action::CaptureOn => {
                self.capture_active = true;
            }
            Action::CaptureOff => {
                self.capture_active = false;
            }
            Action::ForegroundNone => {
                self.foreground_app = None;
            }
            Action::ForegroundApp(app) => {
                self.foreground_app = Some(app);
            }
            Action::ShellHealthy => {
                self.shell_health = ScopeShell::Healthy;
            }
            Action::ShellUnresponsive => {
                self.shell_health = ScopeShell::Unresponsive;
            }
            Action::CheckHold => {
                self.check_key_held = true;
            }
            Action::CheckRelease => {
                self.check_key_held = false;
            }
            Action::ConfigOutput(output) => {
                self.outputs.insert(output);
            }
            Action::ConfigEmptyRect => {
                return Seen::Rejected("empty-rect");
            }
            Action::RemoveOutput0 => {
                if !self.outputs.remove(&0) {
                    return Seen::Rejected("unknown-output");
                }
            }
        }
        Seen::Accepted(self.expected_plan())
    }

    /// Pure projection from current reference state to expected per-output
    /// asset lists in ascending output order.
    pub fn expected_plan(&self) -> Vec<OutputSummary> {
        let mut plans = Vec::with_capacity(self.outputs.len());
        for &output in &self.outputs {
            let mut assets = Vec::new();
            assets.push(AssetToken::BackgroundStrip);
            match self.policy {
                ScopePolicy::Unknown => assets.push(AssetToken::StatusUnknown),
                ScopePolicy::Normal => assets.push(AssetToken::StatusNormal),
                ScopePolicy::Restricted7F3A42 => {
                    assets.push(AssetToken::StatusRestricted);
                    for ch in ['7', 'F', '3', 'A'] {
                        assets.push(AssetToken::ShortGlyph(ch));
                    }
                    for ch in ['0', '0', ':', '4', '2'] {
                        assets.push(AssetToken::TimerGlyph(ch));
                    }
                }
            }
            assets.push(if self.capture_active {
                AssetToken::CaptureActive
            } else {
                AssetToken::CaptureInactive
            });
            if self.shell_health == ScopeShell::Unresponsive {
                assets.push(AssetToken::DegradedStop);
                assets.push(AssetToken::DegradedSwitch);
            }
            if self.check_key_held {
                match self.foreground_app {
                    Some(app) => assets.push(AssetToken::ForegroundOwner(app)),
                    None => assets.push(AssetToken::ForegroundNone),
                }
            }
            plans.push(OutputSummary { output, assets });
        }
        plans
    }

    /// Returns the canonical observable projection of the reference model.
    pub fn observed(&self) -> Observed {
        Observed {
            policy: self.policy,
            capture_active: self.capture_active,
            foreground_app: self.foreground_app,
            shell_health: self.shell_health,
            check_key_held: self.check_key_held,
            outputs: self.outputs.iter().copied().collect(),
        }
    }
}
