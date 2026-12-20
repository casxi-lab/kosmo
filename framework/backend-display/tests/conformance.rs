//! The conformance suite of the platform interface on [`DisplayBackend`]
//! paired with an in-process protocol peer over [`ChannelTransport`]: each
//! requirement (`1..=26`) holds, and each defective wrapper fails its target
//! requirement alone.

#![cfg(feature = "test-hooks")]

mod support;

use kosmo_testkit::conformance::{self, BASE_REQUIREMENTS, BackendSupport};
use support::{Defective, display_backend};

/// Capabilities implemented by [`DisplayBackend`].
const DISPLAY_SUPPORT: BackendSupport = BackendSupport {
    overlay_role: true,
    request_frame: true,
    clipboard: true,
};

/// Requirements supported by [`DisplayBackend`]: all 26 platform conformance
/// requirements (`1..=26`), covering base requirements (`1..=16`), frame
/// pacing (`17`), presentation feedback (`18`), clipboard sealing and
/// negotiation (`19`), clipboard bounds and focus gating (`20`), auxiliary
/// surface roles (`21`), `SurfaceClosed` delivery/cleanup (`22`),
/// multi-surface stamp preservation (`23`), `SurfaceLost` rebuild/epoch
/// preservation (`24`), dynamic capability updates (`25`), and extended
/// fault ports (`26`).
const DISPLAY_REQUIREMENTS: &[usize] = &[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
];

macro_rules! holds {
    ($($name:ident = $n:literal,)*) => {
        $(
            #[test]
            fn $name() {
                if let Err(failure) =
                    conformance::check_with_support($n, DISPLAY_SUPPORT, display_backend)
                {
                    panic!("{failure}");
                }
            }
        )*
        #[test]
        fn every_display_requirement_has_a_test() {
            assert_eq!(BASE_REQUIREMENTS, 16);
            assert_eq!(vec![$($n),*], DISPLAY_REQUIREMENTS);
        }
    };
}

macro_rules! fails_alone {
    ($($name:ident = $n:literal,)*) => {
        $(
            #[test]
            fn $name() {
                let report = conformance::run_subset_with_support(
                    DISPLAY_REQUIREMENTS,
                    DISPLAY_SUPPORT,
                    |setup| Defective::new(display_backend(setup), $n),
                );
                assert_eq!(report.failing(), [$n], "\n{report}");
            }
        )*
        #[test]
        fn every_display_requirement_has_a_defect() {
            assert_eq!(vec![$($n),*], DISPLAY_REQUIREMENTS);
        }
    };
}

#[test]
fn full_conformance_run_passes() {
    let report = conformance::run_subset_with_support(
        DISPLAY_REQUIREMENTS,
        DISPLAY_SUPPORT,
        display_backend,
    );
    assert!(report.failing().is_empty(), "\n{report}");
}

holds! {
    requirement_01_injected_events_come_back_in_order = 1,
    requirement_02_a_wait_ends_at_its_deadline_or_is_idle = 2,
    requirement_03_a_wait_returns_at_most_the_bound_of_events = 3,
    requirement_04_the_clock_reads_what_the_driver_advanced = 4,
    requirement_05_destroyed_surfaces_are_stale = 5,
    requirement_06_at_most_the_bound_of_surfaces = 6,
    requirement_07_two_surfaces_stay_apart = 7,
    requirement_08_a_buffer_reads_back_as_presented = 8,
    requirement_09_a_presented_buffer_is_busy_until_released = 9,
    requirement_10_at_most_the_bound_of_rectangles = 10,
    requirement_11_other_formats_are_unsupported = 11,
    requirement_12_resources_come_from_the_table = 12,
    requirement_13_tree_updates_apply_in_order = 13,
    requirement_14_at_most_the_bound_of_nodes = 14,
    requirement_15_at_most_the_bound_of_injected_events = 15,
    requirement_16_an_injected_disconnection_ends_the_wait = 16,
    requirement_17_frame_request_validates_coalesces_and_is_monotonic = 17,
    requirement_18_presentation_feedback_assigns_monotonic_seq_and_delivers_outcomes = 18,
    requirement_19_clipboard_seals_snapshot_and_negotiates_types = 19,
    requirement_20_clipboard_enforces_bounds_and_focus_gating = 20,
    requirement_21_surface_roles_validate_parent_anchor_and_bound = 21,
    requirement_22_surface_closed_delivers_and_drops_backend_queued_on_destroy = 22,
    requirement_23_multi_surface_stamp_preservation = 23,
    requirement_24_surface_lost_rebuild_and_epoch_preservation = 24,
    requirement_25_caps_changed_updates_caps_and_surface_validation = 25,
    requirement_26_extended_fault_ports_fail_once_and_recover = 26,
}

fails_alone! {
    defect_01_reversed_events = 1,
    defect_02_idle_at_the_deadline = 2,
    defect_03_one_event_over_the_bound = 3,
    defect_04_waits_advance_the_clock = 4,
    defect_05_presents_on_a_destroyed_surface = 5,
    defect_06_a_surface_over_the_bound = 6,
    defect_07_one_read_back_for_all_surfaces = 7,
    defect_08_reads_back_the_previous_presentation = 8,
    defect_09_hands_out_a_busy_buffer = 9,
    defect_10_accepts_a_rectangle_over_the_bound = 10,
    defect_11_accepts_an_unsupported_format = 11,
    defect_12_a_missing_resource_is_empty = 12,
    defect_13_keeps_only_the_last_update = 13,
    defect_14_changes_the_tree_over_the_bound = 14,
    defect_15_queues_injected_events_over_the_bound = 15,
    defect_16_drops_an_injected_disconnection = 16,
    defect_17_duplicates_coalesced_frame_requests = 17,
    defect_18_repeats_presentation_commit_seq = 18,
    defect_19_matches_clipboard_type_case_insensitively = 19,
    defect_20_truncates_oversized_clipboard_snapshot = 20,
    defect_21_accepts_overflow_popup_anchor = 21,
    defect_22_drops_surface_closed = 22,
    defect_23_rewrites_multi_surface_stamp = 23,
    defect_24_drops_surface_lost_or_rewrites_epoch = 24,
    defect_25_caps_changed_does_not_update_caps = 25,
    defect_26_ignores_new_fault_ports = 26,
}
