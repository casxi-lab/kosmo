//! Pixel golden suite for `kosmo-server` trusted presentation.
//!
//! Each scene renders a deterministic `320x96` `Rgba8Premul` scanout frame
//! through the full `ServerLoop` pipeline and matches its committed `.px`
//! golden byte for byte, with zero tolerance. `cargo xtask golden` runs the
//! ignored writers and updates `tests/golden/MANIFEST`.

pub mod support;

use support::Checked;
use support::golden::{self, matches_golden};

#[test]
fn app_forged_reserved_clipped_matches_golden() -> Checked {
    matches_golden("tp-app-forged-reserved-clipped")
}

#[test]
fn policy_unknown_fail_closed_matches_golden() -> Checked {
    matches_golden("tp-policy-unknown-fail-closed")
}

#[test]
fn policy_restricted_shortcode_matches_golden() -> Checked {
    matches_golden("tp-policy-restricted-shortcode")
}

#[test]
fn shell_unresponsive_degraded_matches_golden() -> Checked {
    matches_golden("tp-shell-unresponsive-degraded")
}

#[test]
fn check_key_foreground_reveal_matches_golden() -> Checked {
    matches_golden("tp-check-key-foreground-reveal")
}

#[test]
fn capture_active_and_masked_matches_golden() -> Checked {
    matches_golden("tp-capture-active-and-masked")
}

#[test]
fn alpha_popup_over_app_matches_golden() -> Checked {
    matches_golden("server-alpha-popup-over-app")
}

#[test]
fn alpha_dialog_and_shell_overlay_matches_golden() -> Checked {
    matches_golden("server-alpha-dialog-and-shell-overlay")
}

#[test]
fn alpha_shell_overlay_clipped_below_trusted_matches_golden() -> Checked {
    matches_golden("server-alpha-shell-overlay-clipped-below-trusted")
}

#[test]
fn the_helper_fails_without_a_named_scene() {
    let name = String::from("nowhere");
    assert_eq!(
        matches_golden(&name),
        Err("no scene is named nowhere".to_string())
    );
}

#[test]
#[ignore = "writes the goldens; cargo xtask golden runs it and then writes MANIFEST"]
fn write_goldens() -> Checked {
    golden::write(golden::GOLDENS)
}

#[test]
#[ignore = "draws the goldens again into the build directory; cargo xtask golden --verify runs it"]
fn redraw_goldens() -> Checked {
    golden::write(golden::REDRAWN)
}
