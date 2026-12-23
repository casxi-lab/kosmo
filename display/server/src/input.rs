//! Server-side multi-instance input pipeline, layer state machines,
//! packetization, resync, and repeat/long-press timers.
//!
//! Judgements of time use only the times of records and the `now` that callers
//! pass in, never a real clock. The rules are in `docs/architecture.md` under
//! "Input device port", "Key maps", "Layer keys and layer state" and "Repeat and
//! long press".

use alloc::collections::{BTreeMap, BTreeSet};

use kosmo_focus::ReservedKey;
use kosmo_types::{
    HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning, KeyState, ModSet, MonoTime, RecordBody,
};

use crate::keymap::{
    InputSettings, Keymap, KeymapError, LayerKey, LayerMask, LayerMode, TimingKind, encode_mod_set,
};
use crate::ports::{DeviceEpoch, InputDevice, InputDeviceInfo, InputEvent, MAX_PRESSED};

/// Action emitted by [`InputPipeline::poll_devices`] and [`InputPipeline::tick_timers`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineAction {
    /// Physical key matched the seat's reserved key table (Priority 0; bypasses keymap).
    ReservedRecord {
        /// Index into the `inputs` slice passed to [`InputPipeline::poll_devices`].
        instance: usize,
        /// Raw device record with its monotonic timestamp.
        record: InputRecord,
    },
    /// Resolved key event ready for [`kosmo_focus::Focus`] (Priority 1).
    KeyEvent {
        /// Index into the `inputs` slice that originated this key event.
        instance: usize,
        /// Resolved key event carrying the driver-origin [`MonoTime`].
        event: KeyEvent,
    },
}

#[derive(Clone, Copy, Debug)]
struct LatchedKey {
    meaning: KeyMeaning,
}

#[derive(Clone, Copy, Debug)]
struct RepeatTimer {
    instance: usize,
    usage: HidUsage,
    meaning: KeyMeaning,
    next_time: MonoTime,
    interval_ns: u64,
}

#[derive(Clone, Copy, Debug)]
struct LongPressTimer {
    instance: usize,
    usage: HidUsage,
    meaning: KeyMeaning,
    fire_time: MonoTime,
    fired: bool,
}

#[derive(Clone, Debug)]
struct InstanceState {
    epoch: DeviceEpoch,
    removed: bool,
    pending_packet: Vec<InputRecord>,
    discard_until_packet_end: bool,
    pressed: BTreeSet<HidUsage>,
    fn_held: BTreeSet<HidUsage>,
}

/// Multi-instance seat input pipeline driving keymap resolution, layer states,
/// packet framing, dropped-record resync, and repeat/long-press timers.
#[derive(Clone, Debug)]
pub struct InputPipeline {
    keymap: Keymap,
    settings: InputSettings,
    reserved_usages: BTreeSet<HidUsage>,
    poll_order: Vec<usize>,
    instances: Vec<InstanceState>,
    seat_pressed: BTreeMap<HidUsage, usize>,
    shift: LayerMode,
    alpha: LayerMode,
    fn_refcount: usize,
    latched_normal: BTreeMap<HidUsage, LatchedKey>,
    active_repeat: Option<RepeatTimer>,
    long_press_timers: BTreeMap<HidUsage, LongPressTimer>,
    coalesced_repeats: u64,
    dropped_resyncs: u64,
    discarded_stale_records: u64,
    query_state_truncated: u64,
}

impl InputPipeline {
    /// Constructs an [`InputPipeline`] for `instances` using `keymap`, `settings`, and `reserved_keys`.
    pub fn new(
        keymap: Keymap,
        settings: InputSettings,
        reserved_keys: &[ReservedKey],
        instances: &[InputDeviceInfo],
    ) -> Result<Self, KeymapError> {
        settings.validate()?;

        let mut reserved_usages: BTreeSet<HidUsage> =
            reserved_keys.iter().map(|rk| rk.usage).collect();
        for info in instances {
            for rk in &info.reserved_keys {
                reserved_usages.insert(rk.usage);
            }
        }

        let mut poll_order = Vec::with_capacity(instances.len());
        for (idx, info) in instances.iter().enumerate() {
            if !info.reserved_keys.is_empty() {
                poll_order.push(idx);
            }
        }
        for (idx, info) in instances.iter().enumerate() {
            if info.reserved_keys.is_empty() {
                poll_order.push(idx);
            }
        }

        let inst_states = instances
            .iter()
            .map(|info| InstanceState {
                epoch: info.epoch,
                removed: false,
                pending_packet: Vec::new(),
                discard_until_packet_end: false,
                pressed: BTreeSet::new(),
                fn_held: BTreeSet::new(),
            })
            .collect();

        Ok(Self {
            keymap,
            settings,
            reserved_usages,
            poll_order,
            instances: inst_states,
            seat_pressed: BTreeMap::new(),
            shift: LayerMode::Off,
            alpha: LayerMode::Off,
            fn_refcount: 0,
            latched_normal: BTreeMap::new(),
            active_repeat: None,
            long_press_timers: BTreeMap::new(),
            coalesced_repeats: 0,
            dropped_resyncs: 0,
            discarded_stale_records: 0,
            query_state_truncated: 0,
        })
    }

    /// Ordered instance indices used when polling input devices (reserved-key devices first).
    pub fn poll_order(&self) -> &[usize] {
        &self.poll_order
    }

    /// Current HID modifier byte (`0x07:0xE0..=0xE7` seat refcount `> 0`).
    pub fn hid_modifiers(&self) -> u8 {
        if !self.keymap.include_pc_modifiers() {
            return 0;
        }
        let mut bits = 0_u8;
        for i in 0..8_u8 {
            let usage = HidUsage::new(0x07, 0xE0 + u16::from(i));
            if self.seat_pressed.contains_key(&usage) {
                bits |= 1_u8 << i;
            }
        }
        bits
    }

    /// Current encoded [`ModSet`] snapshot (low 8 bits HID modifiers, high 8 bits layer modes).
    pub fn current_mods(&self) -> ModSet {
        let fn_mode = if self.fn_refcount > 0 {
            LayerMode::Held
        } else {
            LayerMode::Off
        };
        encode_mod_set(self.hid_modifiers(), self.shift, self.alpha, fn_mode)
    }

    /// Current active layer mask for keymap lookup.
    pub fn active_layer_mask(&self) -> LayerMask {
        let mut mask = LayerMask::EMPTY;
        if self.shift != LayerMode::Off {
            mask = mask.with(LayerMask::SHIFT);
        }
        if self.alpha != LayerMode::Off {
            mask = mask.with(LayerMask::ALPHA);
        }
        if self.fn_refcount > 0 {
            mask = mask.with(LayerMask::FN);
        }
        mask
    }

    /// Total number of skipped intermediate repeats coalesced across late ticks/releases.
    pub const fn coalesced_repeats(&self) -> u64 {
        self.coalesced_repeats
    }

    /// Total `RecordBody::Dropped` resync cycles performed.
    pub const fn dropped_resyncs(&self) -> u64 {
        self.dropped_resyncs
    }

    /// Total stale/partial records discarded on `EpochChanged`, `Removed`, or after `Dropped`.
    pub const fn discarded_stale_records(&self) -> u64 {
        self.discarded_stale_records
    }

    /// Total times `InputDevice::query_state` returned more than [`MAX_PRESSED`] usages and was truncated.
    pub const fn query_state_truncated(&self) -> u64 {
        self.query_state_truncated
    }

    /// Earliest scheduled repeat or long-press deadline, if any timer is active.
    pub fn next_timer_deadline(&self) -> Option<MonoTime> {
        let repeat_due = self.active_repeat.map(|rt| rt.next_time);
        let lp_due = self
            .long_press_timers
            .values()
            .filter(|lp| !lp.fired)
            .map(|lp| lp.fire_time)
            .min();
        match (repeat_due, lp_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Applies focus-change rules (`I05`, `FC01`): clears `Latched` Shift/Alpha (keeping `Locked`
    /// and held `Fn`) and cancels pending repeat and long-press timers.
    pub fn on_focus_changed(&mut self) {
        if self.shift == LayerMode::Latched {
            self.shift = LayerMode::Off;
        }
        if self.alpha == LayerMode::Latched {
            self.alpha = LayerMode::Off;
        }
        self.active_repeat = None;
        self.long_press_timers.clear();
    }

    /// Polls all input devices in priority order, emitting immediate [`PipelineAction::ReservedRecord`]
    /// and packet-framed [`PipelineAction::KeyEvent`] actions into `out`.
    pub fn poll_devices<I: InputDevice>(
        &mut self,
        inputs: &mut [I],
        now: MonoTime,
        out: &mut Vec<PipelineAction>,
    ) {
        let order_len = self.poll_order.len();
        for pos in 0..order_len {
            let Some(&idx) = self.poll_order.get(pos) else {
                continue;
            };
            let Some(dev) = inputs.get_mut(idx) else {
                continue;
            };

            let mut events = Vec::new();
            dev.take_events(&mut events);
            for ev in events {
                self.handle_device_event(idx, ev, now, out);
            }

            let is_removed = self.instances.get(idx).is_none_or(|inst| inst.removed);
            let mut records = Vec::new();
            dev.take_records(&mut records);
            if is_removed {
                self.discarded_stale_records = self
                    .discarded_stale_records
                    .saturating_add(records.len() as u64);
                continue;
            }

            for record in records {
                if matches!(record.body, RecordBody::Dropped) {
                    self.handle_dropped_record(idx, dev, now, out);
                    continue;
                }

                let discard = self
                    .instances
                    .get(idx)
                    .is_some_and(|inst| inst.discard_until_packet_end);
                if discard {
                    if matches!(record.body, RecordBody::PacketEnd) {
                        if let Some(inst) = self.instances.get_mut(idx) {
                            inst.discard_until_packet_end = false;
                        }
                    } else {
                        self.discarded_stale_records =
                            self.discarded_stale_records.saturating_add(1);
                    }
                    continue;
                }

                match record.body {
                    RecordBody::Key { usage, .. } if self.is_reserved(usage) => {
                        out.push(PipelineAction::ReservedRecord {
                            instance: idx,
                            record,
                        });
                    }
                    RecordBody::Key { .. } => {
                        if let Some(inst) = self.instances.get_mut(idx) {
                            inst.pending_packet.push(record);
                        }
                    }
                    RecordBody::PacketEnd => {
                        let packet = if let Some(inst) = self.instances.get_mut(idx) {
                            core::mem::take(&mut inst.pending_packet)
                        } else {
                            Vec::new()
                        };
                        for pkt_rec in packet {
                            self.process_key_record(idx, pkt_rec, out);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Fires any repeat and long-press timers due at or before `now` in chronological order.
    pub fn tick_timers(&mut self, now: MonoTime, out: &mut Vec<PipelineAction>) {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-server::tick_timers");
        let mut due: Vec<(MonoTime, HidUsage, usize, KeyEvent)> = Vec::new();
        let mods = self.current_mods();

        if let Some(mut rt) = self.active_repeat
            && rt.next_time <= now
        {
            let delta = u128::from(now.as_nanos() - rt.next_time.as_nanos());
            let interval = u128::from(rt.interval_ns);
            let steps = delta / interval;
            let last_u128 =
                u128::from(rt.next_time.as_nanos()).saturating_add(steps.saturating_mul(interval));
            let last_time = MonoTime::from_nanos(u64::try_from(last_u128).unwrap_or(u64::MAX));
            self.coalesced_repeats = self
                .coalesced_repeats
                .saturating_add(u64::try_from(steps).unwrap_or(u64::MAX));

            let next_u128 = u128::from(rt.next_time.as_nanos())
                .saturating_add((steps + 1).saturating_mul(interval));
            if let Ok(next_ns) = u64::try_from(next_u128) {
                rt.next_time = MonoTime::from_nanos(next_ns);
                self.active_repeat = Some(rt);
            } else {
                self.active_repeat = None;
            }

            due.push((
                last_time,
                rt.usage,
                rt.instance,
                KeyEvent {
                    usage: rt.usage,
                    meaning: rt.meaning,
                    mods,
                    action: KeyAction::Repeat,
                    time: last_time,
                    synthetic: false,
                },
            ));
        }

        for lp in self.long_press_timers.values_mut() {
            if !lp.fired && lp.fire_time <= now {
                lp.fired = true;
                due.push((
                    lp.fire_time,
                    lp.usage,
                    lp.instance,
                    KeyEvent {
                        usage: lp.usage,
                        meaning: lp.meaning,
                        mods,
                        action: KeyAction::LongPress,
                        time: lp.fire_time,
                        synthetic: false,
                    },
                ));
            }
        }

        due.sort_by_key(|(t, u, _, _)| (*t, *u));
        for (_, _, instance, event) in due {
            out.push(PipelineAction::KeyEvent { instance, event });
        }
    }

    fn is_reserved(&self, usage: HidUsage) -> bool {
        self.reserved_usages.contains(&usage)
    }

    fn handle_device_event(
        &mut self,
        idx: usize,
        ev: InputEvent,
        now: MonoTime,
        out: &mut Vec<PipelineAction>,
    ) {
        let pressed_to_release: Vec<HidUsage> = {
            let Some(inst) = self.instances.get_mut(idx) else {
                return;
            };
            match ev {
                InputEvent::EpochChanged { epoch } => {
                    self.discarded_stale_records = self
                        .discarded_stale_records
                        .saturating_add(inst.pending_packet.len() as u64);
                    inst.pending_packet.clear();
                    inst.discard_until_packet_end = false;
                    inst.epoch = epoch;
                    inst.pressed.iter().copied().collect()
                }
                InputEvent::Removed => {
                    self.discarded_stale_records = self
                        .discarded_stale_records
                        .saturating_add(inst.pending_packet.len() as u64);
                    inst.pending_packet.clear();
                    inst.discard_until_packet_end = false;
                    inst.removed = true;
                    inst.pressed.iter().copied().collect()
                }
            }
        };

        self.release_instance_keys(idx, &pressed_to_release, now, out);
    }

    fn handle_dropped_record<I: InputDevice>(
        &mut self,
        idx: usize,
        dev: &I,
        now: MonoTime,
        out: &mut Vec<PipelineAction>,
    ) {
        if let Some(inst) = self.instances.get_mut(idx) {
            self.discarded_stale_records = self
                .discarded_stale_records
                .saturating_add(inst.pending_packet.len() as u64);
            inst.pending_packet.clear();
            inst.discard_until_packet_end = true;
        }
        self.dropped_resyncs = self.dropped_resyncs.saturating_add(1);

        let mut reported = Vec::new();
        if dev.query_state(&mut reported).is_err() {
            return;
        }
        if reported.len() > MAX_PRESSED {
            reported.truncate(MAX_PRESSED);
            self.query_state_truncated = self.query_state_truncated.saturating_add(1);
        }
        let reported_set: BTreeSet<HidUsage> = reported.into_iter().collect();

        let missing: Vec<HidUsage> = self
            .instances
            .get(idx)
            .map(|inst| {
                inst.pressed
                    .iter()
                    .copied()
                    .filter(|u| !reported_set.contains(u))
                    .collect()
            })
            .unwrap_or_default();

        self.release_instance_keys(idx, &missing, now, out);
    }

    fn release_instance_keys(
        &mut self,
        idx: usize,
        usages: &[HidUsage],
        now: MonoTime,
        out: &mut Vec<PipelineAction>,
    ) {
        if usages.is_empty() {
            return;
        }
        let mut seat_zeroed = Vec::new();
        for &usage in usages {
            let removed = self
                .instances
                .get_mut(idx)
                .is_some_and(|inst| inst.pressed.remove(&usage));
            if !removed {
                continue;
            }
            if self
                .instances
                .get_mut(idx)
                .is_some_and(|inst| inst.fn_held.remove(&usage))
            {
                self.fn_refcount = self.fn_refcount.saturating_sub(1);
            }
            if let Some(count) = self.seat_pressed.get_mut(&usage) {
                if *count <= 1 {
                    self.seat_pressed.remove(&usage);
                    seat_zeroed.push(usage);
                } else {
                    *count -= 1;
                }
            }
        }

        let mods = self.current_mods();
        for usage in seat_zeroed {
            if self.is_reserved(usage) || self.keymap.layer_of(usage).is_some() {
                continue;
            }
            if let Some((_, named)) = self.keymap.pc_modifier(usage) {
                out.push(PipelineAction::KeyEvent {
                    instance: idx,
                    event: KeyEvent {
                        usage,
                        meaning: KeyMeaning::Named(named),
                        mods,
                        action: KeyAction::Release,
                        time: now,
                        synthetic: true,
                    },
                });
                continue;
            }
            if self.active_repeat.is_some_and(|rt| rt.usage == usage) {
                self.active_repeat = None;
            }
            self.long_press_timers.remove(&usage);
            if let Some(latched) = self.latched_normal.remove(&usage) {
                out.push(PipelineAction::KeyEvent {
                    instance: idx,
                    event: KeyEvent {
                        usage,
                        meaning: latched.meaning,
                        mods,
                        action: KeyAction::Release,
                        time: now,
                        synthetic: true,
                    },
                });
            }
        }
    }

    fn process_key_record(
        &mut self,
        idx: usize,
        record: InputRecord,
        out: &mut Vec<PipelineAction>,
    ) {
        let RecordBody::Key { usage, state } = record.body else {
            return;
        };
        if self.is_reserved(usage) {
            return;
        }

        match state {
            KeyState::Press => self.handle_press(idx, usage, record.time, out),
            KeyState::Release => self.handle_release(idx, usage, record.time, out),
        }
    }

    fn handle_press(
        &mut self,
        idx: usize,
        usage: HidUsage,
        time: MonoTime,
        out: &mut Vec<PipelineAction>,
    ) {
        let inserted = self
            .instances
            .get_mut(idx)
            .is_some_and(|inst| inst.pressed.insert(usage));
        if !inserted {
            return;
        }
        if self.keymap.layer_of(usage) == Some(LayerKey::Fn)
            && self
                .instances
                .get_mut(idx)
                .is_some_and(|inst| inst.fn_held.insert(usage))
        {
            self.fn_refcount = self.fn_refcount.saturating_add(1);
        }

        let count = self.seat_pressed.entry(usage).or_insert(0);
        *count = count.saturating_add(1);
        if *count > 1 {
            return;
        }

        // First seat-wide press (0 -> 1).
        if let Some(layer) = self.keymap.layer_of(usage) {
            match layer {
                LayerKey::Shift => {
                    self.shift = match self.shift {
                        LayerMode::Off => LayerMode::Latched,
                        LayerMode::Latched => LayerMode::Locked,
                        LayerMode::Locked | LayerMode::Held => LayerMode::Off,
                    };
                }
                LayerKey::Alpha => {
                    self.alpha = match self.alpha {
                        LayerMode::Off => LayerMode::Latched,
                        LayerMode::Latched => LayerMode::Locked,
                        LayerMode::Locked | LayerMode::Held => LayerMode::Off,
                    };
                }
                LayerKey::Fn => {}
            }
            return;
        }

        if let Some((_, named)) = self.keymap.pc_modifier(usage) {
            out.push(PipelineAction::KeyEvent {
                instance: idx,
                event: KeyEvent {
                    usage,
                    meaning: KeyMeaning::Named(named),
                    mods: self.current_mods(),
                    action: KeyAction::Press,
                    time,
                    synthetic: false,
                },
            });
            return;
        }

        // Normal key: look up before consuming latched layers.
        let layers = self.active_layer_mask();
        let pc_shift = (self.hid_modifiers() & ((1 << 1) | (1 << 5))) != 0;
        let entry = self.keymap.lookup(usage, layers, pc_shift).copied();

        if self.shift == LayerMode::Latched {
            self.shift = LayerMode::Off;
        }
        if self.alpha == LayerMode::Latched {
            self.alpha = LayerMode::Off;
        }

        // Any normal key press cancels previous key's repeat immediately (I06).
        self.active_repeat = None;

        if let Some(entry) = entry
            && let Some(meaning) = entry.meaning
        {
            self.latched_normal.insert(usage, LatchedKey { meaning });
            out.push(PipelineAction::KeyEvent {
                instance: idx,
                event: KeyEvent {
                    usage,
                    meaning,
                    mods: self.current_mods(),
                    action: KeyAction::Press,
                    time,
                    synthetic: false,
                },
            });

            match entry.timing {
                TimingKind::Repeat => {
                    if let Some(rp) = self.settings.repeat {
                        self.active_repeat = Some(RepeatTimer {
                            instance: idx,
                            usage,
                            meaning,
                            next_time: time.saturating_add_nanos(rp.delay_ns),
                            interval_ns: rp.interval_ns,
                        });
                    }
                }
                TimingKind::LongPress => {
                    self.long_press_timers.insert(
                        usage,
                        LongPressTimer {
                            instance: idx,
                            usage,
                            meaning,
                            fire_time: time
                                .saturating_add_nanos(self.settings.long_press.threshold_ns),
                            fired: false,
                        },
                    );
                }
                TimingKind::None => {}
            }
        }
    }

    fn handle_release(
        &mut self,
        idx: usize,
        usage: HidUsage,
        time: MonoTime,
        out: &mut Vec<PipelineAction>,
    ) {
        let removed = self
            .instances
            .get_mut(idx)
            .is_some_and(|inst| inst.pressed.remove(&usage));
        if !removed {
            return;
        }
        if self
            .instances
            .get_mut(idx)
            .is_some_and(|inst| inst.fn_held.remove(&usage))
        {
            self.fn_refcount = self.fn_refcount.saturating_sub(1);
        }

        let Some(count) = self.seat_pressed.get_mut(&usage) else {
            return;
        };
        if *count > 1 {
            *count -= 1;
            return;
        }
        self.seat_pressed.remove(&usage);

        // Last seat-wide release (1 -> 0).
        if self.keymap.layer_of(usage).is_some() {
            return;
        }

        if let Some((_, named)) = self.keymap.pc_modifier(usage) {
            out.push(PipelineAction::KeyEvent {
                instance: idx,
                event: KeyEvent {
                    usage,
                    meaning: KeyMeaning::Named(named),
                    mods: self.current_mods(),
                    action: KeyAction::Release,
                    time,
                    synthetic: false,
                },
            });
            return;
        }

        let mods = self.current_mods();

        // Deliver a repeat or long press planned no later than `time` BEFORE the
        // Release: planned times decide the order, not when the record is read.
        if let Some(rt) = self.active_repeat
            && rt.usage == usage
        {
            if time >= rt.next_time {
                let delta = u128::from(time.as_nanos() - rt.next_time.as_nanos());
                let interval = u128::from(rt.interval_ns);
                let steps = delta / interval;
                let last_u128 = u128::from(rt.next_time.as_nanos())
                    .saturating_add(steps.saturating_mul(interval));
                let last_time = MonoTime::from_nanos(u64::try_from(last_u128).unwrap_or(u64::MAX));
                self.coalesced_repeats = self
                    .coalesced_repeats
                    .saturating_add(u64::try_from(steps).unwrap_or(u64::MAX));
                out.push(PipelineAction::KeyEvent {
                    instance: rt.instance,
                    event: KeyEvent {
                        usage,
                        meaning: rt.meaning,
                        mods,
                        action: KeyAction::Repeat,
                        time: last_time,
                        synthetic: false,
                    },
                });
            }
            self.active_repeat = None;
        }

        if let Some(lp) = self.long_press_timers.remove(&usage)
            && !lp.fired
            && time >= lp.fire_time
        {
            out.push(PipelineAction::KeyEvent {
                instance: lp.instance,
                event: KeyEvent {
                    usage,
                    meaning: lp.meaning,
                    mods,
                    action: KeyAction::LongPress,
                    time: lp.fire_time,
                    synthetic: false,
                },
            });
        }

        if let Some(latched) = self.latched_normal.remove(&usage) {
            out.push(PipelineAction::KeyEvent {
                instance: idx,
                event: KeyEvent {
                    usage,
                    meaning: latched.meaning,
                    mods,
                    action: KeyAction::Release,
                    time,
                    synthetic: false,
                },
            });
        }
    }
}
