//! Call probes for the `display/` workspace: a test of call relations checks
//! that what it runs reaches a fixed list of display-stack entries, without
//! coverage tools or dependencies outside `display/`.
//!
//! `kosmo-compositor` hosts the process-wide probe record behind its optional
//! `call-probes` feature (off by default), and also compiles it into its own
//! unit tests, which test the record without the feature. `kosmo-server`
//! re-exports both this module and [`crate::probe!`] behind its own
//! `call-probes` feature so `kosmo-server-headless` can record and query
//! entries without adding a new internal dependency edge.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

/// The entries recorded in this process.
static RECORDED: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

/// Records a call of `entry`, as [`crate::probe!`] does.
pub fn record(entry: &'static str) {
    RECORDED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(entry);
}

/// The entries recorded so far in this process, in lexicographical order.
pub fn recorded() -> Vec<&'static str> {
    RECORDED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_entries_are_deduplicated_and_sorted() {
        crate::probe!("kosmo-compositor::probe_test_b");
        record("kosmo-compositor::probe_test_a");
        crate::probe!("kosmo-compositor::probe_test_b");
        let entries = recorded();
        let pos_a = entries
            .iter()
            .position(|entry| *entry == "kosmo-compositor::probe_test_a");
        let pos_b = entries
            .iter()
            .position(|entry| *entry == "kosmo-compositor::probe_test_b");
        assert!(pos_a.is_some());
        assert!(pos_b.is_some());
        assert!(pos_a < pos_b);
        assert_eq!(
            entries
                .iter()
                .filter(|entry| **entry == "kosmo-compositor::probe_test_b")
                .count(),
            1
        );
    }
}
