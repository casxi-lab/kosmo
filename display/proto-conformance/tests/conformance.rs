//! Self-tests running all 36 conformance requirements (`1..=18` baseline v1,
//! `19..=30` compatible v2 and shell-extension v2, and `31..=36` reconnect and
//! epoch rules) against `LoopbackServer` and `LoopbackClient`.

use std::collections::BTreeSet;

use kosmo_proto::InterfaceId;
use kosmo_proto_conformance::{
    BASE_REQUIREMENT_COUNT, LoopbackClient, LoopbackServer, REQUIREMENT_COUNT, REQUIREMENTS,
    run_client_conformance, run_full_client_conformance, run_full_server_conformance,
    run_server_conformance, run_v2_client_conformance, run_v2_server_conformance,
};

#[test]
fn requirements_inventory_matches_v0_objects() {
    assert_eq!(REQUIREMENTS.len(), REQUIREMENT_COUNT);
    assert_eq!(BASE_REQUIREMENT_COUNT, 18);
    assert_eq!(REQUIREMENT_COUNT, 36);

    let numbers: Vec<u8> = REQUIREMENTS.iter().map(|r| r.number).collect();
    let expected: Vec<u8> = (1..=36).collect();
    assert_eq!(numbers, expected);

    let count_for = |iface: InterfaceId| REQUIREMENTS.iter().filter(|r| r.object == iface).count();
    assert_eq!(count_for(InterfaceId::Session), 11);
    assert_eq!(count_for(InterfaceId::Buffer), 3);
    assert_eq!(count_for(InterfaceId::Surface), 4);
    assert_eq!(count_for(InterfaceId::AppView), 3);
    assert_eq!(count_for(InterfaceId::Seat), 3);
    assert_eq!(count_for(InterfaceId::Keyboard), 5);
    assert_eq!(count_for(InterfaceId::Popup), 1);
    assert_eq!(count_for(InterfaceId::Clipboard), 1);
    assert_eq!(count_for(InterfaceId::Output), 1);
    assert_eq!(count_for(InterfaceId::FrameCredit), 1);
    assert_eq!(count_for(InterfaceId::PresentationFeedback), 1);
    assert_eq!(count_for(InterfaceId::ShellManager), 2);
}

#[test]
fn server_conformance_passes_all_17_baseline_requirements() {
    let report = run_server_conformance::<LoopbackServer>();
    assert_eq!(report.len(), 17);
    assert!(
        report.all_passed(),
        "baseline server conformance failures: {:?}",
        report
            .reports
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(ToString::to_string))
            .collect::<Vec<_>>()
    );
}

#[test]
fn client_conformance_passes_all_13_baseline_requirements() {
    let report = run_client_conformance::<LoopbackServer, LoopbackClient>();
    assert_eq!(report.len(), 13);
    assert!(
        report.all_passed(),
        "baseline client conformance failures: {:?}",
        report
            .reports
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(ToString::to_string))
            .collect::<Vec<_>>()
    );
}

#[test]
fn v2_server_conformance_passes_all_18_v2_and_reconnect_requirements() {
    let report = run_v2_server_conformance::<LoopbackServer>();
    assert_eq!(report.len(), 18);
    assert!(
        report.all_passed(),
        "v2 server conformance failures: {:?}",
        report
            .reports
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(ToString::to_string))
            .collect::<Vec<_>>()
    );
}

#[test]
fn v2_client_conformance_passes_all_16_v2_and_reconnect_requirements() {
    let report = run_v2_client_conformance::<LoopbackServer, LoopbackClient>();
    assert_eq!(report.len(), 16);
    assert!(
        report.all_passed(),
        "v2 client conformance failures: {:?}",
        report
            .reports
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(ToString::to_string))
            .collect::<Vec<_>>()
    );
}

#[test]
fn full_server_and_client_suites_cover_all_36_requirements() {
    let server = run_full_server_conformance::<LoopbackServer>();
    let client = run_full_client_conformance::<LoopbackServer, LoopbackClient>();
    assert_eq!(server.len(), 35);
    assert_eq!(client.len(), 29);

    let mut covered = BTreeSet::new();
    for r in server.reports.iter().chain(client.reports.iter()) {
        assert!(
            r.outcome.is_ok(),
            "requirement {} failed: {:?}",
            r.number,
            r.outcome
        );
        covered.insert(r.number);
    }
    let expected: BTreeSet<u8> = (1..=36).collect();
    assert_eq!(covered, expected);
}
