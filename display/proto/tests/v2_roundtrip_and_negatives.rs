//! Round-trip and bounded-decoding negative tests covering all 68 new/v2
//! wire message forms across active core interfaces (`1..=6`, `12..=16`),
//! privileged shell-extension v2 (`0x0100..=0x0101`), reserved slot skeletons
//! (`7..=11`), and the unbound reserved `Capture` (`17`) slot.

use std::collections::BTreeSet;

use kosmo_proto::{
    CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList, Direction,
    EncodeError, Event, FormatSet, FrameHeader, HEADER_LEN, InterfaceId, InterfaceList,
    InterfaceOffer, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, MAX_FRAME,
    MAX_FRAME_V2, MAX_KEYBOARD_V1_NAMED_KEY, MAX_KEYBOARD_V2_NAMED_KEY, MAX_TEXT_INPUT_BYTES,
    Message, ObjectId, ObjectTable, OutputTransform, PointerAxis, RESERVED_SKELETON_MESSAGE_COUNT,
    RESERVED_SKELETON_OBJECT_COUNT, RawDamageRect, Request, ReservedEvent, ReservedRequest,
    SEAT_CAP_KEYBOARD, SEAT_CAP_POINTER, SEAT_CAP_TOUCH, SHELL_EXTENSION_MESSAGE_COUNT,
    SHELL_EXTENSION_OBJECT_COUNT, SHELL_EXTENSION_V2_MESSAGE_COUNT, SeatCapabilities, ShellEvent,
    ShellLayer, ShellRequest, TextInputText, ViolationReason, WireErrorCode, WireWriter,
    app_view_req, clipboard_evt, clipboard_req, decode_event, decode_request,
    decode_with_interface, decode_with_interface_and_limit, embedded_view_evt, embedded_view_req,
    encode_event, encode_message, encode_message_vec, encode_request, ime_session_req,
    keyboard_evt, output_evt, pointer_evt, seat_evt, session_evt, session_req, shell_manager_evt,
    shell_manager_req, shell_surface_req, surface_req, text_input_evt, text_input_req, touch_evt,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn tag(text: &str) -> ClipboardTypeTag {
    ClipboardTypeTag::from_str_checked(text).unwrap()
}

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn text256(text: &str) -> TextInputText {
    TextInputText::from_str_checked(text).unwrap()
}

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn one_mime() -> ClipboardTypeList {
    let mut list = ClipboardTypeList::new();
    list.push(tag("text/plain;charset=utf-8")).unwrap();
    list
}

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn v2_object_table() -> ObjectTable {
    let mut table = ObjectTable::with_session(2).unwrap();
    table.insert_client(oid(2), InterfaceId::Buffer, 1).unwrap();
    table
        .insert_client(oid(3), InterfaceId::Surface, 2)
        .unwrap();
    table
        .insert_client(oid(4), InterfaceId::AppView, 2)
        .unwrap();
    table.insert_client(oid(5), InterfaceId::Seat, 2).unwrap();
    table
        .insert_client(oid(6), InterfaceId::Keyboard, 2)
        .unwrap();
    table.insert_client(oid(12), InterfaceId::Popup, 1).unwrap();
    table
        .insert_client(oid(13), InterfaceId::Clipboard, 1)
        .unwrap();
    table
        .insert_client(oid(14), InterfaceId::Output, 1)
        .unwrap();
    table
        .insert_client(oid(15), InterfaceId::FrameCredit, 1)
        .unwrap();
    table
        .insert_client(oid(16), InterfaceId::PresentationFeedback, 1)
        .unwrap();
    table
        .insert_client(oid(20), InterfaceId::ShellManager, 2)
        .unwrap();
    table
        .insert_client(oid(21), InterfaceId::ShellSurface, 2)
        .unwrap();
    table
}

struct Case {
    name: &'static str,
    interface: InterfaceId,
    version: u32,
    object: ObjectId,
    message: Message,
}

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn all_68_v2_cases() -> Vec<Case> {
    let mut damage = DamageRectList::new();
    damage.push(RawDamageRect::new(4, 8, 32, 16)).unwrap();

    let payload = ClipboardPayload::from_slice(b"kosmo clipboard payload").unwrap();

    vec![
        // Session v2 (3)
        Case {
            name: "session_create_popup",
            interface: InterfaceId::Session,
            version: 2,
            object: ObjectId::SESSION,
            message: Message::Request(Request::CreatePopup {
                queued_before: 1,
                new_id: oid(30),
                version: 1,
                surface: oid(3),
                parent: oid(3),
                anchor_x: 10,
                anchor_y: 20,
                anchor_width: 40,
                anchor_height: 24,
                width: 120,
                height: 80,
            }),
        },
        Case {
            name: "session_create_dialog",
            interface: InterfaceId::Session,
            version: 2,
            object: ObjectId::SESSION,
            message: Message::Request(Request::CreateDialog {
                queued_before: 2,
                new_id: oid(31),
                version: 2,
                surface: oid(3),
                parent: 4,
                modal: true,
            }),
        },
        Case {
            name: "session_lost",
            interface: InterfaceId::Session,
            version: 2,
            object: ObjectId::SESSION,
            message: Message::Event(Event::SessionLost {
                epoch: Epoch::new(9),
            }),
        },
        // Popup v1 (4)
        Case {
            name: "popup_reposition",
            interface: InterfaceId::Popup,
            version: 1,
            object: oid(12),
            message: Message::Request(Request::PopupReposition {
                queued_before: 3,
                anchor_x: 12,
                anchor_y: 24,
                anchor_width: 48,
                anchor_height: 16,
                width: 160,
                height: 96,
            }),
        },
        Case {
            name: "popup_destroy",
            interface: InterfaceId::Popup,
            version: 1,
            object: oid(12),
            message: Message::Request(Request::PopupDestroy),
        },
        Case {
            name: "popup_configure",
            interface: InterfaceId::Popup,
            version: 1,
            object: oid(12),
            message: Message::Event(Event::PopupConfigure {
                x: 16,
                y: 32,
                width: 160,
                height: 96,
            }),
        },
        Case {
            name: "popup_dismissed",
            interface: InterfaceId::Popup,
            version: 1,
            object: oid(12),
            message: Message::Event(Event::PopupDismissed),
        },
        // Clipboard v1 (6)
        Case {
            name: "clipboard_set_snapshot",
            interface: InterfaceId::Clipboard,
            version: 1,
            object: oid(13),
            message: Message::Request(Request::ClipboardSetSnapshot {
                queued_before: 4,
                focus_surface: oid(3),
                input_serial: 77,
                types: one_mime(),
                payload,
            }),
        },
        Case {
            name: "clipboard_read_snapshot",
            interface: InterfaceId::Clipboard,
            version: 1,
            object: oid(13),
            message: Message::Request(Request::ClipboardReadSnapshot {
                queued_before: 5,
                focus_surface: oid(3),
                input_serial: 78,
                expected_version: 3,
                wanted_type: tag("text/plain;charset=utf-8"),
            }),
        },
        Case {
            name: "clipboard_clear",
            interface: InterfaceId::Clipboard,
            version: 1,
            object: oid(13),
            message: Message::Request(Request::ClipboardClear { queued_before: 6 }),
        },
        Case {
            name: "clipboard_destroy",
            interface: InterfaceId::Clipboard,
            version: 1,
            object: oid(13),
            message: Message::Request(Request::ClipboardDestroy),
        },
        Case {
            name: "clipboard_offer_available",
            interface: InterfaceId::Clipboard,
            version: 1,
            object: oid(13),
            message: Message::Event(Event::ClipboardOfferAvailable {
                version: 4,
                types: one_mime(),
            }),
        },
        Case {
            name: "clipboard_snapshot_data",
            interface: InterfaceId::Clipboard,
            version: 1,
            object: oid(13),
            message: Message::Event(Event::ClipboardSnapshotData {
                version: 4,
                type_tag: tag("text/plain;charset=utf-8"),
                payload,
            }),
        },
        // Output v1 (5)
        Case {
            name: "output_destroy",
            interface: InterfaceId::Output,
            version: 1,
            object: oid(14),
            message: Message::Request(Request::OutputDestroy),
        },
        Case {
            name: "output_geometry",
            interface: InterfaceId::Output,
            version: 1,
            object: oid(14),
            message: Message::Event(Event::OutputGeometry {
                output_id: 1,
                x: 0,
                y: 0,
                logical_width: 800,
                logical_height: 480,
                transform: OutputTransform::Rotate90,
                scale_num: 2,
                scale_den: 1,
            }),
        },
        Case {
            name: "output_mode_changed",
            interface: InterfaceId::Output,
            version: 1,
            object: oid(14),
            message: Message::Event(Event::OutputModeChanged {
                output_id: 1,
                logical_width: 1024,
                logical_height: 600,
                refresh_millihz: 60_000,
            }),
        },
        Case {
            name: "output_removed",
            interface: InterfaceId::Output,
            version: 1,
            object: oid(14),
            message: Message::Event(Event::OutputRemoved { output_id: 2 }),
        },
        Case {
            name: "output_done",
            interface: InterfaceId::Output,
            version: 1,
            object: oid(14),
            message: Message::Event(Event::OutputDone { output_id: 1 }),
        },
        // Surface v2 + FrameCredit v1 + PresentationFeedback v1 (8)
        Case {
            name: "surface_commit_v2",
            interface: InterfaceId::Surface,
            version: 2,
            object: oid(3),
            message: Message::Request(Request::SurfaceCommitV2 {
                seq: 11,
                buffer: oid(2),
                damage,
                trace: 0x1122_3344_5566_7788,
            }),
        },
        Case {
            name: "surface_request_frame",
            interface: InterfaceId::Surface,
            version: 2,
            object: oid(3),
            message: Message::Request(Request::SurfaceRequestFrame {
                queued_before: 7,
                new_id: oid(32),
                version: 1,
            }),
        },
        Case {
            name: "surface_request_feedback",
            interface: InterfaceId::Surface,
            version: 2,
            object: oid(3),
            message: Message::Request(Request::SurfaceRequestFeedback {
                queued_before: 8,
                new_id: oid(33),
                version: 1,
                commit_seq: 11,
            }),
        },
        Case {
            name: "frame_credit_destroy",
            interface: InterfaceId::FrameCredit,
            version: 1,
            object: oid(15),
            message: Message::Request(Request::FrameCreditDestroy),
        },
        Case {
            name: "frame_credit_credit",
            interface: InterfaceId::FrameCredit,
            version: 1,
            object: oid(15),
            message: Message::Event(Event::FrameCredit {
                target_time: 16_666_666,
                interval_ns: 16_666_666,
            }),
        },
        Case {
            name: "presentation_feedback_destroy",
            interface: InterfaceId::PresentationFeedback,
            version: 1,
            object: oid(16),
            message: Message::Request(Request::PresentationFeedbackDestroy),
        },
        Case {
            name: "presentation_feedback_presented",
            interface: InterfaceId::PresentationFeedback,
            version: 1,
            object: oid(16),
            message: Message::Event(Event::PresentationPresented {
                commit_seq: 11,
                time: 20_000_000,
                trace: 0x1122_3344_5566_7788,
            }),
        },
        Case {
            name: "presentation_feedback_discarded",
            interface: InterfaceId::PresentationFeedback,
            version: 1,
            object: oid(16),
            message: Message::Event(Event::PresentationDiscarded {
                commit_seq: 12,
                trace: 0xCAFE_BABE_DEAD_BEEF,
            }),
        },
        // AppView v2 (2)
        Case {
            name: "app_view_ack_configure",
            interface: InterfaceId::AppView,
            version: 2,
            object: oid(4),
            message: Message::Request(Request::AppViewAckConfigure { serial: 55 }),
        },
        Case {
            name: "app_view_configure_v2",
            interface: InterfaceId::AppView,
            version: 2,
            object: oid(4),
            message: Message::Event(Event::AppViewConfigureV2 {
                width: 640,
                height: 360,
                serial: 55,
            }),
        },
        // Seat v2 (1)
        Case {
            name: "seat_capabilities",
            interface: InterfaceId::Seat,
            version: 2,
            object: oid(5),
            message: Message::Event(Event::SeatCapabilities {
                caps: SeatCapabilities::KEYBOARD,
            }),
        },
        // Keyboard v2 (1)
        Case {
            name: "keyboard_key_v2",
            interface: InterfaceId::Keyboard,
            version: 2,
            object: oid(6),
            message: Message::Event(Event::KeyboardKeyV2 {
                surface: oid(3),
                epoch: Epoch::new(7),
                focus_gen: FocusGen::new(22),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x4E),
                    meaning: KeyMeaning::Named(NamedKey::PAGE_DOWN),
                    mods: ModSet::from_bits(0x0002),
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(5_000_000),
                    synthetic: false,
                },
                trace: 0x99AA_BBCC_DDEE_FF00,
            }),
        },
        // ShellManager v2 + ShellSurface v2 (10)
        Case {
            name: "shell_surface_set_visible",
            interface: InterfaceId::ShellSurface,
            version: 2,
            object: oid(21),
            message: Message::Request(Request::Shell(ShellRequest::SetVisible {
                queued_before: 9,
                visible: false,
            })),
        },
        Case {
            name: "shell_surface_set_layer",
            interface: InterfaceId::ShellSurface,
            version: 2,
            object: oid(21),
            message: Message::Request(Request::Shell(ShellRequest::SetLayer {
                queued_before: 10,
                layer: ShellLayer::Shell,
            })),
        },
        Case {
            name: "shell_surface_set_placement_v2",
            interface: InterfaceId::ShellSurface,
            version: 2,
            object: oid(21),
            message: Message::Request(Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 11,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
                output_id: 2,
            })),
        },
        Case {
            name: "shell_manager_focus_view",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Request(Request::Shell(ShellRequest::FocusView {
                queued_before: 12,
                view_id: 42,
            })),
        },
        Case {
            name: "shell_manager_add_logical_output",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Request(Request::Shell(ShellRequest::AddLogicalOutput {
                queued_before: 13,
                x: 800,
                y: 0,
                width: 640,
                height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            })),
        },
        Case {
            name: "shell_manager_remove_logical_output",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Request(Request::Shell(ShellRequest::RemoveLogicalOutput {
                queued_before: 14,
                output_id: 2,
            })),
        },
        Case {
            name: "shell_manager_view_ready",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Event(Event::Shell(ShellEvent::ViewReady {
                view_id: 1,
                session_id: 2,
            })),
        },
        Case {
            name: "shell_manager_view_unresponsive",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Event(Event::Shell(ShellEvent::ViewUnresponsive {
                view_id: 1,
                session_id: 2,
            })),
        },
        Case {
            name: "shell_manager_view_recovered",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Event(Event::Shell(ShellEvent::ViewRecovered {
                view_id: 1,
                session_id: 2,
            })),
        },
        Case {
            name: "shell_manager_app_dialog_requested",
            interface: InterfaceId::ShellManager,
            version: 2,
            object: oid(20),
            message: Message::Event(Event::Shell(ShellEvent::AppDialogRequested {
                view_id: 5,
                session_id: 2,
                parent_view_id: 1,
                modal: true,
            })),
        },
        // Reserved 7 EmbeddedView (4)
        Case {
            name: "embedded_view_attach_slot",
            interface: InterfaceId::EmbeddedView,
            version: 1,
            object: oid(7),
            message: Message::Request(Request::Reserved(ReservedRequest::EmbeddedViewAttachSlot {
                queued_before: 1,
                slot_token: 99,
                surface: oid(3),
            })),
        },
        Case {
            name: "embedded_view_set_bounds",
            interface: InterfaceId::EmbeddedView,
            version: 1,
            object: oid(7),
            message: Message::Request(Request::Reserved(ReservedRequest::EmbeddedViewSetBounds {
                x: 4,
                y: 8,
                width: 200,
                height: 100,
            })),
        },
        Case {
            name: "embedded_view_destroy",
            interface: InterfaceId::EmbeddedView,
            version: 1,
            object: oid(7),
            message: Message::Request(Request::Reserved(ReservedRequest::EmbeddedViewDestroy)),
        },
        Case {
            name: "embedded_view_slot_revoked",
            interface: InterfaceId::EmbeddedView,
            version: 1,
            object: oid(7),
            message: Message::Event(Event::Reserved(ReservedEvent::EmbeddedViewSlotRevoked {
                slot_token: 99,
            })),
        },
        // Reserved 8 Pointer (6)
        Case {
            name: "pointer_destroy",
            interface: InterfaceId::Pointer,
            version: 1,
            object: oid(8),
            message: Message::Request(Request::Reserved(ReservedRequest::PointerDestroy)),
        },
        Case {
            name: "pointer_enter",
            interface: InterfaceId::Pointer,
            version: 1,
            object: oid(8),
            message: Message::Event(Event::Reserved(ReservedEvent::PointerEnter {
                surface: oid(3),
                epoch: Epoch::new(7),
                serial: 1,
                x_fixed: -256,
                y_fixed: 512,
            })),
        },
        Case {
            name: "pointer_leave",
            interface: InterfaceId::Pointer,
            version: 1,
            object: oid(8),
            message: Message::Event(Event::Reserved(ReservedEvent::PointerLeave {
                surface: oid(3),
                epoch: Epoch::new(7),
                serial: 2,
            })),
        },
        Case {
            name: "pointer_motion",
            interface: InterfaceId::Pointer,
            version: 1,
            object: oid(8),
            message: Message::Event(Event::Reserved(ReservedEvent::PointerMotion {
                time: 1000,
                x_fixed: 1024,
                y_fixed: -768,
            })),
        },
        Case {
            name: "pointer_button",
            interface: InterfaceId::Pointer,
            version: 1,
            object: oid(8),
            message: Message::Event(Event::Reserved(ReservedEvent::PointerButton {
                time: 1001,
                button: 0x110,
                pressed: true,
            })),
        },
        Case {
            name: "pointer_axis",
            interface: InterfaceId::Pointer,
            version: 1,
            object: oid(8),
            message: Message::Event(Event::Reserved(ReservedEvent::PointerAxis {
                time: 1002,
                axis: PointerAxis::Horizontal,
                value_fixed: -128,
            })),
        },
        // Reserved 9 Touch (6)
        Case {
            name: "touch_destroy",
            interface: InterfaceId::Touch,
            version: 1,
            object: oid(9),
            message: Message::Request(Request::Reserved(ReservedRequest::TouchDestroy)),
        },
        Case {
            name: "touch_down",
            interface: InterfaceId::Touch,
            version: 1,
            object: oid(9),
            message: Message::Event(Event::Reserved(ReservedEvent::TouchDown {
                surface: oid(3),
                epoch: Epoch::new(7),
                time: 2000,
                touch_id: 1,
                x_fixed: 320,
                y_fixed: 240,
            })),
        },
        Case {
            name: "touch_up",
            interface: InterfaceId::Touch,
            version: 1,
            object: oid(9),
            message: Message::Event(Event::Reserved(ReservedEvent::TouchUp {
                time: 2010,
                touch_id: 1,
            })),
        },
        Case {
            name: "touch_motion",
            interface: InterfaceId::Touch,
            version: 1,
            object: oid(9),
            message: Message::Event(Event::Reserved(ReservedEvent::TouchMotion {
                time: 2005,
                touch_id: 1,
                x_fixed: 330,
                y_fixed: 250,
            })),
        },
        Case {
            name: "touch_frame",
            interface: InterfaceId::Touch,
            version: 1,
            object: oid(9),
            message: Message::Event(Event::Reserved(ReservedEvent::TouchFrame)),
        },
        Case {
            name: "touch_cancel",
            interface: InterfaceId::Touch,
            version: 1,
            object: oid(9),
            message: Message::Event(Event::Reserved(ReservedEvent::TouchCancel)),
        },
        // Reserved 10 TextInput (7)
        Case {
            name: "text_input_enable",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Request(Request::Reserved(ReservedRequest::TextInputEnable {
                surface: oid(3),
            })),
        },
        Case {
            name: "text_input_disable",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Request(Request::Reserved(ReservedRequest::TextInputDisable)),
        },
        Case {
            name: "text_input_set_surrounding_text",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Request(Request::Reserved(
                ReservedRequest::TextInputSetSurroundingText {
                    text: text256("x^2 + 1"),
                    cursor: 3,
                    anchor: 1,
                },
            )),
        },
        Case {
            name: "text_input_commit_state",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Request(Request::Reserved(ReservedRequest::TextInputCommitState {
                serial: 8,
            })),
        },
        Case {
            name: "text_input_destroy",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Request(Request::Reserved(ReservedRequest::TextInputDestroy)),
        },
        Case {
            name: "text_input_preedit",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Event(Event::Reserved(ReservedEvent::TextInputPreedit {
                text: text256("alpha"),
                cursor_begin: 0,
                cursor_end: 5,
            })),
        },
        Case {
            name: "text_input_commit_string",
            interface: InterfaceId::TextInput,
            version: 1,
            object: oid(10),
            message: Message::Event(Event::Reserved(ReservedEvent::TextInputCommitString {
                text: text256("beta"),
            })),
        },
        // Reserved 11 ImeSession (5)
        Case {
            name: "ime_session_activate",
            interface: InterfaceId::ImeSession,
            version: 1,
            object: oid(11),
            message: Message::Request(Request::Reserved(ReservedRequest::ImeSessionActivate {
                queued_before: 1,
                surface: oid(3),
            })),
        },
        Case {
            name: "ime_session_commit",
            interface: InterfaceId::ImeSession,
            version: 1,
            object: oid(11),
            message: Message::Request(Request::Reserved(ReservedRequest::ImeSessionCommit {
                text: text256("sin(x)"),
            })),
        },
        Case {
            name: "ime_session_preedit",
            interface: InterfaceId::ImeSession,
            version: 1,
            object: oid(11),
            message: Message::Request(Request::Reserved(ReservedRequest::ImeSessionPreedit {
                text: text256("cos"),
                cursor_begin: 0,
                cursor_end: 3,
            })),
        },
        Case {
            name: "ime_session_deactivate",
            interface: InterfaceId::ImeSession,
            version: 1,
            object: oid(11),
            message: Message::Request(Request::Reserved(ReservedRequest::ImeSessionDeactivate)),
        },
        Case {
            name: "ime_session_destroy",
            interface: InterfaceId::ImeSession,
            version: 1,
            object: oid(11),
            message: Message::Request(Request::Reserved(ReservedRequest::ImeSessionDestroy)),
        },
    ]
}

fn raw_frame_words(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    let len = HEADER_LEN + words.len() * 4;
    let mut out = vec![0u8; len];
    out[0..4].copy_from_slice(&object.to_le_bytes());
    out[4..6].copy_from_slice(&opcode.to_le_bytes());
    out[6..8].copy_from_slice(&(len as u16).to_le_bytes());
    for (i, w) in words.iter().enumerate() {
        let off = HEADER_LEN + i * 4;
        out[off..off + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

#[test]
fn all_68_v2_messages_roundtrip_canonically_with_zero_byte_diff() {
    let cases = all_68_v2_cases();
    assert_eq!(cases.len(), 68);

    let table = v2_object_table();
    let mut distinct = BTreeSet::new();
    let mut scratch = vec![0u8; MAX_FRAME_V2];
    let mut reenc = vec![0u8; MAX_FRAME_V2];

    for case in &cases {
        assert_eq!(case.message.interface(), case.interface, "{}", case.name);
        let dir = case.message.direction();
        let key = (
            case.interface.number(),
            case.version,
            dir as u8,
            case.message.opcode(),
        );
        assert!(distinct.insert(key), "duplicate case {}", case.name);

        let len =
            encode_message(case.object, &case.message, &mut scratch).expect("encode must succeed");
        assert!(len >= HEADER_LEN && len.is_multiple_of(4), "{}", case.name);
        let frame = &scratch[..len];

        let vec_frame = encode_message_vec(case.object, &case.message).expect("encode_message_vec");
        assert_eq!(vec_frame.as_slice(), frame, "{}", case.name);

        let (dec_obj, dec_msg) =
            decode_with_interface(frame, case.interface, case.version, dir).expect(case.name);
        assert_eq!(dec_obj, case.object, "{}", case.name);
        assert_eq!(dec_msg, case.message, "{}", case.name);

        if !case.interface.is_reserved() {
            match dir {
                Direction::Request => {
                    let dec = decode_request(frame, &table).expect(case.name);
                    assert_eq!(dec.object, case.object, "{}", case.name);
                    assert_eq!(dec.version, case.version, "{}", case.name);
                    assert_eq!(Message::Request(dec.request), case.message, "{}", case.name);
                }
                Direction::Event => {
                    let dec = decode_event(frame, &table).expect(case.name);
                    assert_eq!(dec.object, case.object, "{}", case.name);
                    assert_eq!(dec.version, case.version, "{}", case.name);
                    assert_eq!(Message::Event(dec.event), case.message, "{}", case.name);
                }
            }
        }

        let relen = encode_message(dec_obj, &dec_msg, &mut reenc).expect("re-encode");
        assert_eq!(&reenc[..relen], frame, "bijection failed for {}", case.name);
    }

    assert_eq!(distinct.len(), 68);
}

#[test]
fn interface_inventory_bounds_and_wire_error_codes_match_spec() {
    assert_eq!(MAX_FRAME, 512);
    assert_eq!(MAX_FRAME_V2, 8_192);
    assert_eq!(MAX_CLIPBOARD_BYTES, 4_096);
    assert_eq!(MAX_CLIPBOARD_TYPES, 8);
    assert_eq!(MAX_CLIPBOARD_TYPE_LEN, 64);
    assert_eq!(MAX_TEXT_INPUT_BYTES, 256);
    assert_eq!(MAX_KEYBOARD_V1_NAMED_KEY, 9);
    assert_eq!(MAX_KEYBOARD_V2_NAMED_KEY, 13);
    assert_eq!(SEAT_CAP_KEYBOARD, 1);
    assert_eq!(SEAT_CAP_POINTER, 2);
    assert_eq!(SEAT_CAP_TOUCH, 4);
    assert_eq!(RESERVED_SKELETON_OBJECT_COUNT, 5);
    assert_eq!(RESERVED_SKELETON_MESSAGE_COUNT, 28);
    assert_eq!(SHELL_EXTENSION_OBJECT_COUNT, 2);
    assert_eq!(SHELL_EXTENSION_MESSAGE_COUNT, 11);
    assert_eq!(SHELL_EXTENSION_V2_MESSAGE_COUNT, 20);

    // Wire error codes remain strictly the 15 baseline codes.
    assert_eq!(CallError::ALL.len(), 6);
    assert_eq!(ViolationReason::ALL.len(), 9);
    assert_eq!(WireErrorCode::ALL.len(), 15);
    let all_codes: Vec<u16> = (0..=u16::MAX)
        .filter_map(|c| WireErrorCode::from_code(c).map(|_| c))
        .collect();
    assert_eq!(
        all_codes,
        vec![1, 2, 3, 4, 5, 6, 64, 65, 66, 67, 68, 69, 70, 71, 72]
    );

    // Interface inventory: 19 total in strictly ascending wire number order.
    assert_eq!(InterfaceId::ALL.len(), 6);
    assert_eq!(InterfaceId::V2_NEW_CORE.len(), 5);
    assert_eq!(InterfaceId::ACTIVE_CORE_V2.len(), 11);
    assert_eq!(InterfaceId::RESERVED_CORE.len(), 6);
    assert_eq!(InterfaceId::SHELL_EXTENSION_ALL.len(), 2);
    assert_eq!(InterfaceId::ALL_DEFINED.len(), 8);
    assert_eq!(InterfaceId::ALL_V0.len(), 19);

    let mut prev = 0u16;
    for iface in InterfaceId::ALL_V0 {
        assert!(iface.number() > prev);
        prev = iface.number();
        assert_eq!(InterfaceId::from_raw(iface.number()), Ok(iface));
        if iface.is_reserved() {
            assert!(iface.is_core());
            assert!(!iface.is_extension());
            assert_eq!(
                InterfaceId::from_active_raw(iface.number()),
                Err(ViolationReason::OutOfRange)
            );
        } else {
            assert_eq!(InterfaceId::from_active_raw(iface.number()), Ok(iface));
        }
    }

    // Reserved Capture (17) has zero defined opcodes in either direction.
    for dir in [Direction::Request, Direction::Event] {
        for op in 0..=15u16 {
            let hdr = raw_frame_words(17, op, &[]);
            assert_eq!(
                decode_with_interface(&hdr, InterfaceId::Capture, 1, dir),
                Err(ViolationReason::UnknownOperation)
            );
        }
    }
}

#[test]
fn all_68_v2_messages_reject_oversized_truncated_and_unknown_opcode() {
    let cases = all_68_v2_cases();
    let mut scratch = vec![0u8; MAX_FRAME_V2 + 16];

    for case in &cases {
        let len = encode_message(case.object, &case.message, &mut scratch).expect(case.name);
        let dir = case.message.direction();
        let valid = scratch[..len].to_vec();

        // 1a. Oversized trailing bytes without updating header length -> TooLong(65).
        let mut trailing_extra = valid.clone();
        trailing_extra.extend_from_slice(&[0u8; 4]);
        assert_eq!(
            decode_with_interface(&trailing_extra, case.interface, case.version, dir),
            Err(ViolationReason::TooLong),
            "{}: extra bytes past header length",
            case.name
        );

        // 1b. Oversized body with header length bumped by 4 -> TooLong(65).
        let mut bumped = valid.clone();
        bumped.extend_from_slice(&[0u8; 4]);
        let bumped_len = (len + 4) as u16;
        bumped[6..8].copy_from_slice(&bumped_len.to_le_bytes());
        assert_eq!(
            decode_with_interface(&bumped, case.interface, case.version, dir),
            Err(ViolationReason::TooLong),
            "{}: trailing body word",
            case.name
        );

        // 1c. Exceeding session-v2 frame bound (8196 B > MAX_FRAME_V2) -> TooLong(65),
        // and for non-Clipboard messages exceeding session-v1 frame bound (516 B > MAX_FRAME) -> TooLong(65).
        let mut over_v2 = vec![0u8; MAX_FRAME_V2 + 4];
        over_v2[0..4].copy_from_slice(&case.object.get().to_le_bytes());
        over_v2[4..6].copy_from_slice(&case.message.opcode().to_le_bytes());
        over_v2[6..8].copy_from_slice(&((MAX_FRAME_V2 + 4) as u16).to_le_bytes());
        assert_eq!(
            decode_with_interface_and_limit(
                &over_v2,
                case.interface,
                case.version,
                dir,
                MAX_FRAME_V2
            ),
            Err(ViolationReason::TooLong),
            "{}: frame exceeding v2 bound {MAX_FRAME_V2}",
            case.name
        );
        if case.interface != InterfaceId::Clipboard {
            let mut over_v1 = vec![0u8; MAX_FRAME + 4];
            over_v1[0..4].copy_from_slice(&case.object.get().to_le_bytes());
            over_v1[4..6].copy_from_slice(&case.message.opcode().to_le_bytes());
            over_v1[6..8].copy_from_slice(&((MAX_FRAME + 4) as u16).to_le_bytes());
            assert_eq!(
                decode_with_interface_and_limit(
                    &over_v1,
                    case.interface,
                    case.version,
                    dir,
                    MAX_FRAME
                ),
                Err(ViolationReason::TooLong),
                "{}: frame exceeding v1 bound {MAX_FRAME}",
                case.name
            );
        }

        // 2a. Truncated buffer (missing trailing byte and short header) -> Truncated(64).
        for cut in [0usize, 4, 7, len - 1] {
            assert_eq!(
                decode_with_interface(&valid[..cut], case.interface, case.version, dir),
                Err(ViolationReason::Truncated),
                "{}: truncated at {cut}",
                case.name
            );
        }

        // 2b. Truncated body with matching header length (when body is non-empty) -> Truncated(64).
        if len > HEADER_LEN {
            let mut short_body = valid[..len - 4].to_vec();
            let short_len = (len - 4) as u16;
            short_body[6..8].copy_from_slice(&short_len.to_le_bytes());
            let err = decode_with_interface(&short_body, case.interface, case.version, dir)
                .expect_err("shortened body must fail");
            assert!(
                matches!(
                    err,
                    ViolationReason::Truncated | ViolationReason::OutOfRange
                ),
                "{}: shortened body returned {err:?}",
                case.name
            );
        }

        // 3. Unknown opcode -> UnknownOperation(67).
        let mut bad_op = valid.clone();
        bad_op[4..6].copy_from_slice(&0x00FFu16.to_le_bytes());
        assert_eq!(
            decode_with_interface(&bad_op, case.interface, case.version, dir),
            Err(ViolationReason::UnknownOperation),
            "{}: unknown opcode",
            case.name
        );

        // 4. Version 0 -> OutOfRange(66); object 0 -> UnknownObject(68).
        assert_eq!(
            decode_with_interface(&valid, case.interface, 0, dir),
            Err(ViolationReason::OutOfRange),
            "{}: version 0",
            case.name
        );
        let mut zero_obj = valid.clone();
        zero_obj[0..4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            decode_with_interface(&zero_obj, case.interface, case.version, dir),
            Err(ViolationReason::UnknownObject),
            "{}: object 0",
            case.name
        );
    }
}

#[test]
fn clipboard_bounds_padding_utf8_and_max_size_frames() {
    // Max-capacity SetSnapshot (8 x 64 B MIME types + 4096 B payload = 4676 B <= 8192 B).
    let mut full_types = ClipboardTypeList::new();
    for i in 0..MAX_CLIPBOARD_TYPES {
        let mut s = format!("application/x-kosmo-type-{i}-");
        while s.len() < MAX_CLIPBOARD_TYPE_LEN {
            s.push('a');
        }
        full_types.push(tag(&s)).unwrap();
    }
    let full_payload = ClipboardPayload::from_slice(&[0x5Au8; MAX_CLIPBOARD_BYTES]).unwrap();
    let set_msg = Message::Request(Request::ClipboardSetSnapshot {
        queued_before: 1,
        focus_surface: oid(3),
        input_serial: 99,
        types: full_types,
        payload: full_payload,
    });
    let mut buf = vec![0u8; MAX_FRAME_V2];
    let len = encode_message(oid(13), &set_msg, &mut buf).unwrap();
    assert_eq!(len, 4_676);
    assert!(len > MAX_FRAME && len <= MAX_FRAME_V2);
    let (_, decoded) =
        decode_with_interface(&buf[..len], InterfaceId::Clipboard, 1, Direction::Request).unwrap();
    assert_eq!(decoded, set_msg);

    // Rejecting that same frame under a 512 B limit returns TooLong(65).
    assert_eq!(
        decode_with_interface_and_limit(
            &buf[..len],
            InterfaceId::Clipboard,
            1,
            Direction::Request,
            MAX_FRAME
        ),
        Err(ViolationReason::TooLong)
    );

    // Max-capacity OfferAvailable (8 x 64 B = 564 B > 512 B, <= 8192 B) and 0-type clear.
    let offer_max = Message::Event(Event::ClipboardOfferAvailable {
        version: 10,
        types: full_types,
    });
    let len = encode_message(oid(13), &offer_max, &mut buf).unwrap();
    assert_eq!(len, 564);
    let (_, dec) =
        decode_with_interface(&buf[..len], InterfaceId::Clipboard, 1, Direction::Event).unwrap();
    assert_eq!(dec, offer_max);

    let offer_empty = Message::Event(Event::ClipboardOfferAvailable {
        version: 11,
        types: ClipboardTypeList::new(),
    });
    let len = encode_message(oid(13), &offer_empty, &mut buf).unwrap();
    assert_eq!(len, 20);
    let (_, dec) =
        decode_with_interface(&buf[..len], InterfaceId::Clipboard, 1, Direction::Event).unwrap();
    assert_eq!(dec, offer_empty);

    // Max-capacity SnapshotData (64 B tag + 4096 B payload = 4184 B).
    let snap_max = Message::Event(Event::ClipboardSnapshotData {
        version: 10,
        type_tag: full_types.as_slice()[0],
        payload: full_payload,
    });
    let len = encode_message(oid(13), &snap_max, &mut buf).unwrap();
    assert_eq!(len, 4_184);
    let (_, dec) =
        decode_with_interface(&buf[..len], InterfaceId::Clipboard, 1, Direction::Event).unwrap();
    assert_eq!(dec, snap_max);

    // SetSnapshot with 0 types -> OutOfRange(66) on both encode and decode.
    assert_eq!(
        encode_request(
            oid(13),
            &Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: oid(3),
                input_serial: 1,
                types: ClipboardTypeList::new(),
                payload: ClipboardPayload::EMPTY,
            },
            &mut buf,
        ),
        Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
    );
    let zero_types = raw_frame_words(13, clipboard_req::SET_SNAPSHOT, &[0, 0, 3, 1, 0, 0, 0]);
    assert_eq!(
        decode_with_interface(&zero_types, InterfaceId::Clipboard, 1, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );

    // SetSnapshot with 9 types -> TooLong(65).
    let nine_types = raw_frame_words(13, clipboard_req::SET_SNAPSHOT, &[0, 0, 3, 1, 0, 9]);
    assert_eq!(
        decode_with_interface(&nine_types, InterfaceId::Clipboard, 1, Direction::Request),
        Err(ViolationReason::TooLong)
    );

    // OfferAvailable with 9 types -> TooLong(65).
    let nine_offer = raw_frame_words(13, clipboard_evt::OFFER_AVAILABLE, &[1, 0, 9]);
    assert_eq!(
        decode_with_interface(&nine_offer, InterfaceId::Clipboard, 1, Direction::Event),
        Err(ViolationReason::TooLong)
    );

    // Type tag > 64 B (65 B) -> TooLong(65); empty type tag -> OutOfRange(66).
    let over_tag_words: Vec<u32> = [1, 0, 1, 65]
        .into_iter()
        .chain(core::iter::repeat_n(0x6161_6161u32, 17))
        .collect();
    let over_tag = raw_frame_words(13, clipboard_evt::OFFER_AVAILABLE, &over_tag_words);
    assert_eq!(
        decode_with_interface(&over_tag, InterfaceId::Clipboard, 1, Direction::Event),
        Err(ViolationReason::TooLong)
    );

    let empty_tag = raw_frame_words(13, clipboard_evt::OFFER_AVAILABLE, &[1, 0, 1, 0]);
    assert_eq!(
        decode_with_interface(&empty_tag, InterfaceId::Clipboard, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );

    // Payload > 4096 B (4097 B) in SnapshotData -> TooLong(65).
    let mut over_payload = vec![1u32, 0, 1, 0x0000_0061, 4_097];
    over_payload.resize(5 + 1025, 0);
    let over_snap = raw_frame_words(13, clipboard_evt::SNAPSHOT_DATA, &over_payload);
    assert_eq!(
        decode_with_interface(&over_snap, InterfaceId::Clipboard, 1, Direction::Event),
        Err(ViolationReason::TooLong)
    );

    // NUL byte, invalid UTF-8, and non-zero padding in Clipboard string/bytes -> OutOfRange(66).
    let read_msg = Request::ClipboardReadSnapshot {
        queued_before: 1,
        focus_surface: oid(3),
        input_serial: 2,
        expected_version: 3,
        wanted_type: tag("text"),
    };
    let mut rbuf = [0u8; MAX_FRAME_V2];
    let rlen = encode_request(oid(13), &read_msg, &mut rbuf).unwrap();
    // Corrupt last byte of "text" to NUL.
    let mut nul = rbuf[..rlen].to_vec();
    nul[rlen - 1] = 0;
    assert_eq!(
        decode_with_interface(&nul, InterfaceId::Clipboard, 1, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    // Corrupt first byte of "text" to invalid UTF-8 0xFF.
    let mut bad_utf8 = rbuf[..rlen].to_vec();
    bad_utf8[rlen - 4] = 0xFF;
    assert_eq!(
        decode_with_interface(&bad_utf8, InterfaceId::Clipboard, 1, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    // Non-zero padding byte on 3-byte string "txt".
    let read_short = Request::ClipboardReadSnapshot {
        queued_before: 1,
        focus_surface: oid(3),
        input_serial: 2,
        expected_version: 3,
        wanted_type: tag("txt"),
    };
    let slen = encode_request(oid(13), &read_short, &mut rbuf).unwrap();
    let mut bad_pad = rbuf[..slen].to_vec();
    bad_pad[slen - 1] = 0x01;
    assert_eq!(
        decode_with_interface(&bad_pad, InterfaceId::Clipboard, 1, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );

    // Non-zero padding byte in SnapshotData payload (1-byte payload -> 3 pad bytes).
    let snap_1 = Event::ClipboardSnapshotData {
        version: 1,
        type_tag: tag("t"),
        payload: ClipboardPayload::from_slice(&[0x42]).unwrap(),
    };
    let snlen = encode_event(oid(13), &snap_1, &mut rbuf).unwrap();
    let mut snap_bad_pad = rbuf[..snlen].to_vec();
    snap_bad_pad[snlen - 1] = 0xAA;
    assert_eq!(
        decode_with_interface(&snap_bad_pad, InterfaceId::Clipboard, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    // Empty wanted_type on ReadSnapshot / empty type_tag on SnapshotData -> OutOfRange(66).
    let empty_read = raw_frame_words(13, clipboard_req::READ_SNAPSHOT, &[0, 0, 3, 1, 0, 1, 0, 0]);
    assert_eq!(
        decode_with_interface(&empty_read, InterfaceId::Clipboard, 1, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    let empty_snap_tag = raw_frame_words(13, clipboard_evt::SNAPSHOT_DATA, &[1, 0, 0, 0]);
    assert_eq!(
        decode_with_interface(&empty_snap_tag, InterfaceId::Clipboard, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );

    // Per-message Clipboard negative matrix: type > 64 B, payload > 4096 B, NUL/UTF-8, and padding.
    // SetSnapshot: type_over_64 -> TooLong, payload_over_4096 -> TooLong, nul/utf8/pad -> OutOfRange.
    let set_type_over_64: Vec<u32> = [0, 0, 3, 1, 0, 1, 65]
        .into_iter()
        .chain(core::iter::repeat_n(0x6161_6161u32, 17))
        .chain([0])
        .collect();
    assert_eq!(
        decode_with_interface(
            &raw_frame_words(13, clipboard_req::SET_SNAPSHOT, &set_type_over_64),
            InterfaceId::Clipboard,
            1,
            Direction::Request,
        ),
        Err(ViolationReason::TooLong)
    );
    let mut set_payload_over_4096 = vec![0u32, 0, 3, 1, 0, 1, 1, 0x0000_0061, 4_097];
    set_payload_over_4096.resize(9 + 1025, 0);
    assert_eq!(
        decode_with_interface(
            &raw_frame_words(13, clipboard_req::SET_SNAPSHOT, &set_payload_over_4096),
            InterfaceId::Clipboard,
            1,
            Direction::Request,
        ),
        Err(ViolationReason::TooLong)
    );
    for bad_set_words in [
        // NUL inside MIME type tag ("a\0")
        vec![0u32, 0, 3, 1, 0, 1, 2, 0x0000_0061, 0],
        // Invalid UTF-8 byte in MIME type tag
        vec![0u32, 0, 3, 1, 0, 1, 1, 0x0000_00FF, 0],
        // Non-zero padding byte in MIME type tag
        vec![0u32, 0, 3, 1, 0, 1, 1, 0x0100_0061, 0],
        // Non-zero padding byte in SetSnapshot payload (1-byte payload, non-zero pad byte)
        vec![0u32, 0, 3, 1, 0, 1, 1, 0x0000_0061, 1, 0x0100_0042],
    ] {
        assert_eq!(
            decode_with_interface(
                &raw_frame_words(13, clipboard_req::SET_SNAPSHOT, &bad_set_words),
                InterfaceId::Clipboard,
                1,
                Direction::Request,
            ),
            Err(ViolationReason::OutOfRange)
        );
    }

    // ReadSnapshot: wanted_type > 64 B -> TooLong.
    let read_type_over_64: Vec<u32> = [0, 0, 3, 1, 0, 1, 0, 65]
        .into_iter()
        .chain(core::iter::repeat_n(0x6161_6161u32, 17))
        .collect();
    assert_eq!(
        decode_with_interface(
            &raw_frame_words(13, clipboard_req::READ_SNAPSHOT, &read_type_over_64),
            InterfaceId::Clipboard,
            1,
            Direction::Request,
        ),
        Err(ViolationReason::TooLong)
    );

    // OfferAvailable: NUL, invalid UTF-8, and non-zero padding in MIME tag -> OutOfRange.
    for bad_offer_words in [
        vec![1u32, 0, 1, 2, 0x0000_0061],
        vec![1u32, 0, 1, 1, 0x0000_00FF],
        vec![1u32, 0, 1, 1, 0x0100_0061],
    ] {
        assert_eq!(
            decode_with_interface(
                &raw_frame_words(13, clipboard_evt::OFFER_AVAILABLE, &bad_offer_words),
                InterfaceId::Clipboard,
                1,
                Direction::Event,
            ),
            Err(ViolationReason::OutOfRange)
        );
    }

    // SnapshotData: type_tag > 64 B -> TooLong; NUL / invalid UTF-8 / non-zero pad -> OutOfRange.
    let snap_type_over_64: Vec<u32> = [1, 0, 65]
        .into_iter()
        .chain(core::iter::repeat_n(0x6161_6161u32, 17))
        .chain([0])
        .collect();
    assert_eq!(
        decode_with_interface(
            &raw_frame_words(13, clipboard_evt::SNAPSHOT_DATA, &snap_type_over_64),
            InterfaceId::Clipboard,
            1,
            Direction::Event,
        ),
        Err(ViolationReason::TooLong)
    );
    for bad_snap_words in [
        vec![1u32, 0, 2, 0x0000_0061, 0],
        vec![1u32, 0, 1, 0x0000_00FF, 0],
        vec![1u32, 0, 1, 0x0100_0061, 0],
    ] {
        assert_eq!(
            decode_with_interface(
                &raw_frame_words(13, clipboard_evt::SNAPSHOT_DATA, &bad_snap_words),
                InterfaceId::Clipboard,
                1,
                Direction::Event,
            ),
            Err(ViolationReason::OutOfRange)
        );
    }
}

#[test]
fn field_level_out_of_range_and_v2_length_mismatch_negatives() {
    let mut buf = [0u8; MAX_FRAME];

    // 1. Session.CreatePopup / CreateDialog zero version -> OutOfRange(66).
    let bad_popup_ver = raw_frame_words(
        1,
        session_req::CREATE_POPUP,
        &[0, 0, 10, 0, 3, 3, 0, 0, 1, 1, 1, 1],
    );
    assert_eq!(
        decode_with_interface(&bad_popup_ver, InterfaceId::Session, 2, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    let bad_dialog_ver = raw_frame_words(1, session_req::CREATE_DIALOG, &[0, 0, 10, 0, 3, 0, 0]);
    assert_eq!(
        decode_with_interface(&bad_dialog_ver, InterfaceId::Session, 2, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    let bad_dialog_bool = raw_frame_words(1, session_req::CREATE_DIALOG, &[0, 0, 10, 2, 3, 0, 2]);
    assert_eq!(
        decode_with_interface(
            &bad_dialog_bool,
            InterfaceId::Session,
            2,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );

    // 2. Session.Lost epoch == 0 -> OutOfRange(66) on encode & decode.
    assert_eq!(
        encode_event(
            ObjectId::SESSION,
            &Event::SessionLost {
                epoch: Epoch::new(0)
            },
            &mut buf
        ),
        Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
    );
    let bad_lost = raw_frame_words(1, session_evt::LOST, &[0, 0]);
    assert_eq!(
        decode_with_interface(&bad_lost, InterfaceId::Session, 2, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );

    // 3. Surface.Commit v2: > 16 damage rects -> TooLong(65); v1 length on v2 -> Truncated(64).
    let mut damage17 = vec![1u32, 0, 2, 17];
    damage17.resize(4 + 17 * 4 + 2, 0);
    let bad_damage = raw_frame_words(3, surface_req::COMMIT, &damage17);
    assert_eq!(
        decode_with_interface(&bad_damage, InterfaceId::Surface, 2, Direction::Request),
        Err(ViolationReason::TooLong)
    );
    let v1_commit_len = encode_request(
        oid(3),
        &Request::SurfaceCommit {
            seq: 1,
            buffer: oid(2),
            damage: DamageRectList::new(),
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        decode_with_interface(
            &buf[..v1_commit_len],
            InterfaceId::Surface,
            2,
            Direction::Request
        ),
        Err(ViolationReason::Truncated)
    );
    let bad_req_frame_ver = raw_frame_words(3, surface_req::REQUEST_FRAME, &[0, 0, 10, 0]);
    assert_eq!(
        decode_with_interface(
            &bad_req_frame_ver,
            InterfaceId::Surface,
            2,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_req_fb_ver = raw_frame_words(3, surface_req::REQUEST_FEEDBACK, &[0, 0, 10, 0, 1, 0]);
    assert_eq!(
        decode_with_interface(&bad_req_fb_ver, InterfaceId::Surface, 2, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );

    // 4. AppView.Configure v1 16 B on v2 -> Truncated(64).
    let v1_cfg_len = encode_event(
        oid(4),
        &Event::AppViewConfigure {
            width: 800,
            height: 480,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        decode_with_interface(
            &buf[..v1_cfg_len],
            InterfaceId::AppView,
            2,
            Direction::Event
        ),
        Err(ViolationReason::Truncated)
    );

    // 5. Seat.Capabilities reserved bits -> OutOfRange(66).
    let bad_caps = raw_frame_words(5, seat_evt::CAPABILITIES, &[0x8]);
    assert_eq!(
        decode_with_interface(&bad_caps, InterfaceId::Seat, 2, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    assert_eq!(
        SeatCapabilities::from_bits_checked(0x8),
        Err(ViolationReason::OutOfRange)
    );

    // 6. Keyboard.Key v2: NamedKey 10..=13 valid, 0 and 14 rejected; v1 64 B on v2 -> Truncated(64).
    for named in [
        NamedKey::UP,
        NamedKey::DOWN,
        NamedKey::PAGE_UP,
        NamedKey::PAGE_DOWN,
    ] {
        let ev = Event::KeyboardKeyV2 {
            surface: oid(3),
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x52),
                meaning: KeyMeaning::Named(named),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(1),
                synthetic: false,
            },
            trace: 7,
        };
        let len = encode_event(oid(6), &ev, &mut buf).unwrap();
        assert_eq!(len, 72);
        let (_, dec) =
            decode_with_interface(&buf[..len], InterfaceId::Keyboard, 2, Direction::Event).unwrap();
        assert_eq!(dec, Message::Event(ev));
    }
    for bad_num in [0u16, 14u16, 99u16] {
        let ev = Event::KeyboardKeyV2 {
            surface: oid(3),
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x52),
                meaning: KeyMeaning::Named(NamedKey::new(bad_num)),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(1),
                synthetic: false,
            },
            trace: 7,
        };
        assert_eq!(
            encode_event(oid(6), &ev, &mut buf),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );
    }
    let bad_kb_v2_14 = raw_frame_words(
        6,
        keyboard_evt::KEY,
        &[3, 1, 0, 1, 0, 7, 4, 2, 14, 0, 0, 0, 1, 0, 7, 0],
    );
    assert_eq!(
        decode_with_interface(&bad_kb_v2_14, InterfaceId::Keyboard, 2, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_kb_v2_syn = raw_frame_words(
        6,
        keyboard_evt::KEY,
        &[3, 1, 0, 1, 0, 7, 4, 2, 10, 0, 0, 1, 1, 0, 7, 0],
    );
    assert_eq!(
        decode_with_interface(&bad_kb_v2_syn, InterfaceId::Keyboard, 2, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_kb_v2_mods = raw_frame_words(
        6,
        keyboard_evt::KEY,
        &[3, 1, 0, 1, 0, 7, 4, 2, 10, 0x4000, 0, 0, 1, 0, 7, 0],
    );
    assert_eq!(
        decode_with_interface(&bad_kb_v2_mods, InterfaceId::Keyboard, 2, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let v1_key_len = encode_event(
        oid(6),
        &Event::KeyboardKey {
            surface: oid(3),
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x04),
                meaning: KeyMeaning::Char('a'),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(1),
                synthetic: false,
            },
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        decode_with_interface(
            &buf[..v1_key_len],
            InterfaceId::Keyboard,
            2,
            Direction::Event
        ),
        Err(ViolationReason::Truncated)
    );

    // 7. Output.Geometry bad transform (>= 4) and zero scale_num/scale_den -> OutOfRange(66).
    let bad_transform = raw_frame_words(14, output_evt::GEOMETRY, &[1, 0, 0, 800, 480, 4, 1, 1]);
    assert_eq!(
        decode_with_interface(&bad_transform, InterfaceId::Output, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    for (sn, sd) in [(0u32, 1u32), (1u32, 0u32)] {
        let bad_scale = raw_frame_words(14, output_evt::GEOMETRY, &[1, 0, 0, 800, 480, 0, sn, sd]);
        assert_eq!(
            decode_with_interface(&bad_scale, InterfaceId::Output, 1, Direction::Event),
            Err(ViolationReason::OutOfRange)
        );
    }

    // 8. Shell v2 field negatives.
    let bad_vis = raw_frame_words(21, shell_surface_req::SET_VISIBLE, &[0, 0, 2]);
    assert_eq!(
        decode_with_interface(&bad_vis, InterfaceId::ShellSurface, 2, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    let bad_layer = raw_frame_words(21, shell_surface_req::SET_LAYER, &[0, 0, 5]);
    assert_eq!(
        decode_with_interface(&bad_layer, InterfaceId::ShellSurface, 2, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );
    let v1_place = raw_frame_words(
        21,
        shell_surface_req::SET_PLACEMENT,
        &[0, 0, 2, 0, 0, 800, 24],
    );
    assert_eq!(
        decode_with_interface(&v1_place, InterfaceId::ShellSurface, 2, Direction::Request),
        Err(ViolationReason::Truncated)
    );
    let bad_focus_view = raw_frame_words(20, shell_manager_req::FOCUS_VIEW, &[0, 0, 0, 0]);
    assert_eq!(
        decode_with_interface(
            &bad_focus_view,
            InterfaceId::ShellManager,
            2,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_add_out_tr = raw_frame_words(
        20,
        shell_manager_req::ADD_LOGICAL_OUTPUT,
        &[0, 0, 0, 0, 800, 480, 4, 1, 1],
    );
    assert_eq!(
        decode_with_interface(
            &bad_add_out_tr,
            InterfaceId::ShellManager,
            2,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_add_out_sc = raw_frame_words(
        20,
        shell_manager_req::ADD_LOGICAL_OUTPUT,
        &[0, 0, 0, 0, 800, 480, 0, 0, 1],
    );
    assert_eq!(
        decode_with_interface(
            &bad_add_out_sc,
            InterfaceId::ShellManager,
            2,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_rm_out = raw_frame_words(20, shell_manager_req::REMOVE_LOGICAL_OUTPUT, &[0, 0, 0]);
    assert_eq!(
        decode_with_interface(
            &bad_rm_out,
            InterfaceId::ShellManager,
            2,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    for op in [
        shell_manager_evt::VIEW_READY,
        shell_manager_evt::VIEW_UNRESPONSIVE,
        shell_manager_evt::VIEW_RECOVERED,
    ] {
        let z1 = raw_frame_words(20, op, &[0, 0, 1, 0]);
        let z2 = raw_frame_words(20, op, &[1, 0, 0, 0]);
        assert_eq!(
            decode_with_interface(&z1, InterfaceId::ShellManager, 2, Direction::Event),
            Err(ViolationReason::OutOfRange)
        );
        assert_eq!(
            decode_with_interface(&z2, InterfaceId::ShellManager, 2, Direction::Event),
            Err(ViolationReason::OutOfRange)
        );
    }
    let bad_dlg_evt_bool = raw_frame_words(
        20,
        shell_manager_evt::APP_DIALOG_REQUESTED,
        &[1, 0, 2, 0, 0, 0, 2],
    );
    assert_eq!(
        decode_with_interface(
            &bad_dlg_evt_bool,
            InterfaceId::ShellManager,
            2,
            Direction::Event
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_dlg_evt_zero = raw_frame_words(
        20,
        shell_manager_evt::APP_DIALOG_REQUESTED,
        &[0, 0, 2, 0, 0, 0, 1],
    );
    assert_eq!(
        decode_with_interface(
            &bad_dlg_evt_zero,
            InterfaceId::ShellManager,
            2,
            Direction::Event
        ),
        Err(ViolationReason::OutOfRange)
    );

    // 9. Reserved 7..=11 skeleton field negatives.
    let bad_emb_tok = raw_frame_words(7, embedded_view_req::ATTACH_SLOT, &[0, 0, 0, 0, 3]);
    assert_eq!(
        decode_with_interface(
            &bad_emb_tok,
            InterfaceId::EmbeddedView,
            1,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_emb_rev = raw_frame_words(7, embedded_view_evt::SLOT_REVOKED, &[0, 0]);
    assert_eq!(
        decode_with_interface(&bad_emb_rev, InterfaceId::EmbeddedView, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ptr_enter = raw_frame_words(8, pointer_evt::ENTER, &[3, 0, 0, 1, 0, 0, 0]);
    assert_eq!(
        decode_with_interface(&bad_ptr_enter, InterfaceId::Pointer, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ptr_leave = raw_frame_words(8, pointer_evt::LEAVE, &[3, 0, 0, 1, 0]);
    assert_eq!(
        decode_with_interface(&bad_ptr_leave, InterfaceId::Pointer, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ptr_btn = raw_frame_words(8, pointer_evt::BUTTON, &[1, 0, 1, 2]);
    assert_eq!(
        decode_with_interface(&bad_ptr_btn, InterfaceId::Pointer, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ptr_axis = raw_frame_words(8, pointer_evt::AXIS, &[1, 0, 2, 0]);
    assert_eq!(
        decode_with_interface(&bad_ptr_axis, InterfaceId::Pointer, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_touch_down = raw_frame_words(9, touch_evt::DOWN, &[3, 0, 0, 1, 0, 1, 0, 0]);
    assert_eq!(
        decode_with_interface(&bad_touch_down, InterfaceId::Touch, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ti_enable = raw_frame_words(10, text_input_req::ENABLE, &[0]);
    assert_eq!(
        decode_with_interface(
            &bad_ti_enable,
            InterfaceId::TextInput,
            1,
            Direction::Request
        ),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ime_act = raw_frame_words(11, ime_session_req::ACTIVATE, &[0, 0, 0]);
    assert_eq!(
        decode_with_interface(&bad_ime_act, InterfaceId::ImeSession, 1, Direction::Request),
        Err(ViolationReason::OutOfRange)
    );

    // 10. TextInput / ImeSession string > 256 B -> TooLong(65), NUL / UTF-8 / pad -> OutOfRange(66).
    let mut over256 = vec![257u32];
    over256.resize(1 + 65, 0x6161_6161);
    let bad_commit_str = raw_frame_words(10, text_input_evt::COMMIT_STRING, &over256);
    assert_eq!(
        decode_with_interface(&bad_commit_str, InterfaceId::TextInput, 1, Direction::Event),
        Err(ViolationReason::TooLong)
    );
    let bad_ime_commit = raw_frame_words(11, ime_session_req::COMMIT, &over256);
    assert_eq!(
        decode_with_interface(
            &bad_ime_commit,
            InterfaceId::ImeSession,
            1,
            Direction::Request
        ),
        Err(ViolationReason::TooLong)
    );
    let bad_ti_nul = raw_frame_words(10, text_input_evt::COMMIT_STRING, &[2, 0x0000_0061]);
    assert_eq!(
        decode_with_interface(&bad_ti_nul, InterfaceId::TextInput, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ti_pad = raw_frame_words(10, text_input_evt::COMMIT_STRING, &[1, 0x0100_0061]);
    assert_eq!(
        decode_with_interface(&bad_ti_pad, InterfaceId::TextInput, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );
    let bad_ti_utf8 = raw_frame_words(10, text_input_evt::COMMIT_STRING, &[1, 0x0000_00FF]);
    assert_eq!(
        decode_with_interface(&bad_ti_utf8, InterfaceId::TextInput, 1, Direction::Event),
        Err(ViolationReason::OutOfRange)
    );

    // Table-driven string negatives across SetSurroundingText, TextInput.Preedit,
    // ImeSession.Preedit (string + 2 trailing u32 words), and ImeSession.Commit (string only).
    let mut over256_plus2 = over256.clone();
    over256_plus2.extend_from_slice(&[0, 0]);
    for (obj, iface, dir, opcode, has_cursor_words) in [
        (
            10u32,
            InterfaceId::TextInput,
            Direction::Request,
            text_input_req::SET_SURROUNDING_TEXT,
            true,
        ),
        (
            10u32,
            InterfaceId::TextInput,
            Direction::Event,
            text_input_evt::PREEDIT,
            true,
        ),
        (
            11u32,
            InterfaceId::ImeSession,
            Direction::Request,
            ime_session_req::PREEDIT,
            true,
        ),
        (
            11u32,
            InterfaceId::ImeSession,
            Direction::Request,
            ime_session_req::COMMIT,
            false,
        ),
    ] {
        let over_words = if has_cursor_words {
            &over256_plus2
        } else {
            &over256
        };
        assert_eq!(
            decode_with_interface(&raw_frame_words(obj, opcode, over_words), iface, 1, dir),
            Err(ViolationReason::TooLong),
            "{iface:?} op {opcode}: string > 256 B"
        );
        for mut bad in [
            vec![2u32, 0x0000_0061], // interior NUL
            vec![1u32, 0x0000_00FF], // invalid UTF-8
            vec![1u32, 0x0100_0061], // non-zero padding byte
        ] {
            if has_cursor_words {
                bad.extend_from_slice(&[0, 0]);
            }
            assert_eq!(
                decode_with_interface(&raw_frame_words(obj, opcode, &bad), iface, 1, dir),
                Err(ViolationReason::OutOfRange),
                "{iface:?} op {opcode}: bad string {bad:?}"
            );
        }
    }

    // 11. Welcome must reject reserved core slots 7..=11 and 17 on both encode and decode.
    for reserved in InterfaceId::RESERVED_CORE {
        let mut ifaces = InterfaceList::new();
        ifaces
            .push(InterfaceOffer::new(reserved, 1).unwrap())
            .unwrap();
        let bad_welcome = Event::Welcome {
            epoch: Epoch::new(1),
            formats: FormatSet::ALL,
            output_width: 800,
            output_height: 480,
            session_version: 2,
            interfaces: ifaces,
        };
        assert_eq!(
            encode_event(ObjectId::SESSION, &bad_welcome, &mut buf),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );

        let raw_welcome = raw_frame_words(
            1,
            session_evt::WELCOME,
            &[
                1,
                0,
                FormatSet::ALL.bits(),
                800,
                480,
                2,
                1,
                u32::from(reserved.number()),
                1,
            ],
        );
        assert_eq!(
            decode_with_interface(&raw_welcome, InterfaceId::Session, 2, Direction::Event),
            Err(ViolationReason::OutOfRange)
        );
    }

    // 12. Validating all v2-only opcodes are rejected on version 1 objects with UnknownOperation(67).
    let v2_only_cases: Vec<(InterfaceId, Direction, u16)> = vec![
        (
            InterfaceId::Session,
            Direction::Request,
            session_req::CREATE_POPUP,
        ),
        (
            InterfaceId::Session,
            Direction::Request,
            session_req::CREATE_DIALOG,
        ),
        (InterfaceId::Session, Direction::Event, session_evt::LOST),
        (
            InterfaceId::Surface,
            Direction::Request,
            surface_req::REQUEST_FRAME,
        ),
        (
            InterfaceId::Surface,
            Direction::Request,
            surface_req::REQUEST_FEEDBACK,
        ),
        (
            InterfaceId::AppView,
            Direction::Request,
            app_view_req::ACK_CONFIGURE,
        ),
        (InterfaceId::Seat, Direction::Event, seat_evt::CAPABILITIES),
        (
            InterfaceId::ShellSurface,
            Direction::Request,
            shell_surface_req::SET_VISIBLE,
        ),
        (
            InterfaceId::ShellSurface,
            Direction::Request,
            shell_surface_req::SET_LAYER,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Request,
            shell_manager_req::FOCUS_VIEW,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Request,
            shell_manager_req::ADD_LOGICAL_OUTPUT,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Request,
            shell_manager_req::REMOVE_LOGICAL_OUTPUT,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Event,
            shell_manager_evt::VIEW_READY,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Event,
            shell_manager_evt::VIEW_UNRESPONSIVE,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Event,
            shell_manager_evt::VIEW_RECOVERED,
        ),
        (
            InterfaceId::ShellManager,
            Direction::Event,
            shell_manager_evt::APP_DIALOG_REQUESTED,
        ),
    ];
    for (iface, dir, op) in v2_only_cases {
        let hdr = raw_frame_words(u32::from(iface.number()), op, &[]);
        assert_eq!(
            decode_with_interface(&hdr, iface, 1, dir),
            Err(ViolationReason::UnknownOperation),
            "{iface:?} op {op} must be UnknownOperation on v1"
        );
    }

    // Also verify FrameHeader::parse_with_limit, WireWriter::new_frame_with_limit,
    // OutputTransform, BoundedStr, ClipboardTypeList, and reserved encoder checks directly.
    let mut hdr_buf = [0u8; 12];
    FrameHeader {
        object: 1,
        opcode: 0,
        length: 12,
    }
    .write(&mut hdr_buf)
    .unwrap();
    assert!(FrameHeader::parse_with_limit(&hdr_buf, 12).is_ok());
    assert_eq!(
        FrameHeader::parse_with_limit(&hdr_buf, 8),
        Err(ViolationReason::TooLong)
    );
    assert_eq!(
        FrameHeader::parse_with_limit(&hdr_buf, MAX_FRAME_V2 + 4),
        Err(ViolationReason::TooLong)
    );
    let mut unaligned_buf = [0u8; 10];
    FrameHeader {
        object: 1,
        opcode: 0,
        length: 10,
    }
    .write(&mut unaligned_buf)
    .unwrap();
    assert_eq!(
        FrameHeader::parse_with_limit(&unaligned_buf, MAX_FRAME),
        Err(ViolationReason::OutOfRange)
    );

    let mut wbuf = [0u8; 64];
    assert_eq!(
        WireWriter::new_frame_with_limit(&mut wbuf, HEADER_LEN - 4).unwrap_err(),
        EncodeError::TooLong
    );
    assert_eq!(
        WireWriter::new_frame_with_limit(&mut wbuf, MAX_FRAME_V2 + 4).unwrap_err(),
        EncodeError::TooLong
    );
    let mut small_writer = WireWriter::new_frame_with_limit(&mut wbuf, 12).unwrap();
    small_writer.write_u32(1).unwrap();
    assert_eq!(small_writer.write_u32(2), Err(EncodeError::TooLong));

    for (code, expected) in [
        (0u8, OutputTransform::Normal),
        (1, OutputTransform::Rotate90),
        (2, OutputTransform::Rotate180),
        (3, OutputTransform::Rotate270),
    ] {
        assert_eq!(OutputTransform::from_wire(code), Ok(expected));
        assert_eq!(expected.to_wire(), code);
    }
    assert_eq!(
        OutputTransform::from_wire(4),
        Err(ViolationReason::OutOfRange)
    );

    assert_eq!(
        ClipboardTypeTag::from_str_checked("a\0b"),
        Err(ViolationReason::OutOfRange)
    );
    assert_eq!(
        ClipboardTypeTag::from_utf8_bytes(&[0xFF]),
        Err(ViolationReason::OutOfRange)
    );
    assert_eq!(
        ClipboardTypeTag::from_str_checked(&"x".repeat(MAX_CLIPBOARD_TYPE_LEN + 1)),
        Err(ViolationReason::TooLong)
    );
    let mut empty_push_list = ClipboardTypeList::new();
    assert_eq!(
        empty_push_list.push(ClipboardTypeTag::EMPTY),
        Err(ViolationReason::OutOfRange)
    );

    // Reserved encode zero-field rejection.
    assert_eq!(
        encode_request(
            oid(7),
            &Request::Reserved(ReservedRequest::EmbeddedViewAttachSlot {
                queued_before: 0,
                slot_token: 0,
                surface: oid(3),
            }),
            &mut buf,
        ),
        Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
    );
    assert_eq!(
        encode_event(
            oid(8),
            &Event::Reserved(ReservedEvent::PointerEnter {
                surface: oid(3),
                epoch: Epoch::new(0),
                serial: 1,
                x_fixed: 0,
                y_fixed: 0,
            }),
            &mut buf,
        ),
        Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
    );

    // decode_event on Session v1 table must enforce MAX_FRAME (512 B) before opcode dispatch.
    let v1_table = ObjectTable::with_session(1).unwrap();
    let mut over_516_evt = vec![0u8; MAX_FRAME + 4];
    over_516_evt[0..4].copy_from_slice(&1u32.to_le_bytes());
    over_516_evt[4..6].copy_from_slice(&99u16.to_le_bytes());
    over_516_evt[6..8].copy_from_slice(&((MAX_FRAME + 4) as u16).to_le_bytes());
    assert_eq!(
        decode_event(&over_516_evt, &v1_table),
        Err(ViolationReason::TooLong)
    );

    // Table-path checks on Session v2 ObjectTable:
    // (a) Non-Clipboard object (Surface v2) with 516 B frame passes the v2 header cap and fails
    //     at body/opcode validation (TooLong for trailing body words on Destroy, UnknownOperation on 0x00FF).
    let mut v2_table = ObjectTable::with_session(2).unwrap();
    v2_table
        .insert_client(oid(3), InterfaceId::Surface, 2)
        .unwrap();
    assert_eq!(v2_table.max_frame_size(), MAX_FRAME_V2);

    let mut surf_516_destroy = vec![0u8; MAX_FRAME + 4];
    surf_516_destroy[0..4].copy_from_slice(&3u32.to_le_bytes());
    surf_516_destroy[4..6].copy_from_slice(&surface_req::DESTROY.to_le_bytes());
    surf_516_destroy[6..8].copy_from_slice(&((MAX_FRAME + 4) as u16).to_le_bytes());
    assert_eq!(
        decode_request(&surf_516_destroy, &v2_table),
        Err(ViolationReason::TooLong)
    );
    let mut surf_516_unknown = surf_516_destroy;
    surf_516_unknown[4..6].copy_from_slice(&0x00FFu16.to_le_bytes());
    assert_eq!(
        decode_request(&surf_516_unknown, &v2_table),
        Err(ViolationReason::UnknownOperation)
    );

    // (b) Session v2 ObjectTable accepts 8192 B headers (reaches UnknownOperation) and rejects
    //     8196 B frames before opcode dispatch as TooLong(65).
    let mut exact_8192 = vec![0u8; MAX_FRAME_V2];
    exact_8192[0..4].copy_from_slice(&1u32.to_le_bytes());
    exact_8192[4..6].copy_from_slice(&0x00FFu16.to_le_bytes());
    exact_8192[6..8].copy_from_slice(&(MAX_FRAME_V2 as u16).to_le_bytes());
    assert!(FrameHeader::parse_with_limit(&exact_8192, v2_table.max_frame_size()).is_ok());
    assert_eq!(
        decode_request(&exact_8192, &v2_table),
        Err(ViolationReason::UnknownOperation)
    );
    assert_eq!(
        decode_event(&exact_8192, &v2_table),
        Err(ViolationReason::UnknownOperation)
    );

    let mut over_8196 = vec![0u8; MAX_FRAME_V2 + 4];
    over_8196[0..4].copy_from_slice(&1u32.to_le_bytes());
    over_8196[4..6].copy_from_slice(&0x00FFu16.to_le_bytes());
    over_8196[6..8].copy_from_slice(&((MAX_FRAME_V2 + 4) as u16).to_le_bytes());
    assert_eq!(
        FrameHeader::parse_with_limit(&over_8196, v2_table.max_frame_size()),
        Err(ViolationReason::TooLong)
    );
    assert_eq!(
        decode_request(&over_8196, &v2_table),
        Err(ViolationReason::TooLong)
    );
    assert_eq!(
        decode_event(&over_8196, &v2_table),
        Err(ViolationReason::TooLong)
    );
}
