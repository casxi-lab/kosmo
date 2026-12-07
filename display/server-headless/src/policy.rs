//! Stand-in fullscreen window policy for headless server runs.

use kosmo_scene::{Layer, Rect};
use kosmo_server::{
    PolicyDecision, PolicyEvent, PolicyOutputId, PolicySessionId, PolicyViewId, WindowPolicy,
};

/// Stand-in [`WindowPolicy`] that places every newly created view fullscreen
/// on the configured output (`Layer::Application`), focuses and sets foreground
/// to the newest view/session, and falls back to the most recent remaining
/// view/session when a view or session disappears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullscreenPolicy {
    output: PolicyOutputId,
    width: u32,
    height: u32,
    views: Vec<(PolicyViewId, PolicySessionId)>,
    focused: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
}

impl FullscreenPolicy {
    /// Creates a [`FullscreenPolicy`] targeting output `0` at `width x height`.
    pub const fn new(width: u32, height: u32) -> Self {
        Self::with_output(PolicyOutputId(0), width, height)
    }

    /// Creates a [`FullscreenPolicy`] targeting `output` at `width x height`.
    pub const fn with_output(output: PolicyOutputId, width: u32, height: u32) -> Self {
        Self {
            output,
            width,
            height,
            views: Vec::new(),
            focused: None,
            foreground: None,
        }
    }

    /// Returns the currently focused view tracked by the policy.
    pub const fn focused_view(&self) -> Option<PolicyViewId> {
        self.focused
    }

    /// Returns the current foreground session tracked by the policy.
    pub const fn foreground_session(&self) -> Option<PolicySessionId> {
        self.foreground
    }

    fn place_fullscreen(&self, view: PolicyViewId) -> PolicyDecision {
        PolicyDecision::Place {
            view,
            output: self.output,
            layer: Layer::Application,
            rect: Rect::new(0, 0, self.width, self.height),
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
                if output == self.output {
                    self.width = width;
                    self.height = height;
                    for &(view, _) in &self.views {
                        out.push(self.place_fullscreen(view));
                    }
                }
            }
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => {
                if role.shell && !role.application {
                    out.push(PolicyDecision::Place {
                        view,
                        output: self.output,
                        layer: Layer::Shell,
                        rect: Rect::new(0, 0, self.width, self.height),
                    });
                    return;
                }
                self.views.retain(|&(v, _)| v != view);
                self.views.push((view, session));
                self.focused = Some(view);
                self.foreground = Some(session);
                out.push(self.place_fullscreen(view));
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(session),
                });
            }
            PolicyEvent::ViewDestroyed { session, view } => {
                self.views.retain(|&(v, _)| v != view);
                let fallback = self.views.last().copied();
                if self.focused == Some(view) {
                    let next_view = fallback.map(|(v, _)| v);
                    self.focused = next_view;
                    out.push(PolicyDecision::SetFocus { view: next_view });

                    let next_session = fallback.map(|(_, s)| s);
                    if self.foreground != next_session {
                        self.foreground = next_session;
                        out.push(PolicyDecision::SetForeground {
                            session: next_session,
                        });
                    }
                } else if self.foreground == Some(session)
                    && !self.views.iter().any(|&(_, s)| s == session)
                {
                    let next_session = fallback.map(|(_, s)| s);
                    self.foreground = next_session;
                    out.push(PolicyDecision::SetForeground {
                        session: next_session,
                    });
                }
            }
            PolicyEvent::SessionClosed { session } => {
                let focus_lost = self
                    .focused
                    .is_some_and(|fv| self.views.iter().any(|&(v, s)| v == fv && s == session));
                self.views.retain(|&(_, s)| s != session);
                let fallback = self.views.last().copied();
                if focus_lost {
                    let next_view = fallback.map(|(v, _)| v);
                    self.focused = next_view;
                    out.push(PolicyDecision::SetFocus { view: next_view });
                }
                if self.foreground == Some(session) {
                    let next_session = fallback.map(|(_, s)| s);
                    self.foreground = next_session;
                    out.push(PolicyDecision::SetForeground {
                        session: next_session,
                    });
                }
            }
            PolicyEvent::FocusHolderLost { previous } => {
                self.views.retain(|&(v, _)| v != previous);
                if self.focused == Some(previous) {
                    let fallback = self.views.last().copied();
                    let next_view = fallback.map(|(v, _)| v);
                    let next_session = fallback.map(|(_, s)| s);
                    self.focused = next_view;
                    out.push(PolicyDecision::SetFocus { view: next_view });
                    if self.foreground != next_session {
                        self.foreground = next_session;
                        out.push(PolicyDecision::SetForeground {
                            session: next_session,
                        });
                    }
                }
            }
            PolicyEvent::ShellActivateView { view } => {
                if let Some((target_view, target_sess)) =
                    self.views.iter().find(|&&(v, _)| v == view).copied()
                {
                    self.views.retain(|&(v, _)| v != target_view);
                    self.views.push((target_view, target_sess));
                    self.focused = Some(target_view);
                    self.foreground = Some(target_sess);
                    out.push(PolicyDecision::Raise { view: target_view });
                    out.push(PolicyDecision::SetFocus {
                        view: Some(target_view),
                    });
                    out.push(PolicyDecision::SetForeground {
                        session: Some(target_sess),
                    });
                }
            }
            PolicyEvent::GlobalKey { .. } | _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use kosmo_proto::SessionRole;

    use super::*;

    #[test]
    fn places_newest_fullscreen_and_falls_back_on_destroy() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: SessionRole::APPLICATION,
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
                    layer: Layer::Application,
                    rect: Rect::new(0, 0, 800, 480),
                },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s2,
                view: v2,
                role: SessionRole::APPLICATION,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));

        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s2,
                view: v2,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        out.clear();
        policy.handle(PolicyEvent::SessionClosed { session: s1 }, &mut out);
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
}
