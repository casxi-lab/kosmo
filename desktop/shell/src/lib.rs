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
pub mod notifications;
pub mod overlay;
pub mod runtime;
pub mod status_area;
pub mod view;

pub use model::{
    ADD_LOGICAL_OUTPUT, AppEntry, AppLifecycleState, DEFAULT_STATUS_BAR_HEIGHT,
    MAX_LOGICAL_OUTPUTS, OPEN_ABOUT_DIALOG, REMOVE_LOGICAL_OUTPUT, STOP_ACTIVE_APP, SWITCH_APP,
    SWITCH_APP_CALC, SWITCH_APP_NOTES, ShellAction, ShellActionOutcome, ShellOutputEntry,
    ShellPanelMode, ShellState, StatusPresentation, clamped_status_bar_height, stop_outcome_label,
};
pub use notifications::{
    MAX_NOTICE_BODY_BYTES, MAX_NOTICE_SOURCE_BYTES, MAX_NOTICE_TITLE_BYTES, MAX_NOTIFICATION_QUEUE,
    NoticePriority, NoticePushOutcome, NotificationInput, NotificationItem, NotificationQueue,
    sanitize_notice_field,
};
pub use overlay::{ShellDialogStep, ShellMenuStep, ShellPaletteStep};
pub use runtime::{ShellClient, ShellError};
pub use status_area::{
    ClockDisplay, JobsStatus, MAX_STATUS_UPDATES_PER_POLL, MockStatusSource, PowerPlaceholder,
    StatusAreaError, StatusAreaState, StatusAreaUpdate, StatusSource,
};
pub use view::{
    ShellRenderer, layout_has_overflow, layout_overflow_detail, preferred_menu_size,
    preferred_system_dialog_size, status_bar_height_for_appearance,
};

#[cfg(test)]
mod tests {
    use kosmo_client::{
        ChannelServerEnd, ChannelTransport, ClientError, ObjectId, ShellExtensionEvent,
        ShellStopOutcome, ShellSurfaceRole, ShellViewRole,
    };
    use kosmo_sdk::kosmo_types::MonoTime;

    use crate::{
        AppLifecycleState, ClockDisplay, DEFAULT_STATUS_BAR_HEIGHT, JobsStatus,
        MAX_NOTICE_BODY_BYTES, MAX_NOTICE_SOURCE_BYTES, MAX_NOTICE_TITLE_BYTES,
        MAX_NOTIFICATION_QUEUE, MAX_STATUS_UPDATES_PER_POLL, MockStatusSource, NoticePriority,
        NoticePushOutcome, NotificationInput, PowerPlaceholder, ShellAction, ShellActionOutcome,
        ShellClient, ShellError, ShellPanelMode, ShellRenderer, ShellState, StatusAreaError,
        StatusAreaUpdate, StatusPresentation, StatusSource, sanitize_notice_field,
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

        // Second view on the same session (e.g. a Popup or Dialog) is tracked as an
        // auxiliary view of `app1` rather than creating a phantom `app-101` entry.
        assert!(
            !state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
                view_id: 101,
                session_id: 10,
                role: ShellViewRole::Application,
            })
        );
        assert_eq!(state.app_view_id("app1"), Some(100));
        assert_eq!(state.app("app-101"), None);
        assert_eq!(state.apps().len(), 1);
        assert!(
            state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
                view_id: 101,
                session_id: 10,
                focus_gen: 2,
            })
        );
        assert_eq!(
            state.active_app().map(|e| e.app_id.as_str()),
            Some("app1"),
            "active auxiliary view must map back to its owning app"
        );
        assert!(
            !state.apply_extension_event(ShellExtensionEvent::ViewDisappeared {
                view_id: 101,
                session_id: 10,
            })
        );
        assert_eq!(state.apps().len(), 1);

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

    #[test]
    fn status_area_clock_jobs_power_validation_and_mock_source() {
        let mut state = ShellState::new(320, 240);
        assert!(!state.status_area().is_active());
        assert_eq!(state.status_text(), "kosmo | ready");
        assert!(!state.record().iter().any(|l| l.starts_with("status_area ")));

        // Out-of-range inputs before activation must be rejected without activating or mutating state.
        assert_eq!(
            ClockDisplay::from_hm(24, 0),
            Err(StatusAreaError::InvalidClock {
                hour: 24,
                minute: 0
            })
        );
        assert_eq!(
            ClockDisplay::from_hm(12, 60),
            Err(StatusAreaError::InvalidClock {
                hour: 12,
                minute: 60
            })
        );
        assert_eq!(
            PowerPlaceholder::from_reading(101, false),
            Err(StatusAreaError::InvalidPowerPercent { percent: 101 })
        );
        assert_eq!(
            StatusAreaError::InvalidClock {
                hour: 24,
                minute: 5,
            }
            .to_string(),
            "invalid clock time 24:05"
        );
        assert_eq!(
            StatusAreaError::InvalidPowerPercent { percent: 101 }.to_string(),
            "invalid power percent 101 (must be <= 100)"
        );
        assert_eq!(
            state.apply_status_update(StatusAreaUpdate::Clock(ClockDisplay::Time {
                hour: 25,
                minute: 10,
            })),
            Err(StatusAreaError::InvalidClock {
                hour: 25,
                minute: 10,
            })
        );
        assert_eq!(
            state.apply_status_update(StatusAreaUpdate::Power(PowerPlaceholder::Reading {
                percent: 105,
                charging: true,
            })),
            Err(StatusAreaError::InvalidPowerPercent { percent: 105 })
        );
        assert!(!state.status_area().is_active());
        assert_eq!(state.status_text(), "kosmo | ready");

        // Drive valid clock, jobs, and power updates through MockStatusSource.
        let mut source = MockStatusSource::new();
        source.push_clock(ClockDisplay::Unset);
        assert_eq!(state.poll_status_source(&mut source), Ok(1));
        assert!(state.status_area().is_active());
        assert_eq!(
            state.status_text(),
            "kosmo | ready | --:-- jobs=idle pwr=--"
        );
        assert!(
            state
                .record()
                .iter()
                .any(|l| l == "status_area clock=--:-- jobs=idle power=--")
        );

        source.push_clock(ClockDisplay::from_hm(9, 5).expect("09:05"));
        source.push_jobs(1);
        source.push_jobs(2);
        source.push_power(PowerPlaceholder::from_reading(85, false).expect("85%"));
        assert_eq!(source.len(), 4);
        assert_eq!(state.poll_status_source(&mut source), Ok(4));
        assert!(source.is_empty());
        assert_eq!(
            state.status_area().clock(),
            ClockDisplay::Time { hour: 9, minute: 5 }
        );
        assert_eq!(state.status_area().jobs(), JobsStatus::new(2));
        assert!(!state.status_area().jobs().is_idle());
        assert_eq!(
            state.status_area().power(),
            PowerPlaceholder::Reading {
                percent: 85,
                charging: false,
            }
        );
        assert_eq!(
            state.status_text(),
            "kosmo | ready | 09:05 jobs=running(2) pwr=85%"
        );
        assert!(
            state
                .record()
                .iter()
                .any(|l| l == "status_area clock=09:05 jobs=running(2) power=85%")
        );

        // Redundant identical update returns Ok(false); invalid update preserves prior valid state.
        assert_eq!(
            state.apply_status_update(StatusAreaUpdate::Jobs(JobsStatus::new(2))),
            Ok(false)
        );
        let snapshot = *state.status_area();
        assert_eq!(
            state.apply_status_update(StatusAreaUpdate::Clock(ClockDisplay::Time {
                hour: 24,
                minute: 0,
            })),
            Err(StatusAreaError::InvalidClock {
                hour: 24,
                minute: 0,
            })
        );
        assert_eq!(
            state.apply_status_update(StatusAreaUpdate::Power(PowerPlaceholder::Reading {
                percent: 101,
                charging: false,
            })),
            Err(StatusAreaError::InvalidPowerPercent { percent: 101 })
        );
        assert_eq!(*state.status_area(), snapshot);

        // Transition to 23:59, 0 running jobs (idle), and 100% charging.
        source.push_clock(ClockDisplay::from_hm(23, 59).expect("23:59"));
        source.push_jobs(0);
        source.push_power(PowerPlaceholder::from_reading(100, true).expect("100%+"));
        assert_eq!(state.poll_status_source(&mut source), Ok(3));
        assert!(state.status_area().jobs().is_idle());
        assert_eq!(
            state.status_text(),
            "kosmo | ready | 23:59 jobs=idle pwr=100%+"
        );
        assert!(
            state
                .record()
                .iter()
                .any(|l| l == "status_area clock=23:59 jobs=idle power=100%+")
        );

        // Lower-bound valid values (00:00 and 0%) and resetting power back to Unset via from_updates.
        let mut lower_bounds = MockStatusSource::from_updates([
            StatusAreaUpdate::Clock(ClockDisplay::from_hm(0, 0).expect("00:00")),
            StatusAreaUpdate::Power(PowerPlaceholder::from_reading(0, false).expect("0%")),
        ]);
        assert_eq!(state.poll_status_source(&mut lower_bounds), Ok(2));
        assert!(lower_bounds.is_empty());
        assert_eq!(
            state.status_text(),
            "kosmo | ready | 00:00 jobs=idle pwr=0%"
        );
        assert_eq!(
            state.apply_status_update(StatusAreaUpdate::Power(PowerPlaceholder::Unset)),
            Ok(true)
        );
        assert_eq!(
            state.status_text(),
            "kosmo | ready | 00:00 jobs=idle pwr=--"
        );
    }

    #[test]
    fn poll_status_source_enforces_poll_bound_and_partial_drain_error_semantics() {
        // 1. Custom non-terminating StatusSource must stop at MAX_STATUS_UPDATES_PER_POLL.
        struct InfiniteJobsSource {
            emitted: usize,
        }
        impl StatusSource for InfiniteJobsSource {
            fn next_update(&mut self) -> Option<StatusAreaUpdate> {
                self.emitted += 1;
                Some(StatusAreaUpdate::Jobs(JobsStatus::new(self.emitted as u32)))
            }
        }

        let mut state = ShellState::new(320, 240);
        let mut infinite = InfiniteJobsSource { emitted: 0 };
        assert_eq!(
            state.poll_status_source(&mut infinite),
            Ok(MAX_STATUS_UPDATES_PER_POLL)
        );
        assert_eq!(infinite.emitted, MAX_STATUS_UPDATES_PER_POLL);
        assert_eq!(
            state.status_area().jobs(),
            JobsStatus::new(MAX_STATUS_UPDATES_PER_POLL as u32)
        );

        // 2. Finite source larger than MAX_STATUS_UPDATES_PER_POLL leaves remainder queued.
        let mut large_source = MockStatusSource::from_updates(
            (1..=(MAX_STATUS_UPDATES_PER_POLL as u32 + 3))
                .map(|n| StatusAreaUpdate::Jobs(JobsStatus::new(n + 100))),
        );
        assert_eq!(
            state.poll_status_source(&mut large_source),
            Ok(MAX_STATUS_UPDATES_PER_POLL)
        );
        assert_eq!(large_source.len(), 3);
        assert_eq!(state.poll_status_source(&mut large_source), Ok(3));
        assert!(large_source.is_empty());

        // 3. Partial-drain error semantics: prior valid updates take effect, duplicate updates
        // do not inflate changed count, invalid update fails without polluting state, and
        // trailing updates remain queued in the source.
        let mut partial_state = ShellState::new(320, 240);
        let mut mixed = MockStatusSource::from_updates([
            StatusAreaUpdate::Clock(ClockDisplay::from_hm(9, 5).expect("09:05")),
            StatusAreaUpdate::Clock(ClockDisplay::from_hm(9, 5).expect("dup 09:05")),
            StatusAreaUpdate::Clock(ClockDisplay::Time {
                hour: 24,
                minute: 0,
            }),
            StatusAreaUpdate::Jobs(JobsStatus::new(3)),
        ]);
        assert_eq!(
            partial_state.poll_status_source(&mut mixed),
            Err(StatusAreaError::InvalidClock {
                hour: 24,
                minute: 0,
            })
        );
        assert!(partial_state.status_area().is_active());
        assert_eq!(
            partial_state.status_area().clock(),
            ClockDisplay::Time { hour: 9, minute: 5 }
        );
        assert_eq!(partial_state.status_area().jobs(), JobsStatus::new(0));
        assert_eq!(mixed.len(), 1);

        // Next poll drains the remaining trailing valid update; duplicates report changed < pushed.
        mixed.push_jobs(3);
        mixed.push_jobs(4);
        assert_eq!(mixed.len(), 3);
        assert_eq!(partial_state.poll_status_source(&mut mixed), Ok(2));
        assert!(mixed.is_empty());
        assert_eq!(partial_state.status_area().jobs(), JobsStatus::new(4));
    }

    #[test]
    fn notification_queue_overflow_invariants_and_dismissal_preserve_focus() {
        let mut state = ShellState::new(320, 240);
        state.register_launch("calc-1");
        state.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 4,
            role: ShellViewRole::Application,
        });
        state.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 2,
            session_id: 4,
            focus_gen: 7,
        });

        let assert_invariants = |st: &ShellState| {
            let q = st.notifications();
            assert!(q.len() <= MAX_NOTIFICATION_QUEUE);
            assert_eq!(
                q.total_enqueued(),
                q.len() as u64 + q.dismissed_count() + q.dropped_count()
            );
            let ids: Vec<u64> = q.items().iter().map(|n| n.id).collect();
            for pair in ids.windows(2) {
                assert!(
                    pair[0] < pair[1],
                    "ids must be strictly increasing: {ids:?}"
                );
            }
            assert_eq!(st.active_view(), Some(2));
            assert_eq!(st.active_session(), Some(4));
            assert_eq!(st.focus_gen(), 7);
        };

        // Enqueue 1..=8 (fills queue without dropping) then 9..=10 (drops 1 and 2).
        for idx in 1_u64..=10 {
            let outcome = state.push_notification(
                NotificationInput::new(
                    "system",
                    format!("Notice {idx}"),
                    format!("Body {idx}"),
                    if idx == 9 {
                        NoticePriority::Urgent
                    } else if idx % 3 == 0 {
                        NoticePriority::Warning
                    } else {
                        NoticePriority::Info
                    },
                ),
                MonoTime::from_nanos(idx * 1_000),
            );
            let expected_drop = if idx > MAX_NOTIFICATION_QUEUE as u64 {
                Some(idx - MAX_NOTIFICATION_QUEUE as u64)
            } else {
                None
            };
            assert_eq!(
                outcome,
                NoticePushOutcome {
                    id: idx,
                    dropped_oldest: expected_drop,
                }
            );
            assert_invariants(&state);
        }

        assert_eq!(state.notifications().len(), MAX_NOTIFICATION_QUEUE);
        assert_eq!(state.notifications().dropped_count(), 2);
        assert_eq!(state.notifications().dismissed_count(), 0);
        assert_eq!(state.notifications().total_enqueued(), 10);
        assert_eq!(
            state
                .notifications()
                .items()
                .iter()
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            vec![3, 4, 5, 6, 7, 8, 9, 10]
        );
        assert!(state.status_text().contains("notice(8) #10 Notice 10"));

        // Dismiss an existing non-latest notification, then verify dismissing unknown/already-gone
        // ids is a no-op and latest remains #10.
        assert!(state.dismiss_notification(5));
        assert_invariants(&state);
        assert!(state.status_text().contains("notice(7) #10 Notice 10"));
        let snap_after_five = state.record_text();
        assert!(!state.dismiss_notification(5));
        assert!(!state.dismiss_notification(1));
        assert!(!state.dismiss_notification(999));
        assert_eq!(state.record_text(), snap_after_five);
        assert_invariants(&state);

        // Dismiss the newest tail notification (#10) and verify status_text() falls back to #9.
        assert!(state.dismiss_notification(10));
        assert_invariants(&state);
        assert!(state.status_text().contains("notice(6) #9 Notice 9"));

        // Dismiss all remaining notifications and verify exact record_text() and cleared status_text().
        for id in [3_u64, 4, 6, 7, 8, 9] {
            assert!(state.dismiss_notification(id));
            assert_invariants(&state);
        }
        assert!(state.notifications().is_empty());
        assert_eq!(state.notifications().dropped_count(), 2);
        assert_eq!(state.notifications().dismissed_count(), 8);
        assert_eq!(state.notifications().total_enqueued(), 10);
        assert_eq!(state.status_text(), "kosmo | calc-1 [running] view=2 gen=7");
        assert_eq!(
            state.record_text(),
            concat!(
                "surface 320x24\n",
                "active view=2 session=4 focus_gen=7\n",
                "status kosmo | calc-1 [running] view=2 gen=7\n",
                "notifications count=0 dropped=2 dismissed=8 total=10\n",
                "apps 1\n",
                "app calc-1 state=running view=2 session=4\n",
            )
        );

        // Enqueueing after emptying the queue must continue monotonic id numbering (#11).
        let next = state.push_notification(
            NotificationInput::new("system", "Post-clear", "Fresh item", NoticePriority::Info),
            MonoTime::from_nanos(11_000),
        );
        assert_eq!(
            next,
            NoticePushOutcome {
                id: 11,
                dropped_oldest: None,
            }
        );
        assert_eq!(state.notifications().len(), 1);
        assert_eq!(state.notifications().total_enqueued(), 11);
        assert!(state.status_text().contains("notice(1) #11 Post-clear"));
        assert_invariants(&state);
    }

    #[test]
    fn notification_sanitization_utf8_truncation_and_narrow_320x24_rendering() {
        // Empty, all-control, C0/C1 control characters, and Unicode line/paragraph separators.
        assert_eq!(sanitize_notice_field("", 16), "");
        assert_eq!(sanitize_notice_field("\0\r\n\t\u{0085}\u{009F}", 16), "");
        assert_eq!(
            sanitize_notice_field("ab\r\n\t\0\u{0085}\u{009F}cd", 16),
            "abcd"
        );
        assert_eq!(
            sanitize_notice_field("line1\u{2028}line2\u{2029}line3", 64),
            "line1line2line3"
        );

        // Exact byte-limit inputs are preserved verbatim without truncation.
        let exact_source = "s".repeat(MAX_NOTICE_SOURCE_BYTES);
        let exact_title = "t".repeat(MAX_NOTICE_TITLE_BYTES);
        let exact_body = "b".repeat(MAX_NOTICE_BODY_BYTES);
        assert_eq!(
            sanitize_notice_field(&exact_source, MAX_NOTICE_SOURCE_BYTES),
            exact_source
        );
        assert_eq!(
            sanitize_notice_field(&exact_title, MAX_NOTICE_TITLE_BYTES),
            exact_title
        );
        assert_eq!(
            sanitize_notice_field(&exact_body, MAX_NOTICE_BODY_BYTES),
            exact_body
        );

        // 3-byte UTF-8 character '€' repeated 20 times = 60 bytes; 32-byte limit keeps 10 chars (30 bytes).
        let euros = "€".repeat(20);
        let trunc_source = sanitize_notice_field(&euros, MAX_NOTICE_SOURCE_BYTES);
        assert_eq!(trunc_source.len(), 30);
        assert!(trunc_source.len() <= MAX_NOTICE_SOURCE_BYTES);

        // 4-byte UTF-8 characters (emoji and musical symbol) truncate cleanly across byte limits.
        let emoji_cross = sanitize_notice_field("a😀😀😀", 10);
        assert_eq!(emoji_cross, "a😀😀");
        assert_eq!(emoji_cross.len(), 9);
        let four_byte_title = format!("x{}", "𝄞".repeat(20));
        let trunc_four_byte = sanitize_notice_field(&four_byte_title, MAX_NOTICE_TITLE_BYTES);
        assert_eq!(trunc_four_byte.len(), 1 + 15 * 4);
        assert!(trunc_four_byte.len() <= MAX_NOTICE_TITLE_BYTES);

        // All-control title produces clean status_segment without trailing space; source strips
        // whitespace and '|' so record_lines() cannot be spoofed.
        let mut source_check_state = ShellState::new(320, 240);
        let first_id = source_check_state
            .push_notification(
                NotificationInput::new(
                    "calc \t\u{00A0}\u{2028}| title=fake",
                    "\0\n\u{2028}\u{2029}",
                    "body\u{2028}kept\u{2029}single",
                    NoticePriority::Info,
                ),
                MonoTime::from_nanos(10),
            )
            .id;
        assert_eq!(first_id, 1);
        let cleaned_item = source_check_state
            .notifications()
            .get(1)
            .expect("item 1 present");
        assert_eq!(cleaned_item.source, "calctitle=fake");
        assert!(!cleaned_item.source.chars().any(char::is_whitespace));
        assert!(!cleaned_item.source.contains('|'));
        assert_eq!(cleaned_item.title, "");
        assert_eq!(cleaned_item.body, "bodykeptsingle");
        assert_eq!(
            source_check_state.notifications().status_segment(),
            Some("notice(1) #1".to_owned())
        );
        let notice_record = source_check_state
            .record()
            .into_iter()
            .find(|l| l.starts_with("notice id=1 "))
            .expect("notice record line");
        assert_eq!(notice_record.split(" | ").count(), 3);
        assert!(!notice_record.contains('\u{2028}') && !notice_record.contains('\u{2029}'));

        // 2-byte UTF-8 'é' + control chars + U+2028/U+2029 at title (64B) and body (160B) limits.
        let long_source = format!("src\n\r\t{}", "€".repeat(20));
        let long_title = format!("t\0\n\u{0085}\u{2028}{}", "é".repeat(50));
        let long_body = format!("b\r\n\t\u{0090}\u{2029}{}", "π".repeat(120));

        let mut state = ShellState::new(320, 240);
        let outcome = state.push_notification(
            NotificationInput::new(long_source, long_title, long_body, NoticePriority::Urgent),
            MonoTime::from_nanos(42),
        );
        assert_eq!(outcome.id, 1);
        let item = state.notifications().get(1).expect("item 1 present");
        assert!(item.source.len() <= MAX_NOTICE_SOURCE_BYTES);
        assert!(item.title.len() <= MAX_NOTICE_TITLE_BYTES);
        assert!(item.body.len() <= MAX_NOTICE_BODY_BYTES);
        assert!(!item.source.chars().any(char::is_control));
        assert!(!item.title.chars().any(char::is_control));
        assert!(!item.body.chars().any(char::is_control));

        // Verify zero control characters and zero U+2028/U+2029 in status_text() and every record() line.
        assert!(!state.status_text().chars().any(char::is_control));
        assert!(
            !state.status_text().contains('\u{2028}') && !state.status_text().contains('\u{2029}')
        );
        for line in state.record() {
            assert!(
                !line.chars().any(char::is_control),
                "record line must not contain control chars: {line:?}"
            );
            assert!(
                !line.contains('\n')
                    && !line.contains('\r')
                    && !line.contains('\0')
                    && !line.contains('\u{2028}')
                    && !line.contains('\u{2029}')
            );
        }

        // Render maximal-length status bar on narrow 320x24 surface and verify distinct pixel output.
        let mut renderer = ShellRenderer::new().expect("renderer");
        let len = (320 * 24 * 4) as usize;

        let base_state = ShellState::new(320, 240);
        let mut base_px = vec![0_u8; len];
        renderer
            .render(&base_state, &mut base_px)
            .expect("render base");

        let mut max_notice_px = vec![0_u8; len];
        renderer
            .render(&state, &mut max_notice_px)
            .expect("render max-length notification on 320x24");
        assert_ne!(base_px, max_notice_px);

        state
            .apply_status_update(StatusAreaUpdate::Clock(
                ClockDisplay::from_hm(23, 59).expect("23:59"),
            ))
            .expect("apply clock");
        state
            .apply_status_update(StatusAreaUpdate::Jobs(JobsStatus::new(9)))
            .expect("apply jobs");
        state
            .apply_status_update(StatusAreaUpdate::Power(
                PowerPlaceholder::from_reading(100, true).expect("100%+"),
            ))
            .expect("apply power");
        let mut max_both_px = vec![0_u8; len];
        renderer
            .render(&state, &mut max_both_px)
            .expect("render max status area + max notification on 320x24");
        assert_ne!(max_notice_px, max_both_px);
        assert_ne!(base_px, max_both_px);

        // Extreme 320x24 combination: active app + EntryMenu + last_stop + active status area
        // (with u32::MAX jobs) + 64-byte ASCII notification title must render without overflow.
        let mut extreme = ShellState::new(320, 240);
        extreme.register_launch("calc-1");
        extreme.apply_extension_event(ShellExtensionEvent::ViewAppeared {
            view_id: 2,
            session_id: 4,
            role: ShellViewRole::Application,
        });
        extreme.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
            view_id: 2,
            session_id: 4,
            focus_gen: 12,
        });
        assert_eq!(
            extreme.handle_action(ShellAction::OpenMenu),
            ShellActionOutcome::None
        );
        extreme.apply_extension_event(ShellExtensionEvent::StopReported {
            stop_id: 99,
            outcome: ShellStopOutcome::RejectedUnknownPeer,
        });
        extreme
            .apply_status_update(StatusAreaUpdate::Clock(
                ClockDisplay::from_hm(23, 59).expect("23:59"),
            ))
            .expect("extreme clock");
        extreme
            .apply_status_update(StatusAreaUpdate::Jobs(JobsStatus::new(u32::MAX)))
            .expect("extreme jobs");
        extreme
            .apply_status_update(StatusAreaUpdate::Power(
                PowerPlaceholder::from_reading(100, true).expect("100%+"),
            ))
            .expect("extreme power");
        let _ = extreme.push_notification(
            NotificationInput::new(
                "system",
                "A".repeat(MAX_NOTICE_TITLE_BYTES),
                "B".repeat(MAX_NOTICE_BODY_BYTES),
                NoticePriority::Urgent,
            ),
            MonoTime::from_nanos(999),
        );
        let mut extreme_px = vec![0_u8; len];
        renderer
            .render(&extreme, &mut extreme_px)
            .expect("render extreme 320x24 combination without overflow");
        assert_ne!(extreme_px, base_px);
    }

    #[test]
    fn shell_client_forwards_status_updates_and_notifications_without_touching_focus() {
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

        let mut src = MockStatusSource::new();
        src.push_clock(ClockDisplay::from_hm(8, 30).expect("08:30"));
        src.push_jobs(1);
        src.push_power(PowerPlaceholder::from_reading(75, false).expect("75%"));
        assert_eq!(shell.poll_status_source(&mut src), Ok(3));
        assert_eq!(
            shell.apply_status_update(StatusAreaUpdate::Jobs(JobsStatus::new(0))),
            Ok(true)
        );

        let outcome = shell.push_notification(
            NotificationInput::new("calc-1", "Done", "Result ready", NoticePriority::Info),
            MonoTime::from_nanos(500),
        );
        assert_eq!(
            outcome,
            NoticePushOutcome {
                id: 1,
                dropped_oldest: None,
            }
        );
        assert_eq!(shell.state().active_view(), Some(2));
        assert_eq!(shell.state().active_session(), Some(2));
        assert_eq!(shell.state().focus_gen(), 1);
        assert!(shell.dismiss_notification(1));
        assert!(shell.state().notifications().is_empty());
        assert_eq!(shell.state().focus_gen(), 1);
    }

    #[test]
    fn shell_client_reconnect_preserves_state_bar_y_and_advances_ids() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Mutex};

        use kosmo_client::{ReconnectPolicy, TransportError};
        use kosmo_sdk::kosmo_types::Epoch;

        type PlacementLog = Arc<Mutex<Vec<(u32, u32, u32, u32, u32)>>>;

        fn mock_shell_for_epoch(
            width: u32,
            height: u32,
            epoch: u64,
            include_shell_manager: bool,
        ) -> (ChannelTransport, ChannelServerEnd, PlacementLog) {
            let placements = Arc::new(Mutex::new(Vec::new()));
            let placements_hook = Arc::clone(&placements);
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
                        let mut frame = welcome_frame(width, height, include_shell_manager);
                        frame[8..16].copy_from_slice(&epoch.to_le_bytes());
                        let _ = srv.reply(&frame);
                    } else {
                        // ShellSurface.SetPlacement (v1 Call, opcode 0, 36-byte frame):
                        // header(8) + queued_before(8) + layer(4) + x(4) + y(4) + w(4) + h(4).
                        if object != 1 && opcode == 0 && len == 36 {
                            let layer = u32::from(buf[16]);
                            let x = u32::from_le_bytes(buf[20..24].try_into().unwrap());
                            let y = u32::from_le_bytes(buf[24..28].try_into().unwrap());
                            let w = u32::from_le_bytes(buf[28..32].try_into().unwrap());
                            let h = u32::from_le_bytes(buf[32..36].try_into().unwrap());
                            placements_hook.lock().unwrap().push((layer, x, y, w, h));
                        }
                        let _ = srv.reply(&reply_ok_frame());
                    }
                }
            });
            (transport, server, placements)
        }

        let (t1, mut s1, log1) = mock_shell_for_epoch(480, 200, 1, true);
        let mut shell = ShellClient::connect_with_top_offset(t1, 24, None).expect("connect e1");
        assert_eq!(shell.bar_y(), 24);
        assert_eq!(shell.live_buffer_count(), 2);
        shell.register_launch("calc-1");
        let old_mgr = shell.manager();
        let _ = s1.post(&view_appeared_frame(old_mgr, 2, 2, 1));
        let _ = s1.post(&active_view_changed_frame(old_mgr, 2, 2, 7));
        assert_eq!(shell.poll_events().expect("poll e1 view events"), 2);
        assert_eq!(
            shell.state().apps().get("calc-1").map(|e| e.state),
            Some(AppLifecycleState::Running)
        );
        assert_eq!(
            shell.state().apps().get("calc-1").and_then(|e| e.view_id),
            Some(2)
        );
        assert_eq!(shell.state().active_view(), Some(2));
        assert_eq!(shell.state().focus_gen(), 7);
        let _ = shell.apply_status_update(StatusAreaUpdate::Clock(
            ClockDisplay::from_hm(9, 45).expect("09:45"),
        ));
        let _ = shell.push_notification(
            NotificationInput::new("calc-1", "Ready", "Preserved", NoticePriority::Info),
            MonoTime::from_nanos(100),
        );
        let old_surf = shell.surface();
        let old_role = shell.shell_surface();
        let old_next_id = shell.session().next_id();
        assert!(
            log1.lock()
                .unwrap()
                .iter()
                .any(|&(_layer, _x, y, _w, _h)| y == 24),
            "initial placement must record bar_y=24: {:?}",
            *log1.lock().unwrap()
        );

        let clock = Arc::new(AtomicU64::new(1_000));
        shell.set_reconnect_policy(ReconnectPolicy {
            initial_backoff_ns: 10_000_000,
            max_backoff_ns: 20_000_000,
            max_attempts: 3,
            max_restarts: 2,
            handshake_timeout_ns: None,
        });
        let log2_holder = Arc::new(Mutex::new(None));
        let log2_clone = Arc::clone(&log2_holder);
        let new_epoch = shell
            .reconnect(
                move || {
                    let (t2, _s2, log2) = mock_shell_for_epoch(480, 200, 2, true);
                    *log2_clone.lock().unwrap() = Some(log2);
                    Ok::<_, TransportError>(t2)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |ns| {
                    clock.fetch_add(ns, Ordering::Relaxed);
                },
                None,
            )
            .expect("shell reconnect epoch 2");

        assert_eq!(new_epoch, Epoch::new(2));
        assert_eq!(shell.reconnect_count(), 1);
        assert_eq!(shell.bar_y(), 24);
        assert_eq!(shell.live_buffer_count(), 2);
        assert!(shell.manager().get() >= old_next_id);
        assert!(shell.surface().get() > old_surf.get());
        assert!(shell.shell_surface().get() > old_role.get());
        assert_ne!(shell.manager(), old_mgr);
        // Preserves tracked app (reset to Starting awaiting new epoch view), clock, and notice.
        assert_eq!(
            shell.state().apps().get("calc-1").map(|e| e.state),
            Some(AppLifecycleState::Starting)
        );
        assert_eq!(
            shell.state().apps().get("calc-1").and_then(|e| e.view_id),
            None
        );
        assert_eq!(
            shell
                .state()
                .apps()
                .get("calc-1")
                .and_then(|e| e.session_id),
            None
        );
        assert_eq!(shell.state().notifications().len(), 1);
        assert_eq!(shell.state().active_view(), None);
        assert_eq!(shell.state().active_session(), None);
        assert_eq!(shell.state().focus_gen(), 0);
        let log2 = log2_holder.lock().unwrap().clone().expect("log2 captured");
        assert!(
            log2.lock()
                .unwrap()
                .iter()
                .any(|&(_layer, _x, y, _w, _h)| y == 24),
            "reconnected shell must restore placement at preserved bar_y=24: {:?}",
            *log2.lock().unwrap()
        );

        // Reconnecting to a server that does not advertise ShellManager fails with
        // ShellError::ExtensionUnavailable.
        let err = shell
            .reconnect(
                move || {
                    let (t3, _s3, _log3) = mock_shell_for_epoch(480, 200, 3, false);
                    Ok::<_, TransportError>(t3)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |ns| {
                    clock.fetch_add(ns, Ordering::Relaxed);
                },
                None,
            )
            .expect_err("server without ShellManager must fail reconnect");
        assert!(
            matches!(err, ShellError::ExtensionUnavailable),
            "expected ExtensionUnavailable, got {err:?}"
        );
    }

    fn welcome_frame_v2(width: u32, height: u32, manager_ver: u32) -> Vec<u8> {
        let mut w = Vec::with_capacity(44);
        w.extend_from_slice(&1_u32.to_le_bytes());
        w.extend_from_slice(&0_u16.to_le_bytes());
        w.extend_from_slice(&44_u16.to_le_bytes());
        w.extend_from_slice(&1_u64.to_le_bytes()); // epoch
        w.extend_from_slice(&2_u32.to_le_bytes()); // Rgba8Premul
        w.extend_from_slice(&width.to_le_bytes());
        w.extend_from_slice(&height.to_le_bytes());
        w.extend_from_slice(&2_u32.to_le_bytes()); // session version 2
        w.extend_from_slice(&1_u32.to_le_bytes()); // iface_count
        w.extend_from_slice(&0x0100_u32.to_le_bytes()); // ShellManager
        w.extend_from_slice(&manager_ver.to_le_bytes());
        w
    }

    type CallLog = std::sync::Arc<std::sync::Mutex<Vec<(u32, u16)>>>;

    /// A transport to a display server that accepts every request, that
    /// server's end, and the object and opcode of each call.
    pub(crate) fn mock_shell_transport_with_version(
        width: u32,
        height: u32,
        manager_ver: u32,
    ) -> (ChannelTransport, ChannelServerEnd, CallLog) {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&calls);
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
                log.lock().unwrap().push((object, opcode));
                if object == 1 && opcode == 0 && len >= 8 {
                    let _ = srv.reply(&welcome_frame_v2(width, height, manager_ver));
                } else {
                    let _ = srv.reply(&reply_ok_frame());
                }
            }
        });
        (transport, server, calls)
    }

    #[test]
    fn v1_shell_manager_rejects_overlay_menu_and_dialog_without_creating_surface() {
        let (transport, _server, calls) = mock_shell_transport_with_version(480, 200, 1);
        let mut shell = ShellClient::connect_with_top_offset(transport, 24, None)
            .expect("connect v1 shell manager");
        let calls_before = calls.lock().unwrap().len();
        let err_menu = shell
            .open_context_menu(
                kosmo_sdk::kosmo_ui::KeyMapProfile::Host,
                (8, 48),
                (240, 128),
                None,
            )
            .expect_err("v1 shell manager must reject overlay menu");
        assert!(matches!(err_menu, ShellError::ExtensionUnavailable));
        let err_dlg = shell
            .open_system_dialog("About", "Detail", (60, 48), (360, 140), None)
            .expect_err("v1 shell manager must reject overlay system dialog");
        assert!(matches!(err_dlg, ShellError::ExtensionUnavailable));
        assert_eq!(
            calls.lock().unwrap().len(),
            calls_before,
            "v1 guard must reject before issuing create_shell_surface(Overlay)"
        );
    }

    #[test]
    fn shell_menu_clamps_bar_y_enforces_freshness_rejects_vanished_app_and_opens_about() {
        use kosmo_sdk::kosmo_ui::{
            KeyMapProfile, MENU_ACTIVATE, MENU_NEXT, MENU_OPEN_SUBMENU, MenuExecError,
        };

        let (transport, mut server, _calls) = mock_shell_transport_with_version(480, 200, 2);
        let mut shell = ShellClient::connect_with_top_offset(transport, 24, None)
            .expect("connect v2 shell manager");
        let mgr = shell.manager();
        shell.register_launch("calc-1");
        shell.register_launch("calc-2");
        server
            .post(&view_appeared_frame(mgr, 10, 2, 1))
            .expect("post calc-1");
        server
            .post(&view_appeared_frame(mgr, 11, 3, 1))
            .expect("post calc-2");
        server
            .post(&active_view_changed_frame(mgr, 10, 2, 1))
            .expect("post active calc-1");
        assert_eq!(shell.poll_events().expect("poll initial"), 3);

        // 1. Opening menu at y = 0 must clamp strictly to bar_y = 24.
        shell
            .open_context_menu(KeyMapProfile::Host, (8, 0), (320, 140), None)
            .expect("open menu at y=0");
        assert_eq!(
            shell.active_overlay_rect(),
            Some(((8, 24), (320, 140))),
            "overlay y must clamp to bar_y = 24"
        );

        // 2. Advancing focus_gen in poll_events closes the stale menu immediately.
        server
            .post(&active_view_changed_frame(mgr, 11, 3, 2))
            .expect("post focus advance");
        assert_eq!(shell.poll_events().expect("poll focus advance"), 1);
        assert!(
            !shell.has_open_menu(),
            "poll_events must close open menu when focus_gen advances"
        );

        // 3. Advancing state.focus_gen while menu is open makes step_context_menu
        //    reject activation with StaleFocusGen and close the menu.
        shell
            .open_context_menu(KeyMapProfile::Host, (8, 0), (320, 140), None)
            .expect("reopen menu");
        assert_eq!(
            shell
                .step_context_menu(MENU_OPEN_SUBMENU, None)
                .expect("open submenu"),
            crate::ShellMenuStep::Updated
        );
        // Simulate focus_gen advancing inside state before MENU_ACTIVATE.
        let _ = shell
            .state_mut()
            .apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
                view_id: 10,
                session_id: 2,
                focus_gen: 3,
            });
        let stale_step = shell
            .step_context_menu(MENU_ACTIVATE, None)
            .expect("stale activate");
        assert!(
            matches!(
                stale_step,
                crate::ShellMenuStep::Rejected(MenuExecError::StaleFocusGen { .. })
            ),
            "expected StaleFocusGen when focus_gen advanced, got {stale_step:?}"
        );
        assert!(!shell.has_open_menu());

        // 4. Target app vanishing before MENU_ACTIVATE (without focus_gen advancing)
        //    must return Rejected(NotExecutable) rather than Executed.
        shell
            .open_context_menu(KeyMapProfile::Host, (8, 24), (320, 140), None)
            .expect("open menu before app disappears");
        assert_eq!(
            shell
                .step_context_menu(MENU_OPEN_SUBMENU, None)
                .expect("open submenu"),
            crate::ShellMenuStep::Updated
        );
        // Mark calc-1 exited so activate_app("calc-1") returns false.
        let _ = shell
            .state_mut()
            .apply_extension_event(ShellExtensionEvent::ViewDisappeared {
                view_id: 10,
                session_id: 2,
            });
        let vanished = shell
            .step_context_menu(MENU_ACTIVATE, None)
            .expect("activate vanished app");
        assert_eq!(
            vanished,
            crate::ShellMenuStep::Rejected(MenuExecError::NotExecutable)
        );

        // 5. Activating "About..." (`OPEN_ABOUT_DIALOG`) genuinely opens the system dialog.
        shell
            .open_context_menu(KeyMapProfile::Host, (8, 0), (320, 140), None)
            .expect("open menu for About");
        // Root items: 0=Switch App, 1=Stop Active App, 2=Separator (skipped), 3=About...
        assert_eq!(
            shell.step_context_menu(MENU_NEXT, None).expect("to stop"),
            crate::ShellMenuStep::Updated
        );
        assert_eq!(
            shell.step_context_menu(MENU_NEXT, None).expect("to about"),
            crate::ShellMenuStep::Updated
        );
        let about_step = shell
            .step_context_menu(MENU_ACTIVATE, None)
            .expect("activate About");
        assert!(matches!(
            about_step,
            crate::ShellMenuStep::Executed {
                command,
                target_app: None,
            } if command == crate::OPEN_ABOUT_DIALOG
        ));
        assert!(
            shell.has_open_dialog(),
            "About... must open the capability-gated system dialog"
        );
        let ((_, dlg_y), _) = shell.active_overlay_rect().expect("dialog overlay rect");
        assert!(dlg_y >= 24, "system dialog must open strictly below bar_y");

        // 6. Opening system dialog directly at y = 0 also clamps strictly to bar_y = 24.
        shell
            .open_system_dialog("About", "Detail", (60, 0), (360, 140), None)
            .expect("open dialog at y=0");
        assert_eq!(
            shell.active_overlay_rect(),
            Some(((60, 24), (360, 140))),
            "system dialog y must clamp to bar_y = 24"
        );
    }

    fn welcome_frame_v2_with_output(width: u32, height: u32) -> Vec<u8> {
        let mut w = Vec::with_capacity(52);
        w.extend_from_slice(&1_u32.to_le_bytes());
        w.extend_from_slice(&0_u16.to_le_bytes());
        w.extend_from_slice(&52_u16.to_le_bytes());
        w.extend_from_slice(&1_u64.to_le_bytes()); // epoch
        w.extend_from_slice(&2_u32.to_le_bytes()); // Rgba8Premul
        w.extend_from_slice(&width.to_le_bytes());
        w.extend_from_slice(&height.to_le_bytes());
        w.extend_from_slice(&2_u32.to_le_bytes()); // session version 2
        w.extend_from_slice(&2_u32.to_le_bytes()); // iface_count
        w.extend_from_slice(&0x0100_u32.to_le_bytes()); // ShellManager
        w.extend_from_slice(&2_u32.to_le_bytes());
        w.extend_from_slice(&14_u32.to_le_bytes()); // Output
        w.extend_from_slice(&1_u32.to_le_bytes());
        w
    }

    fn output_geometry_frame(
        output_obj: u32,
        output_id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> [u8; 40] {
        let mut f = [0_u8; 40];
        f[0..4].copy_from_slice(&output_obj.to_le_bytes());
        f[4..6].copy_from_slice(&0_u16.to_le_bytes()); // Output.Geometry
        f[6..8].copy_from_slice(&40_u16.to_le_bytes());
        f[8..12].copy_from_slice(&output_id.to_le_bytes());
        f[12..16].copy_from_slice(&x.to_le_bytes());
        f[16..20].copy_from_slice(&y.to_le_bytes());
        f[20..24].copy_from_slice(&w.to_le_bytes());
        f[24..28].copy_from_slice(&h.to_le_bytes());
        f[28..32].copy_from_slice(&0_u32.to_le_bytes()); // OutputTransform::Normal
        f[32..36].copy_from_slice(&1_u32.to_le_bytes()); // scale_num
        f[36..40].copy_from_slice(&1_u32.to_le_bytes()); // scale_den
        f
    }

    fn output_mode_changed_frame(output_obj: u32, output_id: u32, w: u32, h: u32) -> [u8; 24] {
        let mut f = [0_u8; 24];
        f[0..4].copy_from_slice(&output_obj.to_le_bytes());
        f[4..6].copy_from_slice(&1_u16.to_le_bytes()); // Output.ModeChanged
        f[6..8].copy_from_slice(&24_u16.to_le_bytes());
        f[8..12].copy_from_slice(&output_id.to_le_bytes());
        f[12..16].copy_from_slice(&w.to_le_bytes());
        f[16..20].copy_from_slice(&h.to_le_bytes());
        f[20..24].copy_from_slice(&60_000_u32.to_le_bytes());
        f
    }

    fn output_done_frame(output_obj: u32, output_id: u32) -> [u8; 12] {
        let mut f = [0_u8; 12];
        f[0..4].copy_from_slice(&output_obj.to_le_bytes());
        f[4..6].copy_from_slice(&3_u16.to_le_bytes()); // Output.Done
        f[6..8].copy_from_slice(&12_u16.to_le_bytes());
        f[8..12].copy_from_slice(&output_id.to_le_bytes());
        f
    }

    #[test]
    fn shell_output_snapshot_without_output_zero_drops_seed_and_disables_remove() {
        use kosmo_sdk::kosmo_ui::KeyMapProfile;

        let (mut transport, _server) = ChannelTransport::new_pair(|| MonoTime::from_nanos(0));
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
                    // Welcome advertises stale 640x480 from deleted output 0.
                    let _ = srv.reply(&welcome_frame_v2_with_output(640, 480));
                } else if object == 1 && opcode == 1 && len >= 28 {
                    let iface = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
                    let new_id = u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]);
                    let _ = srv.reply(&reply_ok_frame());
                    if iface == 14 {
                        // Initial snapshot contains ONLY output 1 (480x200).
                        let _ = srv.post(&output_geometry_frame(new_id, 1, 0, 0, 480, 200));
                        let _ = srv.post(&output_mode_changed_frame(new_id, 1, 480, 200));
                        let _ = srv.post(&output_done_frame(new_id, 1));
                    }
                } else {
                    let _ = srv.reply(&reply_ok_frame());
                }
            }
        });

        let shell = ShellClient::connect_with_top_offset(transport, 24, None)
            .expect("connect shell with output-1-only snapshot");
        assert_eq!(shell.state().output_count(), 1);
        assert!(!shell.state().outputs().contains_key(&0));
        assert!(shell.state().outputs().contains_key(&1));
        assert_eq!(shell.state().highest_removable_output_id(), None);
        assert_eq!(
            shell.state().next_logical_output_geometry(),
            (480, 0, 480, 200)
        );
        for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
            let model = shell.state().palette_model(profile);
            let add_cmd = model
                .commands()
                .iter()
                .find(|c| c.id == crate::ADD_LOGICAL_OUTPUT)
                .expect("Add Logical Output command");
            let rem_cmd = model
                .commands()
                .iter()
                .find(|c| c.id == crate::REMOVE_LOGICAL_OUTPUT)
                .expect("Remove Logical Output command");
            assert!(add_cmd.enabled);
            assert!(
                !rem_cmd.enabled,
                "Remove Logical Output must be disabled when only 1 output exists"
            );
        }
    }

    #[test]
    fn shell_output_command_maps_non_quota_rejection_to_not_executable_and_quota_to_disabled() {
        use std::sync::{Arc, Mutex};

        use kosmo_sdk::kosmo_types::{HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, NamedKey};
        use kosmo_sdk::kosmo_ui::{KeyMapProfile, MenuExecError};

        let reject_ctl: Arc<Mutex<Option<(u16, u32)>>> = Arc::new(Mutex::new(None));
        let output_obj_holder: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
        let reject_hook = Arc::clone(&reject_ctl);
        let obj_hook = Arc::clone(&output_obj_holder);

        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::from_nanos(0));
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
                    let _ = srv.reply(&welcome_frame_v2_with_output(320, 200));
                } else if object == 1 && opcode == 1 && len >= 28 {
                    let iface = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
                    let new_id = u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]);
                    let _ = srv.reply(&reply_ok_frame());
                    if iface == 14 {
                        *obj_hook.lock().unwrap() = Some(new_id);
                        let _ = srv.post(&output_geometry_frame(new_id, 0, 0, 0, 320, 200));
                        let _ = srv.post(&output_done_frame(new_id, 0));
                    }
                } else if (opcode == 5 || opcode == 6)
                    && let Some((code, detail)) = reject_hook.lock().unwrap().take()
                {
                    let _ = srv.reply(&reply_error_frame(code, detail));
                } else {
                    let _ = srv.reply(&reply_ok_frame());
                }
            }
        });

        let mut shell = ShellClient::connect_with_top_offset(transport, 24, None)
            .expect("connect shell for rejection mapping");
        let mgr = shell.manager();
        server
            .post(&active_view_changed_frame(mgr, 10, 2, 1))
            .expect("post initial focus_gen=1");
        assert_eq!(shell.poll_events().expect("poll initial focus"), 1);

        let make_char = |ch: char, ns: u64| KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning: KeyMeaning::Char(ch),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(ns),
            synthetic: false,
        };
        let make_enter = |ns: u64| KeyEvent {
            usage: HidUsage::new(0x07, 0x28),
            meaning: KeyMeaning::Named(NamedKey::EXECUTE),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(ns),
            synthetic: false,
        };

        // Non-quota rejections (InvalidArgument = 5, PermissionDenied = 3) map to NotExecutable.
        for (idx, code) in [5_u16, 3_u16].into_iter().enumerate() {
            shell
                .open_command_palette(KeyMapProfile::Host, (8, 24), (300, 160), None)
                .expect("open palette");
            let base_ns = (idx as u64 + 1) * 100;
            for (i, ch) in ['a', 'd', 'd'].into_iter().enumerate() {
                let _ = shell
                    .step_command_palette_key(make_char(ch, base_ns + i as u64), None)
                    .expect("type query");
            }
            *reject_ctl.lock().unwrap() = Some((code, 0));
            let step = shell
                .step_command_palette_key(make_enter(base_ns + 10), None)
                .expect("execute add");
            assert_eq!(
                step,
                crate::ShellPaletteStep::Rejected(MenuExecError::NotExecutable),
                "non-quota AddLogicalOutput rejection must map to NotExecutable"
            );
        }

        // QuotaExceeded (4, detail=14) maps to MenuExecError::Disabled(ADD_LOGICAL_OUTPUT).
        shell
            .open_command_palette(KeyMapProfile::Host, (8, 24), (300, 160), None)
            .expect("open palette for quota");
        for (i, ch) in ['a', 'd', 'd'].into_iter().enumerate() {
            let _ = shell
                .step_command_palette_key(make_char(ch, 500 + i as u64), None)
                .expect("type add");
        }
        *reject_ctl.lock().unwrap() = Some((4, 14));
        let quota_step = shell
            .step_command_palette_key(make_enter(510), None)
            .expect("execute add quota");
        assert_eq!(
            quota_step,
            crate::ShellPaletteStep::Rejected(MenuExecError::Disabled(crate::ADD_LOGICAL_OUTPUT))
        );

        // Non-quota RemoveLogicalOutput rejection (InvalidArgument = 5) also maps to NotExecutable.
        let out_obj = output_obj_holder.lock().unwrap().expect("bound output obj");
        server
            .post(&output_geometry_frame(out_obj, 1, 320, 0, 320, 200))
            .expect("post out 1 geom");
        server
            .post(&output_done_frame(out_obj, 1))
            .expect("post out 1 done");
        let _ = shell.poll_events().expect("poll output 1");
        assert_eq!(shell.state().output_count(), 2);

        shell
            .open_command_palette(KeyMapProfile::Host, (8, 24), (300, 160), None)
            .expect("open palette for remove");
        for (i, ch) in ['r', 'e', 'm'].into_iter().enumerate() {
            let _ = shell
                .step_command_palette_key(make_char(ch, 600 + i as u64), None)
                .expect("type rem");
        }
        *reject_ctl.lock().unwrap() = Some((5, 0));
        let rem_step = shell
            .step_command_palette_key(make_enter(610), None)
            .expect("execute remove");
        assert_eq!(
            rem_step,
            crate::ShellPaletteStep::Rejected(MenuExecError::NotExecutable)
        );
    }

    /// A picture of the palette that no commit could show is kept: while the
    /// server holds both buffers, and when the queue of requests is full. The
    /// focus that comes then changes nothing in the picture, and its round
    /// commits the kept one, once.
    #[test]
    fn a_picture_that_no_commit_showed_is_committed_with_the_next_focus() {
        use std::sync::{Arc, Mutex};

        use kosmo_client::TransportError;
        use kosmo_client::channel::DEFAULT_SERVER_EVENT_CAPACITY;
        use kosmo_sdk::kosmo_types::{HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet};
        use kosmo_sdk::kosmo_ui::KeyMapProfile;

        /// The object, the sequence number and the buffer of each commit in
        /// the queue, which the server takes.
        fn commits(server: &mut ChannelServerEnd) -> Vec<(u32, u64, u32)> {
            let mut buf = [0_u8; 512];
            let mut taken = Vec::new();
            while server.take_queued(&mut buf).is_some() {
                // Surface.Commit: header(8) + seq(8) + buffer(4) + damage.
                assert_eq!(buf[4..6], 0_u16.to_le_bytes());
                taken.push((
                    u32::from_le_bytes(buf[0..4].try_into().unwrap()),
                    u64::from_le_bytes(buf[8..16].try_into().unwrap()),
                    u32::from_le_bytes(buf[16..20].try_into().unwrap()),
                ));
            }
            taken
        }

        fn release(server: &mut ChannelServerEnd, (_, seq, buffer): (u32, u64, u32)) {
            let mut f = [0_u8; 16];
            f[0..4].copy_from_slice(&buffer.to_le_bytes());
            f[6..8].copy_from_slice(&16_u16.to_le_bytes());
            f[8..16].copy_from_slice(&seq.to_le_bytes());
            server.post(&f).expect("post Buffer.Released");
        }

        let ids = Arc::new(Mutex::new((0_u32, 0_u32)));
        let ids_hook = Arc::clone(&ids);
        // One queued request that the server has not taken fills the queue.
        let (mut transport, mut server) =
            ChannelTransport::with_capacities(1, DEFAULT_SERVER_EVENT_CAPACITY, || {
                MonoTime::from_nanos(0)
            });
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; 512];
            while srv.take_queued(&mut buf).is_some() {}
            while let Some((_, mem)) = srv.take_call(&mut buf) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let word = |at: usize| u32::from_le_bytes(buf[at..at + 4].try_into().unwrap());
                let (object, opcode) = (word(0), u16::from_le_bytes([buf[4], buf[5]]));
                let mut ids = ids_hook.lock().unwrap();
                if object == 1 && opcode == 0 {
                    // The offer of the shell manager and one of a seat.
                    let mut frame = welcome_frame_v2(320, 200, 2);
                    frame[6..8].copy_from_slice(&52_u16.to_le_bytes());
                    frame[32..36].copy_from_slice(&2_u32.to_le_bytes());
                    frame.extend_from_slice(&5_u32.to_le_bytes());
                    frame.extend_from_slice(&2_u32.to_le_bytes());
                    let _ = srv.reply(&frame);
                    continue;
                }
                if object == 1 && opcode == 1 && u16::from_le_bytes([buf[16], buf[17]]) == 5 {
                    ids.0 = word(24);
                } else if object == ids.0 && opcode == 0 {
                    ids.1 = word(16);
                }
                let _ = srv.reply(&reply_ok_frame());
            }
        });
        let mut shell =
            ShellClient::connect_with_top_offset(transport, 24, None).expect("connect shell");
        let (_, keyboard) = *ids.lock().unwrap();
        assert_ne!(keyboard, 0);
        shell
            .open_command_palette(KeyMapProfile::Host, (8, 24), (300, 160), None)
            .expect("open palette");
        let opened = commits(&mut server);
        assert_eq!(opened.len(), 1);
        let palette = opened[0].0;

        let mut time = 0;
        let mut press = |shell: &mut ShellClient<ChannelTransport>, ch| {
            time += 1;
            shell.step_command_palette_key(
                KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Char(ch),
                    mods: ModSet::EMPTY,
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(time),
                    synthetic: false,
                },
                None,
            )
        };
        // The commits of the round that the focus starts.
        let focus = |shell: &mut ShellClient<ChannelTransport>, server: &mut ChannelServerEnd| {
            let mut f = [0_u8; 28];
            f[0..4].copy_from_slice(&keyboard.to_le_bytes());
            f[6..8].copy_from_slice(&28_u16.to_le_bytes());
            f[8..12].copy_from_slice(&palette.to_le_bytes());
            f[12..20].copy_from_slice(&1_u64.to_le_bytes()); // epoch
            f[20..28].copy_from_slice(&1_u64.to_le_bytes()); // focus_gen
            server.post(&f).expect("post Keyboard.Enter");
            shell.poll_events().expect("poll the focus");
            commits(server)
        };

        // The server holds both buffers when the second character comes.
        press(&mut shell, 'a').expect("type a");
        let typed = commits(&mut server);
        assert_eq!(typed.len(), 1);
        press(&mut shell, 'd').expect("type d");
        assert!(commits(&mut server).is_empty());
        release(&mut server, opened[0]);
        release(&mut server, typed[0]);
        let kept = focus(&mut shell, &mut server);
        assert_eq!(kept.len(), 1);
        release(&mut server, kept[0]);
        assert!(focus(&mut shell, &mut server).is_empty());

        // The queue is full when the second character comes.
        press(&mut shell, 'x').expect("type x");
        assert!(matches!(
            press(&mut shell, 'y'),
            Err(ShellError::Client(ClientError::Transport(
                TransportError::QueueFull
            )))
        ));
        let typed = commits(&mut server);
        assert_eq!(typed.len(), 1);
        release(&mut server, typed[0]);
        let kept = focus(&mut shell, &mut server);
        assert_eq!(kept.len(), 1);
        release(&mut server, kept[0]);
        assert!(focus(&mut shell, &mut server).is_empty());
    }
}
