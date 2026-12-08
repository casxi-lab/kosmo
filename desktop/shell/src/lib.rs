//! Graphical shell skeleton of kosmo.
//!
//! `kosmo-shell` lives in layer `S0` of the `desktop/` workspace, depends only
//! on `kosmo-sdk` and `kosmo-client`, and uses zero platform categories. It
//! renders the status bar directly through the framework rendering, text, and
//! controls pipeline (`kosmo-ui`, `kosmo-controls`, `kosmo-text`,
//! `kosmo-render`) and submits frames over [`kosmo_client::ClientSession`]'s
//! privileged `ShellManager` / `ShellSurface` extension without routing
//! extension events through `kosmo-backend-display`.
//!
//! ```
//! use kosmo_client::ChannelTransport;
//! use kosmo_sdk::kosmo_types::MonoTime;
//! use kosmo_shell::{AppLifecycleState, ShellClient};
//!
//! let (mut transport, _server) = ChannelTransport::new_pair(|| MonoTime::from_nanos(0));
//! transport.set_step_hook(|srv| {
//!     let mut buf = [0_u8; 512];
//!     while srv.take_queued(&mut buf).is_some() {}
//!     while let Some((len, mem)) = srv.take_call(&mut buf) {
//!         if let Some(m) = mem {
//!             srv.drop_memory(m);
//!         }
//!         let opcode = u16::from_le_bytes([buf[4], buf[5]]);
//!         let object = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
//!         if object == 1 && opcode == 0 && len >= 8 {
//!             // Session.Welcome advertising ShellManager (0x0100) v1 on 320x240.
//!             let mut w = Vec::with_capacity(44);
//!             w.extend_from_slice(&1_u32.to_le_bytes());
//!             w.extend_from_slice(&0_u16.to_le_bytes());
//!             w.extend_from_slice(&44_u16.to_le_bytes());
//!             w.extend_from_slice(&1_u64.to_le_bytes());
//!             w.extend_from_slice(&2_u32.to_le_bytes());
//!             w.extend_from_slice(&320_u32.to_le_bytes());
//!             w.extend_from_slice(&240_u32.to_le_bytes());
//!             w.extend_from_slice(&1_u32.to_le_bytes());
//!             w.extend_from_slice(&1_u32.to_le_bytes());
//!             w.extend_from_slice(&0x0100_u32.to_le_bytes());
//!             w.extend_from_slice(&1_u32.to_le_bytes());
//!             let _ = srv.reply(&w);
//!         } else {
//!             // Session.Reply(Ok, 0).
//!             let mut r = [0_u8; 16];
//!             r[0..4].copy_from_slice(&1_u32.to_le_bytes());
//!             r[4..6].copy_from_slice(&1_u16.to_le_bytes());
//!             r[6..8].copy_from_slice(&16_u16.to_le_bytes());
//!             let _ = srv.reply(&r);
//!         }
//!     }
//! });
//!
//! let mut shell = ShellClient::connect(transport, None)?;
//! assert_eq!(shell.state().status_text(), "kosmo | ready");
//! shell.register_launch("calc");
//! assert_eq!(
//!     shell.state().app("calc").map(|e| e.state),
//!     Some(AppLifecycleState::Starting)
//! );
//! # Ok::<(), kosmo_shell::ShellError>(())
//! ```

#![forbid(unsafe_code)]

pub mod model;
pub mod runtime;
pub mod view;

pub use model::{
    AppEntry, AppLifecycleState, DEFAULT_STATUS_BAR_HEIGHT, ShellAction, ShellActionOutcome,
    ShellPanelMode, ShellState, StatusPresentation, clamped_status_bar_height, stop_outcome_label,
};
pub use runtime::{ShellClient, ShellError};
pub use view::ShellRenderer;

#[cfg(test)]
mod tests {
    use kosmo_client::{
        ChannelServerEnd, ChannelTransport, ClientError, ObjectId, ShellExtensionEvent,
        ShellStopOutcome, ShellSurfaceRole, ShellViewRole,
    };
    use kosmo_sdk::kosmo_types::MonoTime;

    use crate::{
        AppLifecycleState, DEFAULT_STATUS_BAR_HEIGHT, ShellAction, ShellActionOutcome, ShellClient,
        ShellError, ShellPanelMode, ShellRenderer, ShellState, StatusPresentation,
    };

    fn welcome_frame(width: u32, height: u32, include_shell_manager: bool) -> Vec<u8> {
        let iface_count: u32 = u32::from(include_shell_manager);
        let total_len: u16 = if include_shell_manager { 44 } else { 36 };
        let mut w = Vec::with_capacity(usize::from(total_len));
        w.extend_from_slice(&1_u32.to_le_bytes());
        w.extend_from_slice(&0_u16.to_le_bytes());
        w.extend_from_slice(&total_len.to_le_bytes());
        w.extend_from_slice(&1_u64.to_le_bytes()); // epoch
        w.extend_from_slice(&2_u32.to_le_bytes()); // Rgba8Premul (bit 1)
        w.extend_from_slice(&width.to_le_bytes());
        w.extend_from_slice(&height.to_le_bytes());
        w.extend_from_slice(&1_u32.to_le_bytes()); // session version
        w.extend_from_slice(&iface_count.to_le_bytes());
        if include_shell_manager {
            w.extend_from_slice(&0x0100_u32.to_le_bytes());
            w.extend_from_slice(&1_u32.to_le_bytes());
        }
        w
    }

    fn reply_ok_frame() -> [u8; 16] {
        let mut r = [0_u8; 16];
        r[0..4].copy_from_slice(&1_u32.to_le_bytes());
        r[4..6].copy_from_slice(&1_u16.to_le_bytes());
        r[6..8].copy_from_slice(&16_u16.to_le_bytes());
        r
    }

    fn reply_error_frame(status_code: u16, detail: u32) -> [u8; 16] {
        let mut r = reply_ok_frame();
        r[8..10].copy_from_slice(&status_code.to_le_bytes());
        r[12..16].copy_from_slice(&detail.to_le_bytes());
        r
    }

    fn view_appeared_frame(
        manager: ObjectId,
        view_id: u64,
        session_id: u64,
        role: u32,
    ) -> [u8; 28] {
        let mut f = [0_u8; 28];
        f[0..4].copy_from_slice(&manager.get().to_le_bytes());
        f[4..6].copy_from_slice(&0_u16.to_le_bytes());
        f[6..8].copy_from_slice(&28_u16.to_le_bytes());
        f[8..16].copy_from_slice(&view_id.to_le_bytes());
        f[16..24].copy_from_slice(&session_id.to_le_bytes());
        f[24..28].copy_from_slice(&role.to_le_bytes());
        f
    }

    fn active_view_changed_frame(
        manager: ObjectId,
        view_id: u64,
        session_id: u64,
        focus_gen: u64,
    ) -> [u8; 32] {
        let mut f = [0_u8; 32];
        f[0..4].copy_from_slice(&manager.get().to_le_bytes());
        f[4..6].copy_from_slice(&2_u16.to_le_bytes());
        f[6..8].copy_from_slice(&32_u16.to_le_bytes());
        f[8..16].copy_from_slice(&view_id.to_le_bytes());
        f[16..24].copy_from_slice(&session_id.to_le_bytes());
        f[24..32].copy_from_slice(&focus_gen.to_le_bytes());
        f
    }

    fn shell_configure_frame(shell_surface: ObjectId, width: u32, height: u32) -> [u8; 16] {
        let mut f = [0_u8; 16];
        f[0..4].copy_from_slice(&shell_surface.get().to_le_bytes());
        f[4..6].copy_from_slice(&0_u16.to_le_bytes());
        f[6..8].copy_from_slice(&16_u16.to_le_bytes());
        f[8..12].copy_from_slice(&width.to_le_bytes());
        f[12..16].copy_from_slice(&height.to_le_bytes());
        f
    }

    fn mock_shell_transport(
        width: u32,
        height: u32,
        include_shell_manager: bool,
    ) -> (ChannelTransport, ChannelServerEnd) {
        let (mut transport, server) = ChannelTransport::new_pair(|| MonoTime::from_nanos(0));
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; 512];
            while srv.take_queued(&mut buf).is_some() {}
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let object = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                let opcode = u16::from_le_bytes([buf[4], buf[5]]);
                if object == 1 && opcode == 0 && len >= 8 {
                    let _ = srv.reply(&welcome_frame(width, height, include_shell_manager));
                } else {
                    let _ = srv.reply(&reply_ok_frame());
                }
            }
        });
        (transport, server)
    }

    #[test]
    fn shell_state_covers_four_lifecycle_states_and_deterministic_records() {
        let mut state = ShellState::new(320, 240);
        assert_eq!(state.surface_width(), 320);
        assert_eq!(state.surface_height(), DEFAULT_STATUS_BAR_HEIGHT);
        assert_eq!(state.presentation(), StatusPresentation::Empty);
        assert_eq!(state.status_text(), "kosmo | ready");

        state.register_launch("calc");
        assert_eq!(state.presentation(), StatusPresentation::Starting);
        assert_eq!(state.status_text(), "kosmo | starting calc");

        // Shell views are ignored for the tracked application list.
        assert!(
            !state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 1,
                session_id: 1,
                role: ShellViewRole::Shell,
            })
        );
        assert_eq!(state.apps().len(), 1);

        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 2,
                session_id: 2,
                role: ShellViewRole::Application,
            })
        );
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
                view_id: 2,
                session_id: 2,
                focus_gen: 1,
            })
        );
        assert_eq!(state.presentation(), StatusPresentation::Running);
        assert_eq!(state.app_view_id("calc"), Some(2));
        assert_eq!(state.status_text(), "kosmo | calc [running] view=2 gen=1");

        assert!(state.mark_unresponsive("calc"));
        assert!(!state.mark_unresponsive("calc"));
        assert_eq!(state.presentation(), StatusPresentation::Unresponsive);
        assert_eq!(
            state.status_text(),
            "kosmo | calc [unresponsive] view=2 gen=1"
        );

        assert!(
            state.apply_extension_event(ShellExtensionEvent::StopReported {
                stop_id: 9,
                outcome: ShellStopOutcome::Accepted,
            })
        );
        assert_eq!(state.last_stop(), Some((9, ShellStopOutcome::Accepted)));

        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
                view_id: 2,
                session_id: 2,
            })
        );
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
                view_id: 0,
                session_id: 0,
                focus_gen: 2,
            })
        );
        assert_eq!(state.presentation(), StatusPresentation::Exited);
        assert_eq!(
            state.app("calc").map(|e| e.state),
            Some(AppLifecycleState::Exited)
        );
        assert_eq!(
            state.status_text(),
            "kosmo | exited calc | ready | stop#9=accepted"
        );
        assert_eq!(
            state.record(),
            vec![
                "surface 320x24",
                "active view=none session=none focus_gen=2",
                "status kosmo | exited calc | ready | stop#9=accepted",
                "stop id=9 outcome=accepted",
                "apps 1",
                "app calc state=exited view=none session=2",
            ]
        );
    }

    #[test]
    fn shell_renderer_is_deterministic_and_distinguishes_lifecycle_states() {
        let mut r1 = ShellRenderer::new().expect("renderer 1");
        let mut r2 = ShellRenderer::new().expect("renderer 2");

        let mut state = ShellState::new(320, 240);
        let len = (320 * 24 * 4) as usize;
        let mut empty_a = vec![0_u8; len];
        let mut empty_b = vec![0_u8; len];
        r1.render(&state, &mut empty_a).expect("render empty a");
        r2.render(&state, &mut empty_b).expect("render empty b");
        assert_eq!(empty_a, empty_b);

        state.register_launch("app1");
        let mut starting = vec![0_u8; len];
        r1.render(&state, &mut starting).expect("render starting");
        assert_ne!(empty_a, starting);

        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 2,
            role: ShellViewRole::Application,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 2,
            session_id: 2,
            focus_gen: 1,
        });
        let mut running = vec![0_u8; len];
        r1.render(&state, &mut running).expect("render running");
        assert_ne!(starting, running);

        assert!(state.mark_unresponsive("app1"));
        let mut unresponsive = vec![0_u8; len];
        r1.render(&state, &mut unresponsive)
            .expect("render unresponsive");
        assert_ne!(running, unresponsive);

        state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
            view_id: 2,
            session_id: 2,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 0,
            session_id: 0,
            focus_gen: 2,
        });
        let mut exited = vec![0_u8; len];
        r1.render(&state, &mut exited).expect("render exited");
        assert_ne!(unresponsive, exited);
        assert_ne!(empty_a, exited);
    }

    #[test]
    fn shell_client_rejects_unprivileged_session_and_isolates_extension_events() {
        let (unpriv_transport, _srv) = mock_shell_transport(320, 240, false);
        assert_eq!(
            ShellClient::connect(unpriv_transport, None).err(),
            Some(ShellError::ExtensionUnavailable)
        );

        let (transport, mut server) = mock_shell_transport(320, 240, true);
        let mut shell = ShellClient::connect(transport, None).expect("connect shell");
        assert_eq!(shell.state().surface_width(), 320);
        assert_eq!(shell.state().surface_height(), 24);
        assert_eq!(shell.last_commit_seq(), Some(1));

        shell.register_launch("app1");
        let mgr = shell.manager();
        server
            .post(&view_appeared_frame(mgr, 2, 2, 1))
            .expect("post ViewAppeared");
        server
            .post(&active_view_changed_frame(mgr, 2, 2, 1))
            .expect("post ActiveViewChanged");

        // Drain directly on session first to verify 0 shell-extension events leak into ClientEvent.
        let core_added = shell.session_mut().drain_events().expect("drain events");
        assert_eq!(core_added, 0);
        assert_eq!(shell.session_mut().pop_event(), None);
        assert!(shell.session().has_shell_events());

        let processed = shell.poll_events().expect("poll events");
        assert_eq!(processed, 2);
        assert_eq!(shell.state().app_view_id("app1"), Some(2));
        assert_eq!(shell.state().active_view(), Some(2));
        assert_eq!(shell.state().focus_gen(), 1);
    }

    #[test]
    fn duplicate_and_multi_view_events_preserve_live_entries() {
        let mut state = ShellState::new(320, 240);
        state.register_launch("app1");
        assert!(state.bind_app_session("app1", 10));

        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 100,
                session_id: 10,
                role: ShellViewRole::Application,
            })
        );
        // Exact duplicate ViewAppeared must return false.
        assert!(
            !state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 100,
                session_id: 10,
                role: ShellViewRole::Application,
            })
        );
        assert_eq!(state.app_view_id("app1"), Some(100));

        // Second view on the same session must not overwrite app1's live view_id.
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 101,
                session_id: 10,
                role: ShellViewRole::Application,
            })
        );
        assert_eq!(state.app_view_id("app1"), Some(100));
        assert_eq!(state.app_view_id("app-101"), Some(101));

        // Unknown / wrong-view ViewDisappeared for the same session must not mark live views Exited.
        assert!(
            !state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
                view_id: 999,
                session_id: 10,
            })
        );
        assert_eq!(
            state.app("app1").map(|e| (e.state, e.view_id)),
            Some((AppLifecycleState::Running, Some(100)))
        );
        assert_eq!(
            state.app("app-101").map(|e| (e.state, e.view_id)),
            Some((AppLifecycleState::Running, Some(101)))
        );

        // Collision on synthetic key name must not overwrite an existing live entry.
        state.register_launch("app-102");
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 200,
                session_id: 20,
                role: ShellViewRole::Application,
            })
        );
        assert_eq!(state.app_view_id("app-102"), Some(200));
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 102,
                session_id: 30,
                role: ShellViewRole::Application,
            })
        );
        assert_eq!(state.app_view_id("app-102"), Some(200));
        assert_eq!(state.app_view_id("app-102-2"), Some(102));
    }

    #[test]
    fn app_id_sanitization_strips_control_chars_and_newlines() {
        let mut state = ShellState::new(320, 240);
        state.register_launch("bad\nid\r\0\t name");
        let status = state.status_text();
        assert!(
            !status.chars().any(char::is_control),
            "status_text must never contain control characters: {status:?}"
        );
        assert!(!status.contains('\n') && !status.contains('\r') && !status.contains('\0'));
        for line in state.record() {
            assert!(
                !line.chars().any(char::is_control),
                "record line must never contain control characters: {line:?}"
            );
            assert!(!line.contains('\n') && !line.contains('\r') && !line.contains('\0'));
        }
        assert!(state.app("badid_name").is_some());

        // Control-only app_id falls back cleanly to "app".
        let mut fallback = ShellState::new(320, 240);
        fallback.register_launch("\n\r\0\t");
        assert!(fallback.app("app").is_some());
        assert!(!fallback.status_text().chars().any(char::is_control));
    }

    #[test]
    fn shell_client_ignores_foreign_shell_surface_configure() {
        let (transport, mut server) = mock_shell_transport(320, 240, true);
        let mut shell = ShellClient::connect(transport, None).expect("connect shell");
        assert_eq!(shell.state().surface_width(), 320);
        assert_eq!(shell.state().surface_height(), 24);

        let mgr = shell.manager();
        let other_surface = shell
            .session_mut()
            .create_surface(None)
            .expect("create secondary surface");
        let other_shell_surface = shell
            .session_mut()
            .create_shell_surface(mgr, other_surface, ShellSurfaceRole::Overlay, None)
            .expect("create secondary shell surface");
        assert_ne!(other_shell_surface, shell.shell_surface());

        server
            .post(&shell_configure_frame(other_shell_surface, 100, 80))
            .expect("post foreign Configure");
        let processed = shell.poll_events().expect("poll foreign Configure");
        assert_eq!(processed, 0);
        assert_eq!(shell.state().surface_width(), 320);
        assert_eq!(shell.state().surface_height(), 24);

        server
            .post(&shell_configure_frame(shell.shell_surface(), 320, 32))
            .expect("post own Configure");
        let processed = shell.poll_events().expect("poll own Configure");
        assert_eq!(processed, 1);
        assert_eq!(shell.state().surface_width(), 320);
        assert_eq!(shell.state().surface_height(), 32);
    }

    #[test]
    fn entry_menu_actions_select_switch_and_stop_deterministically() {
        let mut state = ShellState::new(320, 240);
        // Idle actions are no-ops.
        assert_eq!(
            state.handle_action(ShellAction::ConfirmSwitch),
            ShellActionOutcome::None
        );
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::None
        );

        state.register_launch("calc-1");
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 10,
            session_id: 2,
            role: ShellViewRole::Application,
        });
        state.register_launch("calc-2");
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 20,
            session_id: 4,
            role: ShellViewRole::Application,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 20,
            session_id: 4,
            focus_gen: 2,
        });

        // Idle + no stop keeps legacy record format unchanged.
        assert_eq!(state.panel_mode(), &ShellPanelMode::Idle);
        assert_eq!(
            state.status_text(),
            "kosmo | calc-2 [running] view=20 gen=2"
        );
        assert!(!state.record().iter().any(|l| l.starts_with("panel ")));
        assert!(!state.record().iter().any(|l| l.starts_with("stop ")));

        // OpenMenu defaults to active app (calc-2).
        assert_eq!(
            state.handle_action(ShellAction::OpenMenu),
            ShellActionOutcome::None
        );
        assert_eq!(
            state.panel_mode(),
            &ShellPanelMode::EntryMenu {
                selected_app: Some("calc-2".to_owned()),
            }
        );
        assert!(state.status_text().contains("menu[target=calc-2]"));
        assert!(
            state
                .record()
                .iter()
                .any(|l| l == "panel menu target=calc-2")
        );

        // SelectNext wraps in BTreeMap order to calc-1; SelectPrev returns to calc-2.
        state.handle_action(ShellAction::SelectNext);
        assert_eq!(
            state.panel_mode(),
            &ShellPanelMode::EntryMenu {
                selected_app: Some("calc-1".to_owned()),
            }
        );
        state.handle_action(ShellAction::SelectPrev);
        assert_eq!(
            state.panel_mode(),
            &ShellPanelMode::EntryMenu {
                selected_app: Some("calc-2".to_owned()),
            }
        );

        // SelectApp picks calc-1 and ConfirmSwitch returns ActivateView + returns to Idle.
        state.handle_action(ShellAction::SelectApp("calc-1".to_owned()));
        assert_eq!(
            state.handle_action(ShellAction::ConfirmSwitch),
            ShellActionOutcome::ActivateView {
                app_id: "calc-1".to_owned(),
                view_id: 10,
            }
        );
        assert_eq!(state.panel_mode(), &ShellPanelMode::Idle);

        // ConfirmStop returns the bound active non-zero session_id for Running and Unresponsive apps.
        state.handle_action(ShellAction::OpenMenu);
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::RequestStop {
                app_id: "calc-2".to_owned(),
                session_id: 4,
            }
        );
        assert_eq!(state.panel_mode(), &ShellPanelMode::Idle);

        assert!(state.report_liveness("calc-2", false));
        state.handle_action(ShellAction::OpenMenu);
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::RequestStop {
                app_id: "calc-2".to_owned(),
                session_id: 4,
            }
        );
        assert!(state.report_liveness("calc-2", true));

        // ConfirmStop on a Starting app (unbound or bound) never falls back to session_id 0.
        state.register_launch("calc-3");
        state.handle_action(ShellAction::OpenMenu);
        state.handle_action(ShellAction::SelectApp("calc-3".to_owned()));
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::None
        );
        assert_eq!(state.panel_mode(), &ShellPanelMode::Idle);

        assert!(state.bind_app_session("calc-3", 6));
        state.handle_action(ShellAction::OpenMenu);
        state.handle_action(ShellAction::SelectApp("calc-3".to_owned()));
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::None
        );

        // ConfirmStop on an Exited app (even with retained session_id) returns None.
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
                view_id: 10,
                session_id: 2,
            })
        );
        assert_eq!(
            state.app("calc-1").map(|e| (e.state, e.session_id)),
            Some((AppLifecycleState::Exited, Some(2)))
        );
        state.handle_action(ShellAction::OpenMenu);
        state.handle_action(ShellAction::SelectApp("calc-1".to_owned()));
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::None
        );

        // ConfirmStop on a Running app whose session_id is 0 also returns None.
        state.register_launch("calc-zero");
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 30,
            session_id: 0,
            role: ShellViewRole::Application,
        });
        state.handle_action(ShellAction::OpenMenu);
        state.handle_action(ShellAction::SelectApp("calc-zero".to_owned()));
        assert_eq!(
            state.handle_action(ShellAction::ConfirmStop),
            ShellActionOutcome::None
        );

        state.handle_action(ShellAction::OpenMenu);
        state.handle_action(ShellAction::CloseMenu);
        assert_eq!(state.panel_mode(), &ShellPanelMode::Idle);
    }

    #[test]
    fn report_liveness_transitions_running_and_unresponsive_only() {
        let mut state = ShellState::new(320, 240);
        assert!(!state.report_liveness("missing", false));

        // Starting must never be marked Unresponsive.
        state.register_launch("app1");
        assert!(!state.report_liveness("app1", false));
        assert!(!state.report_liveness("app1", true));
        assert_eq!(
            state.app("app1").map(|e| e.state),
            Some(AppLifecycleState::Starting)
        );

        // Running <-> Unresponsive transitions are deterministic and idempotent.
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 2,
            role: ShellViewRole::Application,
        });
        assert!(!state.report_liveness("app1", true));
        assert!(state.report_liveness("app1", false));
        assert_eq!(
            state.app("app1").map(|e| e.state),
            Some(AppLifecycleState::Unresponsive)
        );
        assert!(!state.report_liveness("app1", false));
        assert!(state.report_liveness("app1", true));
        assert_eq!(
            state.app("app1").map(|e| e.state),
            Some(AppLifecycleState::Running)
        );

        // Exited must never be mutated by liveness reports.
        state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
            view_id: 2,
            session_id: 2,
        });
        assert!(!state.report_liveness("app1", false));
        assert!(!state.report_liveness("app1", true));
        assert_eq!(
            state.app("app1").map(|e| e.state),
            Some(AppLifecycleState::Exited)
        );
    }

    #[test]
    fn stop_feedback_formatting_and_renderer_distinguish_menu_and_outcomes() {
        let mut state = ShellState::new(320, 240);
        state.register_launch("calc-1");
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 2,
            role: ShellViewRole::Application,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 2,
            session_id: 2,
            focus_gen: 1,
        });

        let mut renderer = ShellRenderer::new().expect("renderer");
        let len = (320 * 24 * 4) as usize;
        let mut idle_px = vec![0_u8; len];
        renderer.render(&state, &mut idle_px).expect("render idle");

        state.handle_action(ShellAction::OpenMenu);
        let mut menu_px = vec![0_u8; len];
        renderer.render(&state, &mut menu_px).expect("render menu");
        assert_ne!(idle_px, menu_px);
        state.handle_action(ShellAction::CloseMenu);

        let outcomes = [
            (1_u64, ShellStopOutcome::Accepted, "stop#1=accepted"),
            (2, ShellStopOutcome::QueueFull, "stop#2=queue_full"),
            (
                3,
                ShellStopOutcome::RejectedUnknownPeer,
                "stop#3=rejected_unknown_peer",
            ),
            (
                4,
                ShellStopOutcome::RejectedDenied,
                "stop#4=rejected_denied",
            ),
            (
                5,
                ShellStopOutcome::RejectedFailed,
                "stop#5=rejected_failed",
            ),
        ];
        for (id, outcome, expected_tag) in outcomes {
            assert!(
                state.apply_extension_event(ShellExtensionEvent::StopReported {
                    stop_id: id,
                    outcome,
                })
            );
            assert!(
                state.status_text().contains(expected_tag),
                "missing {expected_tag} in {}",
                state.status_text()
            );
        }

        let mut stop_px = vec![0_u8; len];
        renderer
            .render(&state, &mut stop_px)
            .expect("render stop feedback");
        assert_ne!(idle_px, stop_px);
        assert_ne!(menu_px, stop_px);

        // At 480px width, verify text rasterization differs across two menu targets
        // and across two rejected StopOutcomes that share the same palette.
        let mut wide = ShellState::new(480, 224);
        wide.register_launch("calc-1");
        wide.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 2,
            role: ShellViewRole::Application,
        });
        wide.register_launch("calc-2");
        wide.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 3,
            session_id: 4,
            role: ShellViewRole::Application,
        });
        wide.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 2,
            session_id: 2,
            focus_gen: 1,
        });

        let wide_len = (480 * 24 * 4) as usize;
        wide.handle_action(ShellAction::OpenMenu);
        wide.handle_action(ShellAction::SelectApp("calc-1".to_owned()));
        let mut menu_calc1_px = vec![0_u8; wide_len];
        renderer
            .render(&wide, &mut menu_calc1_px)
            .expect("render menu calc-1");

        wide.handle_action(ShellAction::SelectApp("calc-2".to_owned()));
        let mut menu_calc2_px = vec![0_u8; wide_len];
        renderer
            .render(&wide, &mut menu_calc2_px)
            .expect("render menu calc-2");
        assert_ne!(menu_calc1_px, menu_calc2_px);

        wide.handle_action(ShellAction::CloseMenu);
        wide.apply_extension_event(ShellExtensionEvent::StopReported {
            stop_id: 4,
            outcome: ShellStopOutcome::RejectedDenied,
        });
        let mut denied_px = vec![0_u8; wide_len];
        renderer
            .render(&wide, &mut denied_px)
            .expect("render rejected_denied");

        wide.apply_extension_event(ShellExtensionEvent::StopReported {
            stop_id: 4,
            outcome: ShellStopOutcome::RejectedFailed,
        });
        let mut failed_px = vec![0_u8; wide_len];
        renderer
            .render(&wide, &mut failed_px)
            .expect("render rejected_failed");
        assert_ne!(denied_px, failed_px);
    }

    #[test]
    fn last_stop_palette_preserves_starting_unresponsive_and_exited_colors() {
        let mut renderer = ShellRenderer::new().expect("renderer");
        let len = (480 * 24 * 4) as usize;
        let divider_offset = (480 * 23 * 4) as usize;

        let render_colors = |r: &mut ShellRenderer, state: &ShellState| -> ([u8; 4], [u8; 4]) {
            let mut px = vec![0_u8; len];
            r.render(state, &mut px).expect("render status bar");
            let bg = [px[0], px[1], px[2], px[3]];
            let div = [
                px[divider_offset],
                px[divider_offset + 1],
                px[divider_offset + 2],
                px[divider_offset + 3],
            ];
            (bg, div)
        };

        // Empty (ready) and Running use the last_stop feedback palette when last_stop is set.
        let mut state = ShellState::new(480, 224);
        assert_eq!(state.presentation(), StatusPresentation::Empty);
        let empty_base = render_colors(&mut renderer, &state);
        state.apply_extension_event(ShellExtensionEvent::StopReported {
            stop_id: 1,
            outcome: ShellStopOutcome::Accepted,
        });
        let empty_stop = render_colors(&mut renderer, &state);
        assert_ne!(empty_base, empty_stop);
        assert_eq!(empty_stop.0, [0xE6, 0xF4, 0xEA, 0xFF]);
        assert_eq!(empty_stop.1, [0x1E, 0x7E, 0x34, 0xFF]);

        // Starting keeps its dedicated lifecycle palette even with last_stop present.
        state.register_launch("calc-1");
        assert_eq!(state.presentation(), StatusPresentation::Starting);
        assert!(state.status_text().contains("stop#1=accepted"));
        let starting_with_stop = render_colors(&mut renderer, &state);
        assert_eq!(starting_with_stop.0, [0xDC, 0xEA, 0xFC, 0xFF]);
        assert_eq!(starting_with_stop.1, [0x1F, 0x5F, 0xBF, 0xFF]);

        // Running adopts the last_stop feedback palette (both Accepted and rejected).
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 2,
            role: ShellViewRole::Application,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 2,
            session_id: 2,
            focus_gen: 1,
        });
        assert_eq!(state.presentation(), StatusPresentation::Running);
        let running_accepted = render_colors(&mut renderer, &state);
        assert_eq!(running_accepted.0, [0xE6, 0xF4, 0xEA, 0xFF]);
        assert_eq!(running_accepted.1, [0x1E, 0x7E, 0x34, 0xFF]);

        state.apply_extension_event(ShellExtensionEvent::StopReported {
            stop_id: 2,
            outcome: ShellStopOutcome::RejectedFailed,
        });
        let running_rejected = render_colors(&mut renderer, &state);
        assert_eq!(running_rejected.0, [0xFC, 0xEC, 0xDC, 0xFF]);
        assert_eq!(running_rejected.1, [0xB8, 0x5C, 0x00, 0xFF]);

        // Unresponsive keeps its dedicated lifecycle palette even with last_stop present.
        assert!(state.report_liveness("calc-1", false));
        assert_eq!(state.presentation(), StatusPresentation::Unresponsive);
        assert!(state.status_text().contains("stop#2=rejected_failed"));
        let unresponsive_with_stop = render_colors(&mut renderer, &state);
        assert_eq!(unresponsive_with_stop.0, [0xFC, 0xDC, 0xDC, 0xFF]);
        assert_eq!(unresponsive_with_stop.1, [0xB3, 0x26, 0x1E, 0xFF]);

        // Exited keeps its dedicated lifecycle palette even with last_stop present.
        state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
            view_id: 2,
            session_id: 2,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 0,
            session_id: 0,
            focus_gen: 2,
        });
        assert_eq!(state.presentation(), StatusPresentation::Exited);
        assert!(state.status_text().contains("stop#2=rejected_failed"));
        let exited_with_stop = render_colors(&mut renderer, &state);
        assert_eq!(exited_with_stop.0, [0xF5, 0xEC, 0xD7, 0xFF]);
        assert_eq!(exited_with_stop.1, [0xB0, 0x89, 0x3A, 0xFF]);
    }

    #[test]
    fn shell_client_dispatch_action_and_report_liveness_drive_protocol() {
        let (transport, mut server) = mock_shell_transport(320, 240, true);
        let mut shell = ShellClient::connect(transport, None).expect("connect shell");
        shell.register_launch("calc-1");
        let mgr = shell.manager();
        server
            .post(&view_appeared_frame(mgr, 2, 2, 1))
            .expect("post ViewAppeared");
        server
            .post(&active_view_changed_frame(mgr, 2, 2, 1))
            .expect("post ActiveViewChanged");
        assert_eq!(shell.poll_events().expect("poll"), 2);

        assert_eq!(
            shell
                .dispatch_action(ShellAction::OpenMenu, None)
                .expect("open menu"),
            ShellActionOutcome::None
        );
        assert_eq!(
            shell
                .dispatch_action(ShellAction::ConfirmSwitch, None)
                .expect("confirm switch"),
            ShellActionOutcome::ActivateView {
                app_id: "calc-1".to_owned(),
                view_id: 2,
            }
        );

        assert_eq!(
            shell
                .dispatch_action(ShellAction::OpenMenu, None)
                .expect("open menu"),
            ShellActionOutcome::None
        );
        assert_eq!(
            shell
                .dispatch_action(ShellAction::ConfirmStop, None)
                .expect("confirm stop"),
            ShellActionOutcome::RequestStop {
                app_id: "calc-1".to_owned(),
                session_id: 2,
            }
        );

        assert!(shell.report_liveness("calc-1", false));
        assert_eq!(
            shell.state().app("calc-1").map(|e| e.state),
            Some(AppLifecycleState::Unresponsive)
        );
        assert!(shell.report_liveness("calc-1", true));
        assert_eq!(
            shell.state().app("calc-1").map(|e| e.state),
            Some(AppLifecycleState::Running)
        );
    }

    #[test]
    fn dispatch_action_restores_panel_mode_when_rpc_fails() {
        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::from_nanos(0));
        transport.set_step_hook(|srv| {
            let mut buf = [0_u8; 512];
            while srv.take_queued(&mut buf).is_some() {}
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let object = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                let opcode = u16::from_le_bytes([buf[4], buf[5]]);
                if object == 1 && opcode == 0 && len >= 8 {
                    let _ = srv.reply(&welcome_frame(320, 240, true));
                } else if object == 2 && (opcode == 1 || opcode == 2) {
                    // Reject ShellManager.ActivateView (opcode 1) and RequestStop (opcode 2)
                    // with CallError::InvalidArgument (status = 5).
                    let _ = srv.reply(&reply_error_frame(5, 0));
                } else {
                    let _ = srv.reply(&reply_ok_frame());
                }
            }
        });

        let mut shell = ShellClient::connect(transport, None).expect("connect shell");
        assert_eq!(shell.manager().get(), 2);
        shell.register_launch("calc-1");
        let mgr = shell.manager();
        server
            .post(&view_appeared_frame(mgr, 10, 2, 1))
            .expect("post ViewAppeared");
        server
            .post(&active_view_changed_frame(mgr, 10, 2, 1))
            .expect("post ActiveViewChanged");
        assert_eq!(shell.poll_events().expect("poll"), 2);

        let expected_menu = ShellPanelMode::EntryMenu {
            selected_app: Some("calc-1".to_owned()),
        };
        assert_eq!(
            shell
                .dispatch_action(ShellAction::OpenMenu, None)
                .expect("open menu"),
            ShellActionOutcome::None
        );
        assert_eq!(shell.state().panel_mode(), &expected_menu);

        let switch_err = shell
            .dispatch_action(ShellAction::ConfirmSwitch, None)
            .expect_err("ActivateView rejection must surface as error");
        assert!(matches!(
            switch_err,
            ShellError::Client(ClientError::CallRejected { status, .. }) if status.code() == 5
        ));
        assert_eq!(
            shell.state().panel_mode(),
            &expected_menu,
            "failed ConfirmSwitch must restore panel_mode atomically"
        );

        let stop_err = shell
            .dispatch_action(ShellAction::ConfirmStop, None)
            .expect_err("RequestStop rejection must surface as error");
        assert!(matches!(
            stop_err,
            ShellError::Client(ClientError::CallRejected { status, .. }) if status.code() == 5
        ));
        assert_eq!(
            shell.state().panel_mode(),
            &expected_menu,
            "failed ConfirmStop must restore panel_mode atomically"
        );
    }
}
