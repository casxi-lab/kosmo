//! Host event normalization above [`HostWindow`](crate::HostWindow).
//!
//! Tracks pressed physical keys (bounded by [`MAX_PRESSED`]), drops host OS
//! key repeats, duplicate presses, and stray releases, stamps emitted
//! [`InputRecord`] packets with the backend clock, and translates window focus
//! loss into [`RecordBody::Dropped`] + [`RecordBody::PacketEnd`] so the display
//! server synthesizes releases for any keys held across focus loss.

use std::collections::BTreeSet;

use kosmo_server::MAX_PRESSED;
use kosmo_types::{HidUsage, InputRecord, KeyState, MonoTime, RecordBody};

use crate::window::HostEvent;

/// Outcome of normalizing one [`HostEvent`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NormalizeOutcome {
    /// Number of [`InputRecord`] entries appended to the output buffer.
    pub emitted: usize,
    /// `true` when the event was [`HostEvent::CloseRequested`].
    pub close_requested: bool,
}

/// Stateful normalizer converting [`HostEvent`] streams into framed
/// [`InputRecord`] packets.
#[derive(Clone, Debug, Default)]
pub struct HostInputNormalizer {
    pressed: BTreeSet<HidUsage>,
}

impl HostInputNormalizer {
    /// Creates a new [`HostInputNormalizer`] with no pressed keys.
    pub fn new() -> Self {
        Self {
            pressed: BTreeSet::new(),
        }
    }

    /// Currently tracked pressed key usages (always `<= MAX_PRESSED`).
    pub const fn pressed(&self) -> &BTreeSet<HidUsage> {
        &self.pressed
    }

    /// Appends currently tracked pressed key usages (at most [`MAX_PRESSED`]) to `out`.
    pub fn write_pressed(&self, out: &mut Vec<HidUsage>) {
        for &usage in self.pressed.iter().take(MAX_PRESSED) {
            out.push(usage);
        }
    }

    /// Clears all tracked pressed keys without emitting records.
    pub fn clear(&mut self) {
        self.pressed.clear();
    }

    /// Normalizes `event` at monotonic time `now`, appending any resulting
    /// [`InputRecord`]s to `out`.
    pub fn normalize(
        &mut self,
        event: HostEvent,
        now: MonoTime,
        out: &mut Vec<InputRecord>,
    ) -> NormalizeOutcome {
        match event {
            HostEvent::Key {
                usage,
                down: true,
                host_repeat,
            } => {
                if host_repeat || self.pressed.contains(&usage) || self.pressed.len() >= MAX_PRESSED
                {
                    return NormalizeOutcome::default();
                }
                self.pressed.insert(usage);
                out.push(InputRecord {
                    time: now,
                    body: RecordBody::Key {
                        usage,
                        state: KeyState::Press,
                    },
                });
                out.push(InputRecord {
                    time: now,
                    body: RecordBody::PacketEnd,
                });
                NormalizeOutcome {
                    emitted: 2,
                    close_requested: false,
                }
            }
            HostEvent::Key {
                usage, down: false, ..
            } => {
                if !self.pressed.remove(&usage) {
                    return NormalizeOutcome::default();
                }
                out.push(InputRecord {
                    time: now,
                    body: RecordBody::Key {
                        usage,
                        state: KeyState::Release,
                    },
                });
                out.push(InputRecord {
                    time: now,
                    body: RecordBody::PacketEnd,
                });
                NormalizeOutcome {
                    emitted: 2,
                    close_requested: false,
                }
            }
            HostEvent::FocusLost => {
                self.pressed.clear();
                out.push(InputRecord {
                    time: now,
                    body: RecordBody::Dropped,
                });
                out.push(InputRecord {
                    time: now,
                    body: RecordBody::PacketEnd,
                });
                NormalizeOutcome {
                    emitted: 2,
                    close_requested: false,
                }
            }
            HostEvent::FocusGained => NormalizeOutcome::default(),
            HostEvent::CloseRequested => NormalizeOutcome {
                emitted: 0,
                close_requested: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_host_repeats_duplicate_presses_and_stray_releases() {
        let mut norm = HostInputNormalizer::new();
        let mut out = Vec::new();
        let key_a = HidUsage::new(0x07, 0x04);
        let t1 = MonoTime::from_nanos(100);
        let t2 = MonoTime::from_nanos(200);
        let t3 = MonoTime::from_nanos(300);

        // Stray release before press is dropped.
        let r = norm.normalize(
            HostEvent::Key {
                usage: key_a,
                down: false,
                host_repeat: false,
            },
            t1,
            &mut out,
        );
        assert_eq!(r, NormalizeOutcome::default());
        assert!(out.is_empty());

        // Host-flagged repeat without prior press is dropped.
        let r = norm.normalize(
            HostEvent::Key {
                usage: key_a,
                down: true,
                host_repeat: true,
            },
            t1,
            &mut out,
        );
        assert_eq!(r, NormalizeOutcome::default());
        assert!(out.is_empty());

        // Initial press emits Key(Press) + PacketEnd.
        let r = norm.normalize(
            HostEvent::Key {
                usage: key_a,
                down: true,
                host_repeat: false,
            },
            t1,
            &mut out,
        );
        assert_eq!(
            r,
            NormalizeOutcome {
                emitted: 2,
                close_requested: false
            }
        );
        assert_eq!(
            out,
            vec![
                InputRecord {
                    time: t1,
                    body: RecordBody::Key {
                        usage: key_a,
                        state: KeyState::Press,
                    },
                },
                InputRecord {
                    time: t1,
                    body: RecordBody::PacketEnd,
                },
            ]
        );
        out.clear();

        // Duplicate press (with or without host_repeat) is filtered.
        for repeat in [false, true] {
            let r = norm.normalize(
                HostEvent::Key {
                    usage: key_a,
                    down: true,
                    host_repeat: repeat,
                },
                t2,
                &mut out,
            );
            assert_eq!(r, NormalizeOutcome::default());
            assert!(out.is_empty());
        }

        // Release emits Key(Release) + PacketEnd; second release is filtered.
        let r = norm.normalize(
            HostEvent::Key {
                usage: key_a,
                down: false,
                host_repeat: false,
            },
            t3,
            &mut out,
        );
        assert_eq!(r.emitted, 2);
        assert_eq!(
            out,
            vec![
                InputRecord {
                    time: t3,
                    body: RecordBody::Key {
                        usage: key_a,
                        state: KeyState::Release,
                    },
                },
                InputRecord {
                    time: t3,
                    body: RecordBody::PacketEnd,
                },
            ]
        );
        out.clear();

        let r = norm.normalize(
            HostEvent::Key {
                usage: key_a,
                down: false,
                host_repeat: false,
            },
            t3,
            &mut out,
        );
        assert_eq!(r, NormalizeOutcome::default());
        assert!(out.is_empty());
    }

    #[test]
    fn enforces_max_pressed_cap_and_focus_lost_clears_pressed() {
        let mut norm = HostInputNormalizer::new();
        let mut out = Vec::new();
        let t = MonoTime::from_nanos(1_000);

        for i in 0..MAX_PRESSED {
            let usage = HidUsage::new(0x07, 0x04 + u16::try_from(i).unwrap());
            let r = norm.normalize(
                HostEvent::Key {
                    usage,
                    down: true,
                    host_repeat: false,
                },
                t,
                &mut out,
            );
            assert_eq!(r.emitted, 2);
        }
        assert_eq!(norm.pressed().len(), MAX_PRESSED);
        out.clear();

        // 33rd simultaneous press is dropped.
        let overflow_key = HidUsage::new(0x07, 0x04 + u16::try_from(MAX_PRESSED).unwrap());
        let r = norm.normalize(
            HostEvent::Key {
                usage: overflow_key,
                down: true,
                host_repeat: false,
            },
            t,
            &mut out,
        );
        assert_eq!(r, NormalizeOutcome::default());
        assert!(out.is_empty());

        // FocusLost clears pressed set and emits Dropped + PacketEnd.
        let t_lost = MonoTime::from_nanos(2_000);
        let r = norm.normalize(HostEvent::FocusLost, t_lost, &mut out);
        assert_eq!(
            r,
            NormalizeOutcome {
                emitted: 2,
                close_requested: false
            }
        );
        assert!(norm.pressed().is_empty());
        assert_eq!(
            out,
            vec![
                InputRecord {
                    time: t_lost,
                    body: RecordBody::Dropped,
                },
                InputRecord {
                    time: t_lost,
                    body: RecordBody::PacketEnd,
                },
            ]
        );
        out.clear();

        // FocusGained emits nothing; CloseRequested sets close_requested.
        assert_eq!(
            norm.normalize(HostEvent::FocusGained, t_lost, &mut out),
            NormalizeOutcome::default()
        );
        assert_eq!(
            norm.normalize(HostEvent::CloseRequested, t_lost, &mut out),
            NormalizeOutcome {
                emitted: 0,
                close_requested: true
            }
        );
        assert!(out.is_empty());
    }
}
