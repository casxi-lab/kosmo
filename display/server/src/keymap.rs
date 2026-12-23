//! Server-side keymap model, static validation (`I12`), `HOST_US` table,
//! and `ModSet` layer encoding.
//!
//! The rules are in `docs/architecture.md` under "Key maps", "Layer keys and
//! layer state" and "Host key map".

use alloc::collections::{BTreeMap, BTreeSet};

use kosmo_focus::ReservedKey;
use kosmo_types::{HidUsage, KeyMeaning, ModSet, NamedKey};

/// Default reserved stop key on host backends (F12, `0x07:0x45`; absent from [`host_us_keymap`]).
pub const DEFAULT_STOP_KEY: HidUsage = HidUsage::new(0x07, 0x45);

/// Default reserved verification key for foreground identity reveal
/// (F11, `0x07:0x44`; absent from [`host_us_keymap`]).
pub const DEFAULT_CHECK_KEY: HidUsage = HidUsage::new(0x07, 0x44);

/// Default reserved application-switch key on host backends
/// (F10, `0x07:0x43`; absent from [`host_us_keymap`]).
pub const DEFAULT_SWITCH_KEY: HidUsage = HidUsage::new(0x07, 0x43);

/// Default key repeat initial delay in nanoseconds (`500 ms`).
pub const DEFAULT_REPEAT_DELAY_NS: u64 = 500_000_000;

/// Default key repeat interval in nanoseconds (`33 ms`, ~30 Hz).
pub const DEFAULT_REPEAT_INTERVAL_NS: u64 = 33_000_000;

/// Default long-press threshold in nanoseconds (`600 ms`).
pub const DEFAULT_LONG_PRESS_THRESHOLD_NS: u64 = 600_000_000;

/// Key repeat timing parameters in nanoseconds (both strictly positive).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RepeatParams {
    /// Delay from initial press until the first `Repeat` event (`> 0`).
    pub delay_ns: u64,
    /// Interval between consecutive `Repeat` events (`> 0`).
    pub interval_ns: u64,
}

impl Default for RepeatParams {
    fn default() -> Self {
        Self {
            delay_ns: DEFAULT_REPEAT_DELAY_NS,
            interval_ns: DEFAULT_REPEAT_INTERVAL_NS,
        }
    }
}

/// Long-press threshold in nanoseconds (`> 0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LongPressParams {
    /// Elapsed time from initial press until `LongPress` fires (`> 0`).
    pub threshold_ns: u64,
}

impl Default for LongPressParams {
    fn default() -> Self {
        Self {
            threshold_ns: DEFAULT_LONG_PRESS_THRESHOLD_NS,
        }
    }
}

/// Seat-wide keyboard repeat and long-press settings.
///
/// Every time is in nanoseconds and above 0, which [`InputSettings::validate`]
/// checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InputSettings {
    /// Repeat parameters, or `None` to disable repeat globally.
    pub repeat: Option<RepeatParams>,
    /// Long-press threshold parameters.
    pub long_press: LongPressParams,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            repeat: Some(RepeatParams::default()),
            long_press: LongPressParams::default(),
        }
    }
}

impl InputSettings {
    /// Validates that all timing parameters are strictly positive.
    pub const fn validate(&self) -> Result<(), KeymapError> {
        if let Some(rp) = self.repeat
            && (rp.delay_ns == 0 || rp.interval_ns == 0)
        {
            return Err(KeymapError::InvalidRepeatParams);
        }
        if self.long_press.threshold_ns == 0 {
            return Err(KeymapError::InvalidLongPressParams);
        }
        Ok(())
    }
}

/// Logical modifier layer supported by v0 keymaps.
///
/// Shift and Alpha latch for the next normal key, lock when pressed again while
/// latched, and turn off when pressed while locked. Fn is active only while held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerKey {
    /// Latch-lock Shift (`2nd`/`shift`) layer.
    Shift,
    /// Latch-lock Alpha layer.
    Alpha,
    /// Held-while-pressed Fn layer.
    Fn,
}

/// State of a single logical layer; its value is the layer's two bits in the
/// high 8 bits of `ModSet`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum LayerMode {
    /// Layer is inactive.
    Off = 0,
    /// Layer is held down physically (`Fn` only in v0).
    Held = 1,
    /// Layer is latched for the next normal key press (`Shift`/`Alpha`).
    Latched = 2,
    /// Layer is locked until pressed again (`Shift`/`Alpha`).
    Locked = 3,
}

/// Bitmask of active logical layers for keymap lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerMask(u8);

impl LayerMask {
    /// No logical layers active.
    pub const EMPTY: LayerMask = LayerMask(0);
    /// `Shift` layer bit (`1 << 0`).
    pub const SHIFT: LayerMask = LayerMask(1 << 0);
    /// `Alpha` layer bit (`1 << 1`).
    pub const ALPHA: LayerMask = LayerMask(1 << 1);
    /// `Fn` layer bit (`1 << 2`).
    pub const FN: LayerMask = LayerMask(1 << 2);

    /// Returns the bit for `layer`.
    pub const fn for_layer(layer: LayerKey) -> Self {
        match layer {
            LayerKey::Shift => Self::SHIFT,
            LayerKey::Alpha => Self::ALPHA,
            LayerKey::Fn => Self::FN,
        }
    }

    /// Returns a mask with `other` bits set.
    pub const fn with(self, other: LayerMask) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` when all bits in `other` are set in `self`.
    pub const fn contains(self, other: LayerMask) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Raw layer bitmask.
    pub const fn bits(self) -> u8 {
        self.0
    }
}

/// Mutually exclusive timing behavior for a mapped normal key.
///
/// A key either repeats or long-presses: [`Keymap::new`] rejects a usage whose
/// entries mix the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimingKind {
    /// Neither repeat nor long-press is generated.
    None,
    /// Generates `KeyAction::Repeat` while held.
    Repeat,
    /// Generates one `KeyAction::LongPress` at `threshold_ns`.
    LongPress,
}

/// One lookup entry mapping `(usage, layers, pc_shift)` to an optional [`KeyMeaning`] and [`TimingKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyEntry {
    /// Physical HID usage.
    pub usage: HidUsage,
    /// Exact active layer subset required to match this entry.
    pub layers: LayerMask,
    /// Whether PC Shift (`0x07:0xE1` or `0x07:0xE5`) must be pressed.
    pub pc_shift: bool,
    /// Resolved key meaning emitted on `Press` and kept for `Repeat`/`LongPress`/`Release`,
    /// or `None` when explicitly unmapped for this `(layers, pc_shift)` combination.
    pub meaning: Option<KeyMeaning>,
    /// Mutually exclusive timing mode.
    pub timing: TimingKind,
}

/// Declaration of a physical usage acting as a logical [`LayerKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerKeyDef {
    /// Physical HID usage.
    pub usage: HidUsage,
    /// Logical layer controlled by this physical key.
    pub layer: LayerKey,
}

/// Error returned by [`Keymap::new`], [`Keymap::validate_against_reserved`], or [`InputSettings::validate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeymapError {
    /// Two entries share the same `(usage, layers, pc_shift)` lookup key.
    DuplicateEntry {
        /// Conflicting HID usage.
        usage: HidUsage,
        /// Conflicting layer mask.
        layers: LayerMask,
        /// Conflicting PC-shift level.
        pc_shift: bool,
    },
    /// A usage is declared in more than one usage class (duplicate layer key, layer+normal, or layer+PC modifier).
    OverlappingUsageClass(HidUsage),
    /// An entry references a layer bit whose [`LayerKey`] is not declared in `layer_keys`.
    UnreachableLayer {
        /// Entry HID usage.
        usage: HidUsage,
        /// Unreachable layer mask.
        layers: LayerMask,
    },
    /// A reserved key usage conflicts with a keymap layer key, normal entry, or enabled PC modifier.
    ReservedKeyConflict(HidUsage),
    /// Repeat `delay_ns` or `interval_ns` is `0`.
    InvalidRepeatParams,
    /// Long-press `threshold_ns` is `0`.
    InvalidLongPressParams,
    /// A PC modifier usage (`0x07:0xE0..=0xE7`) was mapped as a normal entry while `include_pc_modifiers` is `true`.
    PcModifierMappedAsNormal(HidUsage),
    /// A mapped normal usage omits one or more reachable `(layers, pc_shift)` combinations.
    IncompleteLayerCoverage {
        /// Normal HID usage with incomplete coverage.
        usage: HidUsage,
        /// Missing reachable layer mask.
        layers: LayerMask,
        /// Missing reachable PC-shift level.
        pc_shift: bool,
    },
    /// A normal usage mixes `TimingKind::Repeat` and `TimingKind::LongPress` across its entries.
    ConflictingTimingKind(HidUsage),
    /// An explicitly unmapped entry (`meaning: None`) specifies a non-`None` timing mode.
    TimingOnEmptyEntry {
        /// Entry HID usage.
        usage: HidUsage,
        /// Entry layer mask.
        layers: LayerMask,
        /// Entry PC-shift level.
        pc_shift: bool,
    },
}

/// Returns `(modifier_bit, NamedKey)` for PC HID modifier usages `0x07:0xE0..=0xE7`.
pub const fn pc_modifier_info(usage: HidUsage) -> Option<(u8, NamedKey)> {
    if usage.page != 0x07 || usage.id < 0xE0 || usage.id > 0xE7 {
        return None;
    }
    let bit = 1_u8 << (usage.id - 0xE0);
    let named = match usage.id {
        0xE0 | 0xE4 => NamedKey::MOD_CTRL,
        0xE1 | 0xE5 => NamedKey::MOD_SHIFT,
        0xE2 | 0xE6 => NamedKey::MOD_ALT,
        0xE3 | 0xE7 => NamedKey::MOD_GUI,
        _ => return None,
    };
    Some((bit, named))
}

/// Encodes low 8-bit HID modifier flags and high 8-bit layer modes into [`ModSet`].
///
/// - Bits `0..=7`: HID modifier byte (`0x07:0xE0..=0xE7`).
/// - Bits `8..=9`: `Shift` (`0` Off, `2` Latched, `3` Locked).
/// - Bits `10..=11`: `Alpha` (`0` Off, `2` Latched, `3` Locked).
/// - Bits `12..=13`: `Fn` (`0` Off, `1` Held).
/// - Bits `14..=15`: `0`.
pub const fn encode_mod_set(
    hid_modifiers: u8,
    shift: LayerMode,
    alpha: LayerMode,
    fn_mode: LayerMode,
) -> ModSet {
    let low = hid_modifiers as u16;
    let s = ((shift as u8 & 0b11) as u16) << 8;
    let a = ((alpha as u8 & 0b11) as u16) << 10;
    let f = ((fn_mode as u8 & 0b11) as u16) << 12;
    ModSet::from_bits(low | s | a | f)
}

/// Statically validated server keymap.
///
/// Every normal key has exactly one entry, possibly empty, for each combination
/// of layers and PC Shift that the keymap can produce, so an exact lookup
/// needs no fallback to fewer layers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    layer_keys: Vec<LayerKeyDef>,
    entries: Vec<KeyEntry>,
    include_pc_modifiers: bool,
    layer_map: BTreeMap<HidUsage, LayerKey>,
    entry_map: BTreeMap<(HidUsage, u8, bool), usize>,
}

impl Keymap {
    /// Builds and statically validates a [`Keymap`] (`I12`).
    pub fn new(
        layer_keys: Vec<LayerKeyDef>,
        entries: Vec<KeyEntry>,
        include_pc_modifiers: bool,
    ) -> Result<Self, KeymapError> {
        let mut available_layers = LayerMask::EMPTY;
        let mut layer_map = BTreeMap::new();
        for def in &layer_keys {
            if include_pc_modifiers && pc_modifier_info(def.usage).is_some() {
                return Err(KeymapError::OverlappingUsageClass(def.usage));
            }
            if layer_map.insert(def.usage, def.layer).is_some() {
                return Err(KeymapError::OverlappingUsageClass(def.usage));
            }
            available_layers = available_layers.with(LayerMask::for_layer(def.layer));
        }

        let mut entry_map = BTreeMap::new();
        let mut usages = BTreeSet::new();
        let mut usage_timings: BTreeMap<HidUsage, (bool, bool)> = BTreeMap::new();

        for (idx, entry) in entries.iter().enumerate() {
            if include_pc_modifiers && pc_modifier_info(entry.usage).is_some() {
                return Err(KeymapError::PcModifierMappedAsNormal(entry.usage));
            }
            if layer_map.contains_key(&entry.usage) {
                return Err(KeymapError::OverlappingUsageClass(entry.usage));
            }
            if (entry.layers.bits() & !available_layers.bits()) != 0 {
                return Err(KeymapError::UnreachableLayer {
                    usage: entry.usage,
                    layers: entry.layers,
                });
            }
            if entry.meaning.is_none() && entry.timing != TimingKind::None {
                return Err(KeymapError::TimingOnEmptyEntry {
                    usage: entry.usage,
                    layers: entry.layers,
                    pc_shift: entry.pc_shift,
                });
            }
            if entry_map
                .insert((entry.usage, entry.layers.bits(), entry.pc_shift), idx)
                .is_some()
            {
                return Err(KeymapError::DuplicateEntry {
                    usage: entry.usage,
                    layers: entry.layers,
                    pc_shift: entry.pc_shift,
                });
            }
            usages.insert(entry.usage);
            let flags = usage_timings.entry(entry.usage).or_insert((false, false));
            match entry.timing {
                TimingKind::Repeat => flags.0 = true,
                TimingKind::LongPress => flags.1 = true,
                TimingKind::None => {}
            }
            if flags.0 && flags.1 {
                return Err(KeymapError::ConflictingTimingKind(entry.usage));
            }
        }

        let pc_shifts: &[bool] = if include_pc_modifiers {
            &[false, true]
        } else {
            &[false]
        };
        let mut reachable_masks = Vec::new();
        for bits in 0..=7_u8 {
            if (bits & !available_layers.bits()) == 0 {
                reachable_masks.push(LayerMask(bits));
            }
        }
        for usage in usages {
            for &layers in &reachable_masks {
                for &pc_shift in pc_shifts {
                    if !entry_map.contains_key(&(usage, layers.bits(), pc_shift)) {
                        return Err(KeymapError::IncompleteLayerCoverage {
                            usage,
                            layers,
                            pc_shift,
                        });
                    }
                }
            }
        }

        Ok(Self {
            layer_keys,
            entries,
            include_pc_modifiers,
            layer_map,
            entry_map,
        })
    }

    /// Verifies that no reserved key usage appears in `layer_keys`, `entries`, or enabled PC modifiers.
    pub fn validate_against_reserved(&self, reserved: &[ReservedKey]) -> Result<(), KeymapError> {
        let normal_usages: BTreeSet<HidUsage> = self.entries.iter().map(|e| e.usage).collect();
        for rk in reserved {
            if self.layer_map.contains_key(&rk.usage)
                || normal_usages.contains(&rk.usage)
                || (self.include_pc_modifiers && pc_modifier_info(rk.usage).is_some())
            {
                return Err(KeymapError::ReservedKeyConflict(rk.usage));
            }
        }
        Ok(())
    }

    /// Declared layer-key definitions.
    pub fn layer_keys(&self) -> &[LayerKeyDef] {
        &self.layer_keys
    }

    /// Declared normal-key entries.
    pub fn entries(&self) -> &[KeyEntry] {
        &self.entries
    }

    /// Whether `0x07:0xE0..=0xE7` are treated as PC modifier keys.
    pub const fn include_pc_modifiers(&self) -> bool {
        self.include_pc_modifiers
    }

    /// Returns the [`LayerKey`] controlled by `usage`, if any.
    pub fn layer_of(&self, usage: HidUsage) -> Option<LayerKey> {
        self.layer_map.get(&usage).copied()
    }

    /// Returns `(modifier_bit, NamedKey)` if `usage` is an enabled PC modifier.
    pub const fn pc_modifier(&self, usage: HidUsage) -> Option<(u8, NamedKey)> {
        if self.include_pc_modifiers {
            pc_modifier_info(usage)
        } else {
            None
        }
    }

    /// Exact lookup for `(usage, layers, pc_shift)`.
    pub fn lookup(&self, usage: HidUsage, layers: LayerMask, pc_shift: bool) -> Option<&KeyEntry> {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-server::keymap_lookup");
        let idx = *self.entry_map.get(&(usage, layers.bits(), pc_shift))?;
        self.entries.get(idx)
    }
}

fn push_pair(
    entries: &mut Vec<KeyEntry>,
    entry_map: &mut BTreeMap<(HidUsage, u8, bool), usize>,
    id: u16,
    unshifted: KeyMeaning,
    shifted: KeyMeaning,
    timing: TimingKind,
) {
    let usage = HidUsage::new(0x07, id);
    let idx0 = entries.len();
    entries.push(KeyEntry {
        usage,
        layers: LayerMask::EMPTY,
        pc_shift: false,
        meaning: Some(unshifted),
        timing,
    });
    entry_map.insert((usage, 0, false), idx0);

    let idx1 = entries.len();
    entries.push(KeyEntry {
        usage,
        layers: LayerMask::EMPTY,
        pc_shift: true,
        meaning: Some(shifted),
        timing,
    });
    entry_map.insert((usage, 0, true), idx1);
}

/// Constructs the `HOST_US` keymap, a PC keyboard with the United States ANSI
/// layout, with zero panics.
///
/// Includes `a-z`, `1-0`, Space, main punctuation (`0x2D..=0x31`, `0x33..=0x38`),
/// keypad (`0x54..=0x57`, `0x59..=0x63`), `Left`/`Right`/`Up`/`Down`,
/// `PageUp`/`PageDown`, `Delete`/`Execute`/`Cancel`, and PC modifiers
/// `0xE0..=0xE7`. Contains no layer keys and no `F12` (`0x45`).
pub fn host_us_keymap() -> Keymap {
    let mut entries = Vec::with_capacity(140);
    let mut entry_map = BTreeMap::new();

    // Letters a-z: 0x04..=0x1D
    for offset in 0..26_u8 {
        let id = 0x04_u16 + u16::from(offset);
        let lower = (b'a' + offset) as char;
        let upper = (b'A' + offset) as char;
        push_pair(
            &mut entries,
            &mut entry_map,
            id,
            KeyMeaning::Char(lower),
            KeyMeaning::Char(upper),
            TimingKind::Repeat,
        );
    }

    // Digits 1-0: 0x1E..=0x27
    const DIGITS: [(u16, char, char); 10] = [
        (0x1E, '1', '!'),
        (0x1F, '2', '@'),
        (0x20, '3', '#'),
        (0x21, '4', '$'),
        (0x22, '5', '%'),
        (0x23, '6', '^'),
        (0x24, '7', '&'),
        (0x25, '8', '*'),
        (0x26, '9', '('),
        (0x27, '0', ')'),
    ];
    for (id, lower, upper) in DIGITS {
        push_pair(
            &mut entries,
            &mut entry_map,
            id,
            KeyMeaning::Char(lower),
            KeyMeaning::Char(upper),
            TimingKind::Repeat,
        );
    }

    // Space: 0x2C
    push_pair(
        &mut entries,
        &mut entry_map,
        0x2C,
        KeyMeaning::Char(' '),
        KeyMeaning::Char(' '),
        TimingKind::Repeat,
    );

    // Main punctuation: 0x2D..=0x31 and 0x33..=0x38
    const PUNCT: [(u16, char, char); 11] = [
        (0x2D, '-', '_'),
        (0x2E, '=', '+'),
        (0x2F, '[', '{'),
        (0x30, ']', '}'),
        (0x31, '\\', '|'),
        (0x33, ';', ':'),
        (0x34, '\'', '"'),
        (0x35, '`', '~'),
        (0x36, ',', '<'),
        (0x37, '.', '>'),
        (0x38, '/', '?'),
    ];
    for (id, lower, upper) in PUNCT {
        push_pair(
            &mut entries,
            &mut entry_map,
            id,
            KeyMeaning::Char(lower),
            KeyMeaning::Char(upper),
            TimingKind::Repeat,
        );
    }

    // Keypad operators & digits (ignoring NumLock): 0x54..=0x57, 0x59..=0x63
    const KEYPAD: [(u16, char); 15] = [
        (0x54, '/'),
        (0x55, '*'),
        (0x56, '-'),
        (0x57, '+'),
        (0x59, '1'),
        (0x5A, '2'),
        (0x5B, '3'),
        (0x5C, '4'),
        (0x5D, '5'),
        (0x5E, '6'),
        (0x5F, '7'),
        (0x60, '8'),
        (0x61, '9'),
        (0x62, '0'),
        (0x63, '.'),
    ];
    for (id, ch) in KEYPAD {
        push_pair(
            &mut entries,
            &mut entry_map,
            id,
            KeyMeaning::Char(ch),
            KeyMeaning::Char(ch),
            TimingKind::Repeat,
        );
    }

    // Named keys (Return, KP Enter, Escape, Backspace, Left, Right, Up, Down, PageUp, PageDown)
    const NAMED: [(u16, NamedKey, TimingKind); 10] = [
        (0x50, NamedKey::LEFT, TimingKind::Repeat),
        (0x4F, NamedKey::RIGHT, TimingKind::Repeat),
        (0x52, NamedKey::UP, TimingKind::Repeat),
        (0x51, NamedKey::DOWN, TimingKind::Repeat),
        (0x4B, NamedKey::PAGE_UP, TimingKind::Repeat),
        (0x4E, NamedKey::PAGE_DOWN, TimingKind::Repeat),
        (0x2A, NamedKey::DELETE, TimingKind::Repeat),
        (0x28, NamedKey::EXECUTE, TimingKind::None),
        (0x58, NamedKey::EXECUTE, TimingKind::None),
        (0x29, NamedKey::CANCEL, TimingKind::None),
    ];
    for (id, key, timing) in NAMED {
        let meaning = KeyMeaning::Named(key);
        push_pair(&mut entries, &mut entry_map, id, meaning, meaning, timing);
    }

    Keymap {
        layer_keys: Vec::new(),
        entries,
        include_pc_modifiers: true,
        layer_map: BTreeMap::new(),
        entry_map,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kosmo_focus::ReservedKind;

    #[test]
    fn host_us_keymap_passes_validation_and_excludes_default_stop_key() {
        let km = host_us_keymap();
        let rebuilt = Keymap::new(vec![], km.entries().to_vec(), true).unwrap();
        assert_eq!(km, rebuilt);
        assert!(
            km.validate_against_reserved(&[
                ReservedKey {
                    usage: DEFAULT_STOP_KEY,
                    kind: ReservedKind::Stop,
                },
                ReservedKey {
                    usage: DEFAULT_CHECK_KEY,
                    kind: ReservedKind::System,
                },
                ReservedKey {
                    usage: DEFAULT_SWITCH_KEY,
                    kind: ReservedKind::System,
                },
            ])
            .is_ok()
        );
        for usage in [DEFAULT_STOP_KEY, DEFAULT_CHECK_KEY, DEFAULT_SWITCH_KEY] {
            assert_eq!(km.lookup(usage, LayerMask::EMPTY, false), None);
            assert_eq!(km.lookup(usage, LayerMask::EMPTY, true), None);
        }
    }

    #[test]
    fn static_validation_rejects_all_invalid_keymap_shapes() {
        let usage_a = HidUsage::new(0x07, 0x04);
        let usage_shift = HidUsage::new(0x07, 0xF0);
        let usage_lctrl = HidUsage::new(0x07, 0xE0);

        // Duplicate entry
        assert_eq!(
            Keymap::new(
                vec![],
                vec![
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: false,
                        meaning: Some(KeyMeaning::Char('a')),
                        timing: TimingKind::Repeat,
                    },
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: false,
                        meaning: Some(KeyMeaning::Char('b')),
                        timing: TimingKind::Repeat,
                    },
                ],
                true,
            ),
            Err(KeymapError::DuplicateEntry {
                usage: usage_a,
                layers: LayerMask::EMPTY,
                pc_shift: false,
            })
        );

        // Overlapping layer + normal
        assert_eq!(
            Keymap::new(
                vec![LayerKeyDef {
                    usage: usage_shift,
                    layer: LayerKey::Shift,
                }],
                vec![KeyEntry {
                    usage: usage_shift,
                    layers: LayerMask::EMPTY,
                    pc_shift: false,
                    meaning: Some(KeyMeaning::Char('s')),
                    timing: TimingKind::None,
                }],
                true,
            ),
            Err(KeymapError::OverlappingUsageClass(usage_shift))
        );

        // Unreachable layer
        assert_eq!(
            Keymap::new(
                vec![],
                vec![KeyEntry {
                    usage: usage_a,
                    layers: LayerMask::ALPHA,
                    pc_shift: false,
                    meaning: Some(KeyMeaning::Char('A')),
                    timing: TimingKind::Repeat,
                }],
                true,
            ),
            Err(KeymapError::UnreachableLayer {
                usage: usage_a,
                layers: LayerMask::ALPHA,
            })
        );

        // PC modifier mapped as normal
        assert_eq!(
            Keymap::new(
                vec![],
                vec![KeyEntry {
                    usage: usage_lctrl,
                    layers: LayerMask::EMPTY,
                    pc_shift: false,
                    meaning: Some(KeyMeaning::Named(NamedKey::MOD_CTRL)),
                    timing: TimingKind::None,
                }],
                true,
            ),
            Err(KeymapError::PcModifierMappedAsNormal(usage_lctrl))
        );

        // Timing on empty entry
        assert_eq!(
            Keymap::new(
                vec![],
                vec![KeyEntry {
                    usage: usage_a,
                    layers: LayerMask::EMPTY,
                    pc_shift: false,
                    meaning: None,
                    timing: TimingKind::Repeat,
                }],
                true,
            ),
            Err(KeymapError::TimingOnEmptyEntry {
                usage: usage_a,
                layers: LayerMask::EMPTY,
                pc_shift: false,
            })
        );

        // Conflicting timing kind across layers/pc_shift
        assert_eq!(
            Keymap::new(
                vec![],
                vec![
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: false,
                        meaning: Some(KeyMeaning::Char('a')),
                        timing: TimingKind::Repeat,
                    },
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: true,
                        meaning: Some(KeyMeaning::Char('A')),
                        timing: TimingKind::LongPress,
                    },
                ],
                true,
            ),
            Err(KeymapError::ConflictingTimingKind(usage_a))
        );

        // Incomplete layer coverage (missing pc_shift: true and Shift layer)
        assert_eq!(
            Keymap::new(
                vec![LayerKeyDef {
                    usage: usage_shift,
                    layer: LayerKey::Shift,
                }],
                vec![
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: false,
                        meaning: Some(KeyMeaning::Char('a')),
                        timing: TimingKind::Repeat,
                    },
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: true,
                        meaning: Some(KeyMeaning::Char('A')),
                        timing: TimingKind::Repeat,
                    },
                ],
                true,
            ),
            Err(KeymapError::IncompleteLayerCoverage {
                usage: usage_a,
                layers: LayerMask::SHIFT,
                pc_shift: false,
            })
        );

        // Explicitly unmapped (`meaning: None, timing: None`) completes coverage validly
        assert!(
            Keymap::new(
                vec![LayerKeyDef {
                    usage: usage_shift,
                    layer: LayerKey::Shift,
                }],
                vec![
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: false,
                        meaning: Some(KeyMeaning::Char('a')),
                        timing: TimingKind::Repeat,
                    },
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::EMPTY,
                        pc_shift: true,
                        meaning: None,
                        timing: TimingKind::None,
                    },
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::SHIFT,
                        pc_shift: false,
                        meaning: Some(KeyMeaning::Char('A')),
                        timing: TimingKind::Repeat,
                    },
                    KeyEntry {
                        usage: usage_a,
                        layers: LayerMask::SHIFT,
                        pc_shift: true,
                        meaning: None,
                        timing: TimingKind::None,
                    },
                ],
                true,
            )
            .is_ok()
        );

        // Reserved key conflict
        let km = host_us_keymap();
        assert_eq!(
            km.validate_against_reserved(&[ReservedKey {
                usage: usage_a,
                kind: ReservedKind::Stop,
            }]),
            Err(KeymapError::ReservedKeyConflict(usage_a))
        );
    }

    #[test]
    fn mod_set_encoding_matches_decision_41() {
        let m = encode_mod_set(0x02, LayerMode::Latched, LayerMode::Locked, LayerMode::Held);
        assert_eq!(m.hid_modifiers(), 0x02);
        // Shift=2 -> 0x0200, Alpha=3 -> 0x0C00, Fn=1 -> 0x1000 => 0x1E02
        assert_eq!(m.bits(), 0x1E02);
        assert_eq!(m.bits() & 0xC000, 0);
    }

    #[test]
    fn host_us_keymap_maps_scroll_named_keys_with_repeat() {
        let km = host_us_keymap();
        let expected = [
            (0x52_u16, NamedKey::UP, 10_u16),
            (0x51_u16, NamedKey::DOWN, 11_u16),
            (0x4B_u16, NamedKey::PAGE_UP, 12_u16),
            (0x4E_u16, NamedKey::PAGE_DOWN, 13_u16),
        ];
        for (usage_id, named, number) in expected {
            assert_eq!(named.number(), number);
            let usage = HidUsage::new(0x07, usage_id);
            for pc_shift in [false, true] {
                let entry = km
                    .lookup(usage, LayerMask::EMPTY, pc_shift)
                    .expect("scroll key must be mapped in host US keymap");
                assert_eq!(entry.meaning, Some(KeyMeaning::Named(named)));
                assert_eq!(entry.timing, TimingKind::Repeat);
            }
        }
        // Reserved keys remain excluded and layer table stays empty for host US.
        assert!(km.layer_keys().is_empty());
        for usage in [DEFAULT_STOP_KEY, DEFAULT_CHECK_KEY, DEFAULT_SWITCH_KEY] {
            assert_eq!(km.lookup(usage, LayerMask::EMPTY, false), None);
        }
    }
}
