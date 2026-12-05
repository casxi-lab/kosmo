//! Self-tests running all 18 conformance requirements against `LoopbackServer` and `LoopbackClient`.

use std::collections::BTreeSet;

use kosmo_proto::InterfaceId;
use kosmo_proto_conformance::{
    LoopbackClient, LoopbackServer, REQUIREMENT_COUNT, REQUIREMENTS, run_client_conformance,
    run_server_conformance,
};

#[test]
fn requirements_inventory_matches_six_core_objects() {
    assert_eq!(REQUIREMENTS.len(), REQUIREMENT_COUNT);
    assert_eq!(REQUIREMENT_COUNT, 18);

    let numbers: Vec<u8> = REQUIREMENTS.iter().map(|r| r.number).collect();
    let expected: Vec<u8> = (1..=18).collect();
    assert_eq!(numbers, expected);

    let count_for = |iface: InterfaceId| REQUIREMENTS.iter().filter(|r| r.object == iface).count();
    assert_eq!(count_for(InterfaceId::Session), 5);
    assert_eq!(count_for(InterfaceId::Buffer), 3);
    assert_eq!(count_for(InterfaceId::Surface), 3);
    assert_eq!(count_for(InterfaceId::AppView), 2);
    assert_eq!(count_for(InterfaceId::Seat), 2);
    assert_eq!(count_for(InterfaceId::Keyboard), 3);
}

#[test]
fn server_conformance_passes_all_17_server_requirements() {
    let report = run_server_conformance::<LoopbackServer>();
    assert_eq!(report.len(), 17);
    assert!(
        report.all_passed(),
        "server conformance failures: {:?}",
        report
            .reports
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(ToString::to_string))
            .collect::<Vec<_>>()
    );
}

#[test]
fn client_conformance_passes_all_13_client_requirements() {
    let report = run_client_conformance::<LoopbackServer, LoopbackClient>();
    assert_eq!(report.len(), 13);
    assert!(
        report.all_passed(),
        "client conformance failures: {:?}",
        report
            .reports
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(ToString::to_string))
            .collect::<Vec<_>>()
    );
}

#[test]
fn server_and_client_suites_together_cover_all_18_requirements() {
    let server = run_server_conformance::<LoopbackServer>();
    let client = run_client_conformance::<LoopbackServer, LoopbackClient>();

    let mut covered = BTreeSet::new();
    for r in server.reports.iter().chain(client.reports.iter()) {
        assert!(r.outcome.is_ok(), "requirement {} failed", r.number);
        covered.insert(r.number);
    }
    let expected: BTreeSet<u8> = (1..=18).collect();
    assert_eq!(covered, expected);
}
