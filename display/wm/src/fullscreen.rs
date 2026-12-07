//! Single-area fullscreen window and focus policy.

use crate::{
    PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer, PolicyOutputId, PolicyRect,
    PolicyRole, PolicySessionId, PolicyViewId, WindowPolicy,
};

/// Default top status-bar height in pixels reserved when a shell view is present.
pub const DEFAULT_STATUS_BAR_HEIGHT: u32 = 24;

/// Single-area fullscreen [`WindowPolicy`].
///
/// When no shell views exist, application views occupy the entire output
/// `(0, 0, width, height)`. When at least one shell view exists and the
/// effective status-bar height is non-zero, shell views occupy the top strip
/// `(0, 0, width, bar_h)` on [`PolicyLayer::Shell`] and application views
/// occupy the non-overlapping remaining area `(0, bar_h, width, height - bar_h)`
/// on [`PolicyLayer::Application`]. Shell views never steal keyboard focus or
/// foreground session ownership.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullscreenPolicy {
    output: PolicyOutputId,
    width: u32,
    height: u32,
    status_bar_height: u32,
    app_views: Vec<(PolicyViewId, PolicySessionId)>,
    shell_views: Vec<(PolicyViewId, PolicySessionId)>,
    mru: Vec<PolicyViewId>,
    focused: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
}

impl FullscreenPolicy {
    /// Creates a [`FullscreenPolicy`] targeting output `0` at `width x height`
    /// with [`DEFAULT_STATUS_BAR_HEIGHT`].
    pub const fn new(width: u32, height: u32) -> Self {
        Self::with_output(PolicyOutputId(0), width, height)
    }

    /// Creates a [`FullscreenPolicy`] targeting `output` at `width x height`
    /// with [`DEFAULT_STATUS_BAR_HEIGHT`].
    pub const fn with_output(output: PolicyOutputId, width: u32, height: u32) -> Self {
        Self {
            output,
            width,
            height,
            status_bar_height: DEFAULT_STATUS_BAR_HEIGHT,
            app_views: Vec::new(),
            shell_views: Vec::new(),
            mru: Vec::new(),
            focused: None,
            foreground: None,
        }
    }

    /// Overrides the reserved top status-bar height used when shell views exist.
    pub const fn with_status_bar_height(mut self, height: u32) -> Self {
        self.status_bar_height = height;
        self
    }

    /// Returns the currently focused application view tracked by the policy.
    pub const fn focused_view(&self) -> Option<PolicyViewId> {
        self.focused
    }

    /// Returns the current foreground session tracked by the policy.
    pub const fn foreground_session(&self) -> Option<PolicySessionId> {
        self.foreground
    }

    /// Returns the configured top status-bar height.
    pub const fn status_bar_height(&self) -> u32 {
        self.status_bar_height
    }

    /// Returns the current `(width, height)` of the tracked output.
    pub const fn output_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    const fn has_valid_output(&self) -> bool {
        self.width > 0 && self.height > 0
    }

    const fn clamped_bar_height(&self) -> u32 {
        let max_bar = self.height.saturating_sub(1);
        if self.status_bar_height < max_bar {
            self.status_bar_height
        } else {
            max_bar
        }
    }

    const fn shell_rect(&self) -> PolicyRect {
        let bar_h = self.clamped_bar_height();
        if bar_h > 0 {
            PolicyRect::new(0, 0, self.width, bar_h)
        } else {
            PolicyRect::new(0, 0, self.width, self.height)
        }
    }

    fn app_rect(&self) -> PolicyRect {
        if self.shell_views.is_empty() {
            return PolicyRect::new(0, 0, self.width, self.height);
        }
        let bar_h = self.clamped_bar_height();
        if bar_h > 0 {
            PolicyRect::new(0, bar_h, self.width, self.height - bar_h)
        } else {
            PolicyRect::new(0, 0, self.width, self.height)
        }
    }

    fn place_decision(
        &self,
        view: PolicyViewId,
        layer: PolicyLayer,
        rect: PolicyRect,
    ) -> PolicyDecision {
        PolicyDecision::Place {
            view,
            output: self.output,
            layer,
            rect,
        }
    }

    fn touch_mru(&mut self, view: PolicyViewId) {
        self.mru.retain(|&v| v != view);
        self.mru.push(view);
    }

    fn fallback_app_view(&self) -> Option<(PolicyViewId, PolicySessionId)> {
        for &view in self.mru.iter().rev() {
            if let Some(entry) = self.app_views.iter().find(|&&(v, _)| v == view).copied() {
                return Some(entry);
            }
        }
        self.app_views.last().copied()
    }

    fn apply_focus_fallback(
        &mut self,
        fallback: Option<(PolicyViewId, PolicySessionId)>,
        out: &mut Vec<PolicyDecision>,
    ) {
        match fallback {
            Some((fb_view, fb_sess)) => {
                self.touch_mru(fb_view);
                self.focused = Some(fb_view);
                if self.has_valid_output() {
                    out.push(PolicyDecision::Raise { view: fb_view });
                }
                out.push(PolicyDecision::SetFocus {
                    view: Some(fb_view),
                });
                if self.foreground != Some(fb_sess) {
                    self.foreground = Some(fb_sess);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(fb_sess),
                    });
                }
            }
            None => {
                self.focused = None;
                out.push(PolicyDecision::SetFocus { view: None });
                if self.foreground.is_some() {
                    self.foreground = None;
                    out.push(PolicyDecision::SetForeground { session: None });
                }
            }
        }
    }
}

impl WindowPolicy for FullscreenPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::OutputConfigured {
                output,
                width,
                height,
            } => {
                if output != self.output {
                    return;
                }
                self.width = width;
                self.height = height;
                if !self.has_valid_output() {
                    return;
                }
                let shell_rect = self.shell_rect();
                for &(view, _) in &self.shell_views {
                    out.push(self.place_decision(view, PolicyLayer::Shell, shell_rect));
                }
                let app_rect = self.app_rect();
                for &(view, _) in &self.app_views {
                    out.push(self.place_decision(view, PolicyLayer::Application, app_rect));
                }
            }
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => match role {
                PolicyRole::Shell => {
                    let had_shell = !self.shell_views.is_empty();
                    self.shell_views.retain(|&(v, _)| v != view);
                    self.shell_views.push((view, session));
                    if !self.has_valid_output() {
                        return;
                    }
                    let shell_rect = self.shell_rect();
                    out.push(self.place_decision(view, PolicyLayer::Shell, shell_rect));
                    if !had_shell && self.clamped_bar_height() > 0 {
                        let app_rect = self.app_rect();
                        for &(app_view, _) in &self.app_views {
                            out.push(self.place_decision(
                                app_view,
                                PolicyLayer::Application,
                                app_rect,
                            ));
                        }
                    }
                }
                PolicyRole::Application => {
                    self.app_views.retain(|&(v, _)| v != view);
                    self.app_views.push((view, session));
                    self.touch_mru(view);
                    self.focused = Some(view);
                    self.foreground = Some(session);
                    if self.has_valid_output() {
                        let app_rect = self.app_rect();
                        out.push(self.place_decision(view, PolicyLayer::Application, app_rect));
                        if self.app_views.len() > 1 {
                            out.push(PolicyDecision::Raise { view });
                        }
                    }
                    out.push(PolicyDecision::SetFocus { view: Some(view) });
                    out.push(PolicyDecision::SetForeground {
                        session: Some(session),
                    });
                }
            },
            PolicyEvent::ShellActivateView { view } => {
                let Some((target_view, target_sess)) =
                    self.app_views.iter().find(|&&(v, _)| v == view).copied()
                else {
                    return;
                };
                if self.focused == Some(target_view) {
                    return;
                }
                self.touch_mru(target_view);
                self.focused = Some(target_view);
                self.foreground = Some(target_sess);
                if self.has_valid_output() {
                    out.push(PolicyDecision::Raise { view: target_view });
                }
                out.push(PolicyDecision::SetFocus {
                    view: Some(target_view),
                });
                out.push(PolicyDecision::SetForeground {
                    session: Some(target_sess),
                });
            }
            PolicyEvent::GlobalKey {
                kind: PolicyGlobalKey::Switch | PolicyGlobalKey::System,
                ..
            } => {
                if self.app_views.len() <= 1 {
                    return;
                }
                let current_idx = self
                    .focused
                    .and_then(|fv| self.app_views.iter().position(|&(v, _)| v == fv))
                    .unwrap_or(self.app_views.len() - 1);
                let next_idx = (current_idx + 1) % self.app_views.len();
                let (next_view, next_sess) = self.app_views[next_idx];
                self.touch_mru(next_view);
                self.focused = Some(next_view);
                self.foreground = Some(next_sess);
                if self.has_valid_output() {
                    out.push(PolicyDecision::Raise { view: next_view });
                }
                out.push(PolicyDecision::SetFocus {
                    view: Some(next_view),
                });
                out.push(PolicyDecision::SetForeground {
                    session: Some(next_sess),
                });
            }
            PolicyEvent::ViewDestroyed { session, view } => {
                if self.shell_views.iter().any(|&(v, _)| v == view) {
                    let bar_h_before = self.clamped_bar_height();
                    self.shell_views.retain(|&(v, _)| v != view);
                    if self.shell_views.is_empty() && bar_h_before > 0 && self.has_valid_output() {
                        let app_rect = self.app_rect();
                        for &(app_view, _) in &self.app_views {
                            out.push(self.place_decision(
                                app_view,
                                PolicyLayer::Application,
                                app_rect,
                            ));
                        }
                    }
                    return;
                }
                self.app_views.retain(|&(v, _)| v != view);
                self.mru.retain(|&v| v != view);
                let fallback = self.fallback_app_view();
                if self.focused == Some(view) {
                    self.apply_focus_fallback(fallback, out);
                } else if self.foreground == Some(session)
                    && !self.app_views.iter().any(|&(_, s)| s == session)
                {
                    let next_session = fallback.map(|(_, s)| s);
                    if self.foreground != next_session {
                        self.foreground = next_session;
                        out.push(PolicyDecision::SetForeground {
                            session: next_session,
                        });
                    }
                }
            }
            PolicyEvent::SessionClosed { session } => {
                let had_shell = !self.shell_views.is_empty();
                let bar_h_before = self.clamped_bar_height();
                self.shell_views.retain(|&(_, s)| s != session);
                let shell_cleared = had_shell && self.shell_views.is_empty() && bar_h_before > 0;

                let focus_lost = self
                    .focused
                    .is_some_and(|fv| self.app_views.iter().any(|&(v, s)| v == fv && s == session));
                self.app_views.retain(|&(v, s)| {
                    if s == session {
                        self.mru.retain(|&mv| mv != v);
                        false
                    } else {
                        true
                    }
                });

                if shell_cleared && self.has_valid_output() {
                    let app_rect = self.app_rect();
                    for &(app_view, _) in &self.app_views {
                        out.push(self.place_decision(app_view, PolicyLayer::Application, app_rect));
                    }
                }

                let fallback = self.fallback_app_view();
                if focus_lost {
                    self.apply_focus_fallback(fallback, out);
                } else if self.foreground == Some(session) {
                    let next_session = fallback.map(|(_, s)| s);
                    if self.foreground != next_session {
                        self.foreground = next_session;
                        out.push(PolicyDecision::SetForeground {
                            session: next_session,
                        });
                    }
                }
            }
            PolicyEvent::FocusHolderLost { previous } => {
                self.app_views.retain(|&(v, _)| v != previous);
                self.mru.retain(|&v| v != previous);
                if self.focused == Some(previous) {
                    let fallback = self.fallback_app_view();
                    self.apply_focus_fallback(fallback, out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use kosmo_types::{HidUsage, MonoTime};

    use super::*;
    use crate::NoopPolicy;

    #[test]
    fn wm01_first_app_view_fullscreen() {
        let mut policy = FullscreenPolicy::new(800, 480);
        assert_eq!(policy.output_size(), (800, 480));
        assert_eq!(policy.status_bar_height(), DEFAULT_STATUS_BAR_HEIGHT);
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);

        let mut out = Vec::new();
        let (s1, v1) = (PolicySessionId(1), PolicyViewId(10));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );

        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );
    }

    #[test]
    fn wm02_second_app_view_takes_fullscreen() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s2,
                view: v2,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v2,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::Raise { view: v2 },
                PolicyDecision::SetFocus { view: Some(v2) },
                PolicyDecision::SetForeground { session: Some(s2) },
            ]
        );
    }

    #[test]
    fn wm03_shell_activate_switches_view() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();

        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v1 },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );
    }

    #[test]
    fn wm04_global_switch_key_cycles_apps() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let usage = HidUsage::new(0x07, 0x2B);

        // Zero or one app view -> no-op.
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(10),
            },
            &mut out,
        );
        assert!(out.is_empty());

        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v3) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(20),
            },
            &mut out,
        );
        assert!(out.is_empty());

        for (session, view) in [(s2, v2), (s3, v3)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        // Currently focused: v3 (index 2). Cycling visits v1 -> v2 -> v3.
        for (expected_view, expected_sess, kind, t) in [
            (v1, s1, PolicyGlobalKey::Switch, 30),
            (v2, s2, PolicyGlobalKey::System, 40),
            (v3, s3, PolicyGlobalKey::Switch, 50),
        ] {
            out.clear();
            policy.handle(
                PolicyEvent::GlobalKey {
                    usage,
                    kind,
                    time: MonoTime::from_nanos(t),
                },
                &mut out,
            );
            assert_eq!(policy.focused_view(), Some(expected_view));
            assert_eq!(policy.foreground_session(), Some(expected_sess));
            assert_eq!(
                out,
                vec![
                    PolicyDecision::Raise {
                        view: expected_view
                    },
                    PolicyDecision::SetFocus {
                        view: Some(expected_view)
                    },
                    PolicyDecision::SetForeground {
                        session: Some(expected_sess)
                    },
                ]
            );
        }
    }

    #[test]
    fn wm05_activate_focused_view_idempotent() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, v1) = (PolicySessionId(1), PolicyViewId(10));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();

        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
    }

    #[test]
    fn wm06_activate_invalid_or_shell_view_ignored() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );

        for target in [PolicyViewId(999), v_shell] {
            out.clear();
            policy.handle(PolicyEvent::ShellActivateView { view: target }, &mut out);
            assert!(out.is_empty());
            assert_eq!(policy.focused_view(), Some(v_app));
            assert_eq!(policy.foreground_session(), Some(s_app));
        }
    }

    #[test]
    fn wm07_shell_status_bar_coexists_without_stealing_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell, v_app2) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();

        // Creating the first shell view places it in the top status bar and shrinks
        // existing application views to the remaining non-overlapping area without
        // stealing focus or foreground.
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 800, 24),
                },
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 800, 456),
                },
            ]
        );

        // Subsequent application views also land in the remaining non-overlapping area.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app2,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_app2,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 800, 456),
                },
                PolicyDecision::Raise { view: v_app2 },
                PolicyDecision::SetFocus { view: Some(v_app2) },
                PolicyDecision::SetForeground {
                    session: Some(s_app)
                },
            ]
        );

        // With status_bar_height == 0, both shell and app get full output without re-placing apps.
        let mut zero_bar = FullscreenPolicy::new(800, 480).with_status_bar_height(0);
        out.clear();
        zero_bar.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();
        zero_bar.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_shell,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Shell,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );
    }

    #[test]
    fn wm08_output_resize_relayouts_all_views() {
        let mut policy = FullscreenPolicy::with_output(PolicyOutputId(1), 800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        out.clear();

        // Unrelated output is ignored.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 320,
                height: 240,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.output_size(), (800, 480));

        // Tracked output resize re-places shell and app views.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 640,
                height: 360,
            },
            &mut out,
        );
        assert_eq!(policy.output_size(), (640, 360));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(1),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 640, 24),
                },
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(1),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 640, 336),
                },
            ]
        );
    }

    #[test]
    fn wm09_focused_view_disappeared_fallback_and_empty() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v3) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));

        for (session, view) in [(s1, v1), (s2, v2), (s3, v3)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        // Activate v1 so MRU order is [v2, v3, v1].
        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        out.clear();

        // Destroying focused v1 falls back to v3 (most recently focused remaining view).
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: v1,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v3));
        assert_eq!(policy.foreground_session(), Some(s3));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v3 },
                PolicyDecision::SetFocus { view: Some(v3) },
                PolicyDecision::SetForeground { session: Some(s3) },
            ]
        );

        // Destroying v3 falls back to v2.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s3,
                view: v3,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v2 },
                PolicyDecision::SetFocus { view: Some(v2) },
                PolicyDecision::SetForeground { session: Some(s2) },
            ]
        );

        // Destroying the last view clears focus and foreground.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s2,
                view: v2,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: None },
                PolicyDecision::SetForeground { session: None },
            ]
        );
    }

    #[test]
    fn wm10_session_closed_and_focus_holder_lost() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v3) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));

        for (session, view) in [(s1, v1), (s2, v2), (s3, v3)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();

        // Closing focused session s3 falls back to v2/s2.
        policy.handle(PolicyEvent::SessionClosed { session: s3 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v2 },
                PolicyDecision::SetFocus { view: Some(v2) },
                PolicyDecision::SetForeground { session: Some(s2) },
            ]
        );

        // Follow-up FocusHolderLost for already-gone v3 emits no duplicate decisions.
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v3 }, &mut out);
        assert!(out.is_empty());

        // Standalone FocusHolderLost for live focused v2 falls back to v1/s1.
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v2 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v1 },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        // Standalone FocusHolderLost for the final view clears focus and foreground.
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v1 }, &mut out);
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: None },
                PolicyDecision::SetForeground { session: None },
            ]
        );
    }

    #[test]
    fn zero_dimension_output_emits_no_empty_place() {
        let mut policy = FullscreenPolicy::new(0, 480);
        let mut out = Vec::new();
        let (s1, v1, v_shell) = (PolicySessionId(1), PolicyViewId(1), PolicyViewId(2));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert!(out.is_empty());

        // Resizing to zero dimensions also emits no Place decisions.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 0,
            },
            &mut out,
        );
        assert!(out.is_empty());

        // Resizing to a valid output places both shell and app views.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 320,
                height: 200,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 320, 24),
                },
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 320, 176),
                },
            ]
        );
    }

    #[test]
    fn shell_destroy_and_close_restore_fullscreen_app_area() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        out.clear();

        // Destroying the shell view restores full output to app views without touching focus.
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: v_shell,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );

        // Recreate shell view then close the shell session -> also restores fullscreen.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: PolicyViewId(21),
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        out.clear();
        policy.handle(PolicyEvent::SessionClosed { session: s_shell }, &mut out);
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );
    }

    #[test]
    fn destroying_non_focused_app_view_preserves_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();

        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: v1,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
    }

    #[test]
    fn noop_policy_emits_nothing() {
        let mut noop = NoopPolicy;
        let mut out = Vec::new();
        noop.handle(
            PolicyEvent::ViewCreated {
                session: PolicySessionId(1),
                view: PolicyViewId(1),
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert!(out.is_empty());
    }
}
