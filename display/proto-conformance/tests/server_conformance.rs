//! Protocol conformance suite executed against `kosmo_server::ConformanceServer`
//! (wrapping `ServerCore<NoopPolicy>` with real `Surfaces`, `ViewTree`, `Focus`,
//! and `PrivateCopies`).

use std::collections::BTreeSet;

use kosmo_proto::{DamageRectList, ObjectId, ServerConfig, SessionRole};
use kosmo_proto_conformance::{
    LoopbackClient, ServerConformance, ServerStep, run_client_conformance, run_server_conformance,
};
use kosmo_server::ConformanceServer;
use kosmo_types::KeyEvent;

struct ConformanceServerAdapter(ConformanceServer);

impl ServerConformance for ConformanceServerAdapter {
    #[allow(
        clippy::expect_used,
        reason = "test adapter initializing ConformanceServer for conformance suite"
    )]
    fn new_session(config: ServerConfig, role: SessionRole) -> Self {
        Self(
            ConformanceServer::try_new_session(config, role)
                .expect("ConformanceServer session initialization"),
        )
    }

    fn send_request(
        &mut self,
        frame: &[u8],
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ServerStep {
        let step = self
            .0
            .send_request(frame, attached_memory_objects, attached_memory_bytes);
        ServerStep {
            reply: step.reply,
            closed: step.closed,
        }
    }

    fn pop_event(&mut self) -> Option<Vec<u8>> {
        self.0.pop_event()
    }

    fn queued_events(&self) -> usize {
        self.0.queued_events()
    }

    fn send_ping(&mut self) -> bool {
        self.0.send_ping()
    }

    fn latch_and_complete(&mut self, surface: ObjectId) -> bool {
        self.0.latch_and_complete(surface)
    }

    fn latch_with_fault(&mut self, surface: ObjectId) -> bool {
        self.0.latch_with_fault(surface)
    }

    fn pending_surface_damage(&self, surface: ObjectId) -> Option<DamageRectList> {
        self.0.pending_surface_damage(surface)
    }

    fn set_focus(&mut self, view: Option<ObjectId>) {
        self.0.set_focus(view);
    }

    fn send_key(&mut self, key: KeyEvent) {
        self.0.send_key(key);
    }

    fn configure_view(&mut self, view: ObjectId, width: u32, height: u32) -> bool {
        self.0.configure_view(view, width, height)
    }

    fn close(&mut self) {
        self.0.close();
    }

    fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    fn live_child_objects(&self) -> usize {
        self.0.live_child_objects()
    }

    fn pending_release_obligations(&self) -> usize {
        self.0.pending_release_obligations()
    }

    fn is_buffer_writable(&self, buffer: ObjectId) -> bool {
        self.0.is_buffer_writable(buffer)
    }

    fn queued_request_count(&self) -> u64 {
        self.0.queued_request_count()
    }

    fn used_view_count(&self) -> u32 {
        self.0.used_view_count()
    }

    fn used_buffer_count(&self) -> u32 {
        self.0.used_buffer_count()
    }

    fn used_buffer_bytes(&self) -> u64 {
        self.0.used_buffer_bytes()
    }
}

#[test]
fn kosmo_server_passes_all_17_server_conformance_requirements() {
    let report = run_server_conformance::<ConformanceServerAdapter>();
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
fn kosmo_server_passes_all_13_client_conformance_requirements_with_loopback_client() {
    let report = run_client_conformance::<ConformanceServerAdapter, LoopbackClient>();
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
fn kosmo_server_and_client_suites_cover_all_18_requirements() {
    let server = run_server_conformance::<ConformanceServerAdapter>();
    let client = run_client_conformance::<ConformanceServerAdapter, LoopbackClient>();

    let mut covered = BTreeSet::new();
    for r in server.reports.iter().chain(client.reports.iter()) {
        assert!(r.outcome.is_ok(), "requirement {} failed", r.number);
        covered.insert(r.number);
    }
    let expected: BTreeSet<u8> = (1..=18).collect();
    assert_eq!(covered, expected);
}
