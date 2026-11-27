use crate::{ChannelDefinition, ChannelProfile, ChannelSource, RecordEvent};
use serialrender_protocol::Message;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const MAX_CHANNELS: usize = 64;
const SEQUENCE_WINDOW: u32 = 256;

/// Bit zero is the newest sequence; older sequences move toward higher bits.
#[derive(Debug, Default)]
struct SequenceBits([u64; 4]);
impl SequenceBits {
    fn contains(&self, age: u32) -> bool {
        self.0[age as usize / 64] & (1 << (age % 64)) != 0
    }
    fn insert(&mut self, age: u32) {
        self.0[age as usize / 64] |= 1 << (age % 64);
    }
    fn remove(&mut self, age: u32) {
        self.0[age as usize / 64] &= !(1 << (age % 64));
    }
    fn advance(&mut self, distance: u32) {
        if distance >= SEQUENCE_WINDOW {
            self.0 = [0; 4];
            return;
        }
        let words = distance as usize / 64;
        let bits = distance % 64;
        let previous = self.0;
        for index in 0..4 {
            self.0[index] = if index < words {
                0
            } else {
                (previous[index - words] << bits)
                    | if bits > 0 && index > words {
                        previous[index - words - 1] >> (64 - bits)
                    } else {
                        0
                    }
            };
        }
    }
}
#[derive(Debug, Default)]
struct SequenceTracker {
    newest: Option<u32>,
    seen: SequenceBits,
    /// Only gaps counted since the last clear can reduce the displayed total.
    pending: SequenceBits,
}
#[derive(Clone, Copy)]
enum SequencePlan {
    First,
    Advance(u32),
    Late(u32),
}
impl SequenceTracker {
    fn plan(&self, sequence: u32, channel_id: u16) -> Result<SequencePlan, String> {
        let Some(newest) = self.newest else {
            return Ok(SequencePlan::First);
        };
        let distance = sequence.wrapping_sub(newest);
        if distance > 0 && distance <= i32::MAX as u32 {
            return Ok(SequencePlan::Advance(distance));
        }
        let age = newest.wrapping_sub(sequence);
        if age >= SEQUENCE_WINDOW {
            return Err(format!(
                "batch sequence {sequence} is outside the {SEQUENCE_WINDOW}-batch reorder window on channel {channel_id}"
            ));
        }
        if self.seen.contains(age) {
            return Err(format!(
                "duplicate batch sequence {sequence} on channel {channel_id}"
            ));
        }
        Ok(SequencePlan::Late(age))
    }
    /// Commit only after all sample conflicts have been checked.
    fn commit(&mut self, sequence: u32, plan: SequencePlan, gaps: &mut u64) {
        match plan {
            SequencePlan::First => {
                self.newest = Some(sequence);
                self.seen.insert(0);
            }
            SequencePlan::Advance(distance) => {
                *gaps = gaps.saturating_add(u64::from(distance - 1));
                self.seen.advance(distance);
                self.pending.advance(distance);
                for age in 1..distance.min(SEQUENCE_WINDOW) {
                    self.pending.insert(age);
                }
                self.newest = Some(sequence);
                self.seen.insert(0);
            }
            SequencePlan::Late(age) => {
                self.seen.insert(age);
                if self.pending.contains(age) {
                    self.pending.remove(age);
                    *gaps = gaps.saturating_sub(1);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockKind {
    Device,
    HostArrival,
}
impl std::fmt::Display for ClockKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Device => "device time",
            Self::HostArrival => "PC arrival time",
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub time_us: u64,
    pub value: f64,
}
#[derive(Debug)]
pub struct ChannelState {
    pub source: ChannelSource,
    pub name: String,
    pub unit: String,
    pub samples: VecDeque<Sample>,
    /// Latest subscription acknowledgement from firmware, if available.
    pub enabled: Option<bool>,
    sequence: SequenceTracker,
    last_time_us: Option<u64>,
    wire_metadata: Option<(String, String)>,
    seen: bool,
}
impl ChannelState {
    fn new(source: ChannelSource, enabled: Option<bool>) -> Self {
        let name = match &source {
            ChannelSource::Native { channel_id } => format!("Channel {channel_id}"),
            ChannelSource::Property { property } => property.clone(),
        };
        Self {
            source,
            name,
            unit: String::new(),
            samples: VecDeque::new(),
            enabled,
            sequence: SequenceTracker::default(),
            last_time_us: None,
            wire_metadata: None,
            seen: false,
        }
    }
}
#[derive(Debug)]
pub struct Session {
    pub device_name: Option<String>,
    pub session_id: Option<u32>,
    pub channels: BTreeMap<u16, ChannelState>,
    pub clock_kind: ClockKind,
    /// Missing native batches. Late batches within the reorder window correct this count.
    pub gaps: u64,
    /// Accepted unique samples, including samples older than retained history.
    pub received_samples: u64,
    /// Samples deliberately consumed without storage through `skip_native`.
    pub dropped_samples: u64,
    pub reordered_batches: u64,
    /// Latest device transfer capabilities and selected mode.
    pub transfer: Option<Message>,
    capacity: usize,
    observed_ids: BTreeMap<String, u16>,
    pending_enabled: BTreeMap<u16, bool>,
    profile: ChannelProfile,
}
pub(crate) fn validate_observed(values: &[(String, f64)]) -> Result<(), String> {
    if values.is_empty() || values.len() > MAX_CHANNELS {
        return Err(format!("an observation needs 1..={MAX_CHANNELS} values"));
    }
    let mut names = BTreeSet::new();
    for (name, value) in values {
        if name.is_empty() || name.len() > 320 || name.chars().any(char::is_control) {
            return Err("channel names need 1..=320 UTF-8 bytes and no control characters".into());
        }
        if !names.insert(name) {
            return Err(format!("duplicate observed channel: {name}"));
        }
        if !value.is_finite() {
            return Err(format!("non-finite sample on {name}"));
        }
    }
    Ok(())
}
impl Session {
    pub fn new(capacity_per_channel: usize) -> Self {
        Self {
            device_name: None,
            session_id: None,
            channels: BTreeMap::new(),
            clock_kind: ClockKind::Device,
            gaps: 0,
            received_samples: 0,
            dropped_samples: 0,
            reordered_batches: 0,
            transfer: None,
            capacity: capacity_per_channel.max(1),
            observed_ids: BTreeMap::new(),
            pending_enabled: BTreeMap::new(),
            profile: ChannelProfile::default(),
        }
    }
    fn reset(&mut self, clock: ClockKind) {
        self.channels.clear();
        self.observed_ids.clear();
        self.pending_enabled.clear();
        self.gaps = 0;
        self.received_samples = 0;
        self.dropped_samples = 0;
        self.reordered_batches = 0;
        self.session_id = None;
        self.transfer = None;
        self.device_name = None;
        self.clock_kind = clock;
        self.seed_configured();
    }
    pub fn profile(&self) -> &ChannelProfile {
        &self.profile
    }

    pub fn source(&self, id: u16) -> Option<&ChannelSource> {
        self.channels.get(&id).map(|channel| &channel.source)
    }

    pub fn manual_definition(&self, id: u16) -> Option<&ChannelDefinition> {
        self.source(id)
            .and_then(|source| self.profile.definition(source))
    }

    /// Validate before mutation, preserve histories for unchanged source bindings,
    /// and create empty configured channels without inventing device metadata.
    pub fn configure(&mut self, profile: ChannelProfile) -> Result<(), String> {
        profile.validate()?;
        if let Some(kind) = profile.clock_kind() {
            if kind != self.clock_kind {
                self.profile = profile;
                self.reset(kind);
                return Ok(());
            }
        }
        let keep = |channel: &ChannelState| {
            profile.definition(&channel.source).is_some() || (profile.auto_discover && channel.seen)
        };
        let mut sources: BTreeSet<_> = self
            .channels
            .values()
            .filter(|channel| keep(channel))
            .map(|channel| channel.source.clone())
            .collect();
        sources.extend(
            profile
                .channels
                .iter()
                .map(|channel| channel.source.clone()),
        );
        let pending = self
            .pending_enabled
            .keys()
            .filter(|&&id| {
                let source = ChannelSource::Native { channel_id: id };
                profile.accepts(&source) && !sources.contains(&source)
            })
            .count();
        if sources.len() + pending > MAX_CHANNELS {
            return Err(format!(
                "configured and discovered channels exceed the {MAX_CHANNELS}-channel limit"
            ));
        }
        self.channels.retain(|_, channel| keep(channel));
        self.observed_ids
            .retain(|_, id| self.channels.contains_key(id));
        self.pending_enabled
            .retain(|&id, _| profile.accepts(&ChannelSource::Native { channel_id: id }));
        self.profile = profile;
        self.seed_configured();
        self.refresh_labels();
        Ok(())
    }

    fn seed_configured(&mut self) {
        for definition in self.profile.channels.clone() {
            let id = match &definition.source {
                ChannelSource::Native { channel_id } => *channel_id,
                ChannelSource::Property { property } => {
                    if let Some(id) = self.observed_ids.get(property) {
                        *id
                    } else {
                        let id = self.free_property_id();
                        self.observed_ids.insert(property.clone(), id);
                        id
                    }
                }
            };
            self.channels.entry(id).or_insert_with(|| {
                ChannelState::new(definition.source, self.pending_enabled.remove(&id))
            });
        }
        self.refresh_labels();
    }

    fn free_property_id(&self) -> u16 {
        (0..=u16::MAX)
            .find(|id| !self.channels.contains_key(id))
            .expect("bounded channel count")
    }

    fn refresh_labels(&mut self) {
        for channel in self.channels.values_mut() {
            if let Some(definition) = self.profile.definition(&channel.source) {
                channel.name.clone_from(&definition.name);
                channel.unit.clone_from(&definition.unit);
            } else if let Some((name, unit)) = &channel.wire_metadata {
                channel.name.clone_from(name);
                channel.unit.clone_from(unit);
            } else {
                channel.name = match &channel.source {
                    ChannelSource::Native { channel_id } => format!("Channel {channel_id}"),
                    ChannelSource::Property { property } => property.clone(),
                };
                channel.unit.clear();
            }
        }
    }

    fn ensure_input(&self, clock: ClockKind) -> Result<(), String> {
        if self
            .profile
            .clock_kind()
            .is_some_and(|configured| configured != clock)
        {
            return Err("incoming format does not match the channel profile; use native IDs or Packet Device properties consistently".into());
        }
        Ok(())
    }
    pub fn clear_history(&mut self) {
        for channel in self.channels.values_mut() {
            channel.samples.clear();
            channel.sequence.pending = SequenceBits::default();
        }
        self.received_samples = 0;
        self.dropped_samples = 0;
        self.reordered_batches = 0;
        self.gaps = 0;
    }
    pub fn channel_id(&self, name: &str) -> Option<u16> {
        if self.clock_kind == ClockKind::HostArrival {
            return self.observed_ids.get(name).copied();
        }
        self.channels
            .iter()
            .find_map(|(id, c)| (c.name == name).then_some(*id))
    }
    pub fn apply(&mut self, event: &RecordEvent) -> Result<(), String> {
        match event {
            RecordEvent::ChannelProfile(profile) => self.configure(profile.clone()),
            RecordEvent::Device(message) => self.ingest(message.clone()),
            RecordEvent::Observed { time_us, values } => self.observe(*time_us, values.clone()),
            RecordEvent::SkippedNative {
                channel_id,
                sequence,
                count,
            } => self.skip_batch(*channel_id, *sequence, *count),
        }
    }
    /// Seed a new recording with native metadata, never synthetic history.
    /// Generic observations carry channel names in every packet.
    pub fn snapshot_events(&self) -> Vec<RecordEvent> {
        let mut events = Vec::new();
        if self.profile != ChannelProfile::default() {
            events.push(RecordEvent::ChannelProfile(self.profile.clone()));
        }
        if self.clock_kind == ClockKind::HostArrival {
            return events;
        }
        if let Some(session_id) = self.session_id {
            events.push(RecordEvent::Device(Message::Hello {
                session_id,
                name: self
                    .device_name
                    .clone()
                    .unwrap_or_else(|| "Unidentified device".into()),
            }));
        }
        if let Some(transfer) = &self.transfer {
            events.push(RecordEvent::Device(transfer.clone()));
        }
        events.extend(self.channels.iter().filter_map(|(&id, c)| {
            c.wire_metadata.as_ref().map(|(name, unit)| {
                RecordEvent::Device(Message::Channel {
                    id,
                    name: name.clone(),
                    unit: unit.clone(),
                })
            })
        }));
        events.extend(self.channels.iter().filter_map(|(&channel_id, channel)| {
            channel.enabled.map(|enabled| {
                RecordEvent::Device(Message::Subscription {
                    channel_id,
                    enabled,
                })
            })
        }));
        events.extend(self.pending_enabled.iter().map(|(&channel_id, &enabled)| {
            RecordEvent::Device(Message::Subscription {
                channel_id,
                enabled,
            })
        }));
        events
    }
    /// Discover channels atomically from a decoded scalar/vector packet.
    pub fn observe(&mut self, time_us: u64, mut values: Vec<(String, f64)>) -> Result<(), String> {
        validate_observed(&values)?;
        self.ensure_input(ClockKind::HostArrival)?;
        values.retain(|(property, _)| {
            self.profile.accepts(&ChannelSource::Property {
                property: property.clone(),
            })
        });
        if values.is_empty() {
            return Ok(());
        }
        let current = self.clock_kind == ClockKind::HostArrival;
        let new_count = values
            .iter()
            .filter(|(name, _)| !current || !self.observed_ids.contains_key(name))
            .count();
        if (if current { self.channels.len() } else { 0 }) + new_count > MAX_CHANNELS {
            return Err(format!("maximum {MAX_CHANNELS} channels reached"));
        }
        if current {
            for (name, _) in &values {
                if let Some(id) = self.observed_ids.get(name) {
                    if self.channels[id]
                        .last_time_us
                        .is_some_and(|last| time_us <= last)
                    {
                        return Err(format!("non-increasing arrival timestamp on {name}"));
                    }
                }
            }
        }
        if !current {
            self.reset(ClockKind::HostArrival);
        }
        if self.device_name.is_none() {
            self.device_name = Some("Packet Device".into());
            self.session_id = Some(0);
        }
        for (name, value) in values {
            let id = if let Some(id) = self.observed_ids.get(&name) {
                *id
            } else {
                let id = self.free_property_id();
                self.observed_ids.insert(name.clone(), id);
                self.channels.insert(
                    id,
                    ChannelState::new(ChannelSource::Property { property: name }, None),
                );
                id
            };
            let channel = self.channels.get_mut(&id).expect("registered channel");
            channel.seen = true;
            push_sample(channel, self.capacity, Sample { time_us, value });
            self.received_samples += 1;
        }
        Ok(())
    }
    /// Unknown native IDs are plotted immediately; descriptions refine provisional labels.
    pub fn ingest(&mut self, message: Message) -> Result<(), String> {
        self.ingest_native(message)
    }
    /// Drain intentionally ignored telemetry while still tracking received sequences.
    /// Metadata and subscription acknowledgements continue to apply during a pause.
    pub fn skip_native(&mut self, message: &Message) -> Result<(), String> {
        if let Message::Samples {
            channel_id,
            sequence,
            values,
            ..
        } = message
        {
            serialrender_protocol::validate(message).map_err(|e| e.to_string())?;
            self.skip_batch(*channel_id, *sequence, values.len() as u16)
        } else {
            self.ingest(message.clone())
        }
    }
    /// Replay or record an intentional drop without retaining the sample payload.
    pub fn skip_batch(&mut self, channel_id: u16, sequence: u32, count: u16) -> Result<(), String> {
        if count == 0 || usize::from(count) > serialrender_protocol::MAX_SAMPLES {
            return Err(format!(
                "skipped batch needs 1..={} samples",
                serialrender_protocol::MAX_SAMPLES
            ));
        }
        self.ensure_input(ClockKind::Device)?;
        if !self.profile.accepts(&ChannelSource::Native { channel_id }) {
            return Ok(());
        }
        if self.clock_kind == ClockKind::HostArrival {
            self.reset(ClockKind::Device);
        }
        self.check_channel_capacity(channel_id)?;
        let plan = self
            .channels
            .get(&channel_id)
            .map_or(Ok(SequencePlan::First), |channel| {
                channel.sequence.plan(sequence, channel_id)
            })?;
        let channel = self.channels.entry(channel_id).or_insert_with(|| {
            ChannelState::new(
                ChannelSource::Native { channel_id },
                self.pending_enabled.remove(&channel_id),
            )
        });
        channel.seen = true;
        channel.sequence.commit(sequence, plan, &mut self.gaps);
        if matches!(plan, SequencePlan::Late(_)) {
            self.reordered_batches = self.reordered_batches.saturating_add(1);
        }
        self.dropped_samples = self.dropped_samples.saturating_add(u64::from(count));
        Ok(())
    }
    fn check_channel_capacity(&self, id: u16) -> Result<(), String> {
        if !self.channels.contains_key(&id)
            && !self.pending_enabled.contains_key(&id)
            && self.channels.len() + self.pending_enabled.len() >= MAX_CHANNELS
        {
            return Err(format!("maximum {MAX_CHANNELS} channels reached"));
        }
        Ok(())
    }
    fn ingest_native(&mut self, message: Message) -> Result<(), String> {
        serialrender_protocol::validate(&message).map_err(|e| e.to_string())?;
        self.ensure_input(ClockKind::Device)?;
        let source = match &message {
            Message::Channel { id, .. } => Some(ChannelSource::Native { channel_id: *id }),
            Message::Samples { channel_id, .. } | Message::Subscription { channel_id, .. } => {
                Some(ChannelSource::Native {
                    channel_id: *channel_id,
                })
            }
            _ => None,
        };
        if source
            .as_ref()
            .is_some_and(|source| !self.profile.accepts(source))
        {
            return Ok(());
        }
        if self.clock_kind == ClockKind::HostArrival {
            self.reset(ClockKind::Device);
        }
        match message {
            message @ Message::Transfer { .. } => self.transfer = Some(message),
            Message::Hello { session_id, name } => {
                if self
                    .session_id
                    .is_some_and(|previous| previous != session_id)
                {
                    self.reset(ClockKind::Device);
                }
                self.session_id = Some(session_id);
                self.device_name = Some(name);
            }
            Message::Channel { id, name, unit } => {
                if let Some(c) = self.channels.get_mut(&id) {
                    if c.wire_metadata
                        .as_ref()
                        .is_some_and(|(previous_name, previous_unit)| {
                            previous_name != &name || previous_unit != &unit
                        })
                    {
                        return Err(format!("channel {id} changed within the same session"));
                    }
                    c.wire_metadata = Some((name, unit));
                    c.seen = true;
                } else {
                    self.check_channel_capacity(id)?;
                    let mut channel = ChannelState::new(
                        ChannelSource::Native { channel_id: id },
                        self.pending_enabled.remove(&id),
                    );
                    channel.wire_metadata = Some((name, unit));
                    channel.seen = true;
                    self.channels.insert(id, channel);
                }
                self.refresh_labels();
            }
            Message::Subscription {
                channel_id,
                enabled,
            } => {
                self.check_channel_capacity(channel_id)?;
                if let Some(channel) = self.channels.get_mut(&channel_id) {
                    channel.enabled = Some(enabled);
                    channel.seen = true;
                } else {
                    self.pending_enabled.insert(channel_id, enabled);
                }
            }
            Message::Samples {
                sequence,
                channel_id,
                start_us,
                interval_us,
                values,
            } => {
                self.check_channel_capacity(channel_id)?;
                let plan = if let Some(channel) = self.channels.get(&channel_id) {
                    let plan = channel.sequence.plan(sequence, channel_id)?;
                    validate_sample_conflicts(channel, channel_id, start_us, interval_us, &values)?;
                    plan
                } else {
                    SequencePlan::First
                };
                if !self.channels.contains_key(&channel_id) {
                    self.channels.insert(
                        channel_id,
                        ChannelState::new(
                            ChannelSource::Native { channel_id },
                            self.pending_enabled.remove(&channel_id),
                        ),
                    );
                }
                let c = self
                    .channels
                    .get_mut(&channel_id)
                    .expect("registered channel");
                c.seen = true;
                c.sequence.commit(sequence, plan, &mut self.gaps);
                if matches!(plan, SequencePlan::Late(_))
                    || c.last_time_us.is_some_and(|last| start_us < last)
                {
                    self.reordered_batches = self.reordered_batches.saturating_add(1);
                }
                let end_us = start_us + (values.len() - 1) as u64 * u64::from(interval_us);
                c.last_time_us = Some(c.last_time_us.map_or(end_us, |last| last.max(end_us)));
                let added = insert_samples(c, self.capacity, start_us, interval_us, values);
                self.received_samples = self.received_samples.saturating_add(added as u64);
            }
        }
        Ok(())
    }
}
fn push_sample(channel: &mut ChannelState, capacity: usize, sample: Sample) {
    channel.last_time_us = Some(sample.time_us);
    if channel.samples.len() == capacity {
        channel.samples.pop_front();
    }
    channel.samples.push_back(sample);
}

fn validate_sample_conflicts(
    channel: &ChannelState,
    channel_id: u16,
    start_us: u64,
    interval_us: u32,
    values: &[f32],
) -> Result<(), String> {
    if channel
        .samples
        .back()
        .is_none_or(|last| start_us > last.time_us)
    {
        return Ok(());
    }
    for (index, &value) in values.iter().enumerate() {
        let time_us = start_us + index as u64 * u64::from(interval_us);
        if let Ok(existing) = channel
            .samples
            .binary_search_by_key(&time_us, |s| s.time_us)
        {
            if channel.samples[existing].value != f64::from(value) {
                return Err(format!(
                    "conflicting value at timestamp {time_us} us on channel {channel_id}"
                ));
            }
        }
    }
    Ok(())
}

/// Append ordinary traffic without allocating; merge a late batch in timestamp order.
fn insert_samples(
    channel: &mut ChannelState,
    capacity: usize,
    start_us: u64,
    interval_us: u32,
    values: Vec<f32>,
) -> usize {
    let samples = values.into_iter().enumerate().map(|(index, value)| Sample {
        time_us: start_us + index as u64 * u64::from(interval_us),
        value: f64::from(value),
    });
    if channel
        .samples
        .back()
        .is_none_or(|last| start_us > last.time_us)
    {
        let count = samples.len();
        for sample in samples {
            retain_sample(&mut channel.samples, capacity, sample);
        }
        return count;
    }
    let mut incoming = samples.peekable();
    let mut previous = std::mem::take(&mut channel.samples).into_iter().peekable();
    let mut merged = VecDeque::with_capacity(capacity.min(previous.len() + incoming.len()));
    let mut added = 0;
    while let Some(&sample) = incoming.peek() {
        match previous.peek() {
            Some(old) if old.time_us < sample.time_us => {
                retain_sample(
                    &mut merged,
                    capacity,
                    previous.next().expect("peeked sample"),
                );
            }
            Some(old) if old.time_us == sample.time_us => {
                // Conflicting values have already been rejected atomically.
                retain_sample(
                    &mut merged,
                    capacity,
                    previous.next().expect("peeked sample"),
                );
                incoming.next();
            }
            _ => {
                retain_sample(&mut merged, capacity, sample);
                incoming.next();
                added += 1;
            }
        }
    }
    for sample in previous {
        retain_sample(&mut merged, capacity, sample);
    }
    channel.samples = merged;
    added
}
fn retain_sample(samples: &mut VecDeque<Sample>, capacity: usize, sample: Sample) {
    if samples.len() == capacity {
        samples.pop_front();
    }
    samples.push_back(sample);
}
