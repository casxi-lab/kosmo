//! The behaviour of the headless backend that the conformance suite does
//! not cover, through its inherent methods only, so these tests run with
//! and without the feature `test-hooks`.

use std::collections::BTreeMap;

use kosmo_backend_headless::{HEADLESS_EPOCH, HeadlessBackend};
use kosmo_platform::accesskit::{NodeId, TreeId, TreeUpdate};
use kosmo_platform::{
    AccessibilitySink, ClipboardPort, ClipboardSnapshot, Clock, EventSource, PixelSize, Platform,
    PlatformCaps, PlatformError, PlatformEvent, PresentationOutcome, Presenter, ResourceId,
    ResourceProvider, Stamp, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_types::{
    DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    PixelFormat,
};

#[allow(clippy::unwrap_used, reason = "a fixed size that is valid")]
fn size() -> PixelSize {
    PixelSize::new(8, 6).unwrap()
}

fn backend() -> HeadlessBackend {
    let caps = PlatformCaps::new(vec![PixelFormat::Rgba8Premul], size());
    HeadlessBackend::new(
        caps,
        BTreeMap::from([(ResourceId::new("a"), vec![1, 2, 3])]),
    )
}

fn main_surface() -> SurfaceRequest {
    SurfaceRequest {
        role: SurfaceRole::Main,
        size: size(),
        format: PixelFormat::Rgba8Premul,
    }
}

#[allow(clippy::unwrap_used, reason = "a failed wait fails the calling test")]
fn wait(
    backend: &mut HeadlessBackend,
    deadline: Option<MonoTime>,
) -> (WaitEnd, Vec<PlatformEvent>) {
    let mut events = Vec::new();
    let end = backend.wait(deadline, &mut events).unwrap();
    (end, events)
}

fn key(surface: SurfaceId, stamp: Stamp, nanos: u64) -> PlatformEvent {
    PlatformEvent::Key {
        surface,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning: KeyMeaning::Char('a'),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(nanos),
            synthetic: false,
        },
    }
}

#[test]
fn a_main_surface_is_configured_and_focused() {
    let mut backend = backend();
    let surface = backend.create_surface(main_surface()).unwrap();
    let stamp = Stamp::new(HEADLESS_EPOCH, FocusGen::new(1));
    assert_eq!(
        wait(&mut backend, None),
        (
            WaitEnd::Events,
            vec![
                PlatformEvent::Configure {
                    surface,
                    size: size()
                },
                PlatformEvent::FocusIn { surface, stamp },
            ]
        )
    );
    assert_eq!(wait(&mut backend, None), (WaitEnd::Idle, vec![]));
}

#[test]
fn inherent_methods_inject_like_the_test_hooks() {
    // The sequence of the first conformance requirement.
    let mut backend = backend();
    let surface = backend.create_surface(main_surface()).unwrap();
    wait(&mut backend, None);
    let old = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let new = Stamp::new(Epoch::new(1), FocusGen::new(2));
    let injected = [
        key(surface, old, 1),
        PlatformEvent::FocusIn {
            surface,
            stamp: new,
        },
        key(surface, new, 2),
    ];
    for event in injected {
        backend.inject(event).unwrap();
    }
    assert_eq!(
        wait(&mut backend, None),
        (WaitEnd::Events, injected.to_vec())
    );
    assert_eq!(wait(&mut backend, None), (WaitEnd::Idle, vec![]));
}

#[test]
fn inherent_methods_advance_the_clock_like_the_test_hooks() {
    // The sequence of the fourth conformance requirement.
    let mut backend = backend();
    assert_eq!(backend.now(), MonoTime::ZERO);
    backend.advance_to(MonoTime::from_nanos(10)).unwrap();
    assert_eq!(backend.now(), MonoTime::from_nanos(10));
    wait(&mut backend, None);
    wait(&mut backend, Some(MonoTime::from_nanos(20)));
    assert_eq!(backend.now(), MonoTime::from_nanos(10));
    assert_eq!(
        backend.advance_to(MonoTime::from_nanos(5)),
        Err(PlatformError::InvalidArgument)
    );
    assert_eq!(backend.now(), MonoTime::from_nanos(10));
}

#[test]
fn destroying_a_surface_drops_only_the_events_that_the_backend_queued_for_it() {
    let mut backend = backend();
    let surface = backend.create_surface(main_surface()).unwrap();
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    backend.inject(key(surface, stamp, 1)).unwrap();
    let whole = DamageRect::new(0, 0, 8, 6).unwrap();
    backend.present(surface, &[whole]).unwrap();
    backend.destroy_surface(surface).unwrap();
    // Neither the configuration and focus of the surface nor the release
    // of its buffer stay.
    assert_eq!(
        wait(&mut backend, None),
        (WaitEnd::Events, vec![key(surface, stamp, 1)])
    );
    assert_eq!(wait(&mut backend, None), (WaitEnd::Idle, vec![]));
}

#[test]
fn a_release_comes_back_in_the_order_it_arose() {
    let mut backend = backend();
    let surface = backend.create_surface(main_surface()).unwrap();
    wait(&mut backend, None);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    backend.inject(key(surface, stamp, 1)).unwrap();
    let whole = DamageRect::new(0, 0, 8, 6).unwrap();
    backend.present(surface, &[whole]).unwrap();
    backend.inject(key(surface, stamp, 2)).unwrap();
    assert_eq!(
        wait(&mut backend, None),
        (
            WaitEnd::Events,
            vec![
                key(surface, stamp, 1),
                PlatformEvent::Released { surface },
                PlatformEvent::PresentationFeedback {
                    surface,
                    commit_seq: 1,
                    outcome: PresentationOutcome::Presented {
                        time: MonoTime::ZERO,
                    },
                },
                key(surface, stamp, 2),
            ]
        )
    );
}

#[test]
fn a_presentation_keeps_its_rectangles_inside_the_buffer() {
    let mut backend = backend();
    let surface = backend.create_surface(main_surface()).unwrap();
    let outside = DamageRect::new(7, 0, 2, 1).unwrap();
    assert_eq!(
        backend.present(surface, &[outside]),
        Err(PlatformError::InvalidArgument)
    );
    let inside = DamageRect::new(7, 5, 1, 1).unwrap();
    assert_eq!(backend.present(surface, &[inside]), Ok(()));
    assert_eq!(
        backend.present(surface, &[inside]),
        Err(PlatformError::Busy)
    );
}

#[test]
fn a_surface_beyond_the_buffer_limit_is_an_invalid_argument() {
    let mut backend = backend();
    let mut request = main_surface();
    request.size = PixelSize::new(8_192, 8_192).unwrap();
    assert_eq!(
        backend.create_surface(request),
        Err(PlatformError::InvalidArgument)
    );
    assert_eq!(wait(&mut backend, None), (WaitEnd::Idle, vec![]));
}

#[test]
fn after_shutdown_every_port_is_disconnected() {
    let mut backend = backend();
    let surface = backend.create_surface(main_surface()).unwrap();
    assert_eq!(backend.shutdown(), Ok(()));
    let mut events = Vec::new();
    assert_eq!(
        backend.wait(None, &mut events),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.create_surface(main_surface()),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.buffer(surface).err(),
        Some(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.resource(ResourceId::new("a")),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.inject(key(surface, Stamp::new(Epoch::new(1), FocusGen::new(1)), 1)),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.destroy_surface(surface),
        Err(PlatformError::Disconnected)
    );
    let whole = DamageRect::new(0, 0, 8, 6).unwrap();
    assert_eq!(
        backend.present(surface, &[whole]),
        Err(PlatformError::Disconnected)
    );
    let update = TreeUpdate {
        nodes: vec![],
        tree: None,
        tree_id: TreeId::ROOT,
        focus: NodeId(1),
    };
    assert_eq!(
        backend.update(surface, update),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.advance_to(MonoTime::from_nanos(1)),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.request_frame(surface),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.set_clipboard(
            surface,
            ClipboardSnapshot::new(vec!["text/plain".into()], b"x".to_vec())
        ),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.get_clipboard(surface, "text/plain"),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.close_surface(surface),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(backend.shutdown(), Ok(()));
}

#[test]
fn stale_focus_out_and_unfocused_destroy_preserve_clipboard_focus() {
    let mut backend = backend();
    let main = backend.create_surface(main_surface()).unwrap();
    let overlay = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Overlay,
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    wait(&mut backend, None);

    let snap = ClipboardSnapshot::new(vec!["text/plain".into()], b"keep".to_vec());
    backend.set_clipboard(main, snap).unwrap();

    // A FocusOut with a stale stamp does not revoke focus.
    backend
        .inject(PlatformEvent::FocusOut {
            surface: main,
            stamp: Stamp::new(HEADLESS_EPOCH, FocusGen::new(99)),
        })
        .unwrap();
    wait(&mut backend, None);
    assert_eq!(
        backend
            .get_clipboard(main, "text/plain")
            .unwrap()
            .unwrap()
            .bytes,
        b"keep"
    );

    // Destroying an unfocused auxiliary surface preserves main's focus.
    backend.destroy_surface(overlay).unwrap();
    assert_eq!(
        backend
            .get_clipboard(main, "text/plain")
            .unwrap()
            .unwrap()
            .bytes,
        b"keep"
    );

    // Destroying the focused surface clears focus; another surface cannot read
    // until it receives FocusIn.
    let other = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Overlay,
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    wait(&mut backend, None);
    backend.destroy_surface(main).unwrap();
    assert_eq!(
        backend.get_clipboard(other, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );
}

#[test]
fn destroy_surface_drops_pending_frame_feedback_and_closes_dialog_children() {
    let mut backend = backend();
    let main = backend.create_surface(main_surface()).unwrap();
    let dialog = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(main),
                modal: true,
            },
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    wait(&mut backend, None);

    // close_surface rejects Main with InvalidArgument, coalesces duplicate
    // pending close notifications on auxiliary surfaces, and allows re-queuing
    // once delivered.
    assert_eq!(
        backend.close_surface(main),
        Err(PlatformError::InvalidArgument)
    );
    assert_eq!(wait(&mut backend, None), (WaitEnd::Idle, vec![]));

    backend.close_surface(dialog).unwrap();
    backend.close_surface(dialog).unwrap();
    assert_eq!(
        wait(&mut backend, None),
        (
            WaitEnd::Events,
            vec![PlatformEvent::SurfaceClosed { surface: dialog }]
        )
    );
    backend.close_surface(dialog).unwrap();
    assert_eq!(
        wait(&mut backend, None),
        (
            WaitEnd::Events,
            vec![PlatformEvent::SurfaceClosed { surface: dialog }]
        )
    );

    // Queue Frame + Released + PresentationFeedback on main, plus an injected key.
    backend.request_frame(main).unwrap();
    let whole = DamageRect::new(0, 0, 8, 6).unwrap();
    backend.present(main, &[whole]).unwrap();
    let injected = key(main, Stamp::new(HEADLESS_EPOCH, FocusGen::new(1)), 77);
    backend.inject(injected).unwrap();

    // Destroying main drops its Frame/Released/Feedback, keeps injected key,
    // and queues SurfaceClosed for its parented Dialog child.
    backend.destroy_surface(main).unwrap();
    assert_eq!(backend.close_surface(main), Err(PlatformError::StaleHandle));
    assert_eq!(
        wait(&mut backend, None),
        (
            WaitEnd::Events,
            vec![injected, PlatformEvent::SurfaceClosed { surface: dialog }]
        )
    );
}

#[test]
fn surface_lost_adopts_new_epoch_for_subsequent_focus_stamps() {
    let mut backend = backend();
    let old = backend.create_surface(main_surface()).unwrap();
    let (_, initial) = wait(&mut backend, None);
    assert!(initial.contains(&PlatformEvent::FocusIn {
        surface: old,
        stamp: Stamp::new(HEADLESS_EPOCH, FocusGen::new(1)),
    }));

    // Injecting SurfaceLost does not change epoch until wait delivers it.
    let new_epoch = Epoch::new(5);
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: old,
            new_epoch,
        })
        .unwrap();
    let before_wait = backend.create_surface(main_surface()).unwrap();
    let (_, events) = wait(&mut backend, None);
    assert!(events.contains(&PlatformEvent::SurfaceLost {
        surface: old,
        new_epoch,
    }));
    assert!(events.contains(&PlatformEvent::FocusIn {
        surface: before_wait,
        stamp: Stamp::new(HEADLESS_EPOCH, FocusGen::new(2)),
    }));

    // After SurfaceLost was delivered, rebuilding creates a surface whose
    // FocusIn carries new_epoch.
    backend.destroy_surface(old).unwrap();
    backend.destroy_surface(before_wait).unwrap();
    let rebuilt = backend.create_surface(main_surface()).unwrap();
    let (_, rebuilt_events) = wait(&mut backend, None);
    let expected_stamp = Stamp::new(new_epoch, FocusGen::new(3));
    assert!(rebuilt_events.contains(&PlatformEvent::FocusIn {
        surface: rebuilt,
        stamp: expected_stamp,
    }));

    // Verify old-epoch keys drop with Dropped::Epoch and new-epoch keys deliver
    // when fed through kosmo_ui::Runtime.
    let mut runtime = kosmo_ui::Runtime::new();
    let mut app = EpochCheckApp::default();
    let mut round1 = kosmo_ui::Input::new(MonoTime::from_nanos(1));
    round1.events.push(kosmo_ui::Event::FocusIn {
        surface: rebuilt,
        stamp: expected_stamp,
    });
    runtime.round(&mut app, round1).finish(&app);

    let key_ev = KeyEvent {
        usage: HidUsage::new(0x07, 0x28),
        meaning: KeyMeaning::Named(kosmo_types::NamedKey::EXECUTE),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(2),
        synthetic: false,
    };
    let mut round2 = kosmo_ui::Input::new(MonoTime::from_nanos(2));
    round2.events.push(kosmo_ui::Event::Key {
        surface: rebuilt,
        stamp: Stamp::new(HEADLESS_EPOCH, FocusGen::new(3)),
        event: key_ev,
    });
    round2.events.push(kosmo_ui::Event::Key {
        surface: rebuilt,
        stamp: expected_stamp,
        event: key_ev,
    });
    runtime.round(&mut app, round2).finish(&app);
    assert_eq!(runtime.counts().dropped_epoch, 1);
    assert_eq!(app.executed, 1);
}

#[derive(Default)]
struct EpochCheckPort;

impl kosmo_ui::JobPort for EpochCheckPort {
    type Request = ();
    type Submission = ();
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();
    fn submit(&mut self, _: ()) -> Result<(), ()> {
        Ok(())
    }
    fn cancel(&mut self, _: &()) {}
    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone, Debug, PartialEq)]
struct EpochCheckControl;

impl kosmo_ui::Control<EpochCheckApp> for EpochCheckControl {
    type State = ();
    fn kind(&self) -> kosmo_ui::Kind {
        kosmo_ui::Kind::new("root")
    }
    fn draw(&self, _: &mut kosmo_ui::DrawContext<'_, ()>) {}
}

#[derive(Default)]
struct EpochCheckApp {
    executed: u32,
}

impl kosmo_ui::App for EpochCheckApp {
    type Message = ();
    type Control = EpochCheckControl;
    type Port = EpochCheckPort;
    fn update(&mut self, message: kosmo_ui::Message<Self>, _: &mut kosmo_ui::Out<Self>) {
        if matches!(message, kosmo_ui::Message::Own(())) {
            self.executed += 1;
        }
    }
    fn view(&self) -> kosmo_ui::View<EpochCheckControl> {
        kosmo_ui::View::new(kosmo_ui::Key::new(0), EpochCheckControl)
            .region()
            .focused()
    }
    fn command(&self, command: &kosmo_ui::Command) -> Option<()> {
        (command.id == kosmo_ui::EVALUATE_SELECTION).then_some(())
    }
}

#[test]
fn dialog_cannot_parent_on_overlay() {
    let mut backend = backend();
    let main = backend.create_surface(main_surface()).unwrap();
    let overlay = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Overlay,
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let anchor = DamageRect::new(0, 0, 4, 4).unwrap();
    let popup_on_overlay = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent: overlay,
                anchor,
            },
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let nested_popup_on_overlay = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent: popup_on_overlay,
                anchor,
            },
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let popup_on_main = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent: main,
                anchor,
            },
            size: size(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();

    for forbidden_parent in [overlay, popup_on_overlay, nested_popup_on_overlay] {
        for modal in [true, false] {
            assert_eq!(
                backend.create_surface(SurfaceRequest {
                    role: SurfaceRole::Dialog {
                        parent: Some(forbidden_parent),
                        modal,
                    },
                    size: size(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::InvalidArgument)
            );
        }
    }

    // A dialog attached to a popup whose ancestor chain terminates at Main is accepted.
    assert!(
        backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Dialog {
                    parent: Some(popup_on_main),
                    modal: true,
                },
                size: size(),
                format: PixelFormat::Rgba8Premul,
            })
            .is_ok()
    );
}

#[test]
fn surface_lost_ignores_regressive_epoch() {
    let mut backend = backend();
    let first = backend.create_surface(main_surface()).unwrap();
    wait(&mut backend, None);

    let higher = Epoch::new(5);
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: first,
            new_epoch: higher,
        })
        .unwrap();
    wait(&mut backend, None);

    // Injecting an older or equal epoch must not regress the backend epoch.
    for (expected_gen, regressive) in
        (2_u64..).zip([Epoch::new(3), HEADLESS_EPOCH, Epoch::new(0), higher])
    {
        backend
            .inject(PlatformEvent::SurfaceLost {
                surface: first,
                new_epoch: regressive,
            })
            .unwrap();
        wait(&mut backend, None);

        let rebuilt = backend.create_surface(main_surface()).unwrap();
        let (_, events) = wait(&mut backend, None);
        assert!(events.contains(&PlatformEvent::FocusIn {
            surface: rebuilt,
            stamp: Stamp::new(higher, FocusGen::new(expected_gen)),
        }));
        backend.destroy_surface(rebuilt).unwrap();
    }
    backend.destroy_surface(first).unwrap();
}
