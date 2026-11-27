use crate::logging::{DataLog, LogFormat};
use serde::{Deserialize, Serialize};
use serialrender_core::scan::{ScanBuffer, ScanConfig};
use serialrender_core::{
    analysis, replay_events, ChannelDefinition, ChannelProfile, ChannelSource, ClockKind,
    RecordEvent, Sample, Session,
};
use serialrender_protocol::Message;
use serialrender_transport::{Command, Config, Connection, Event};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

pub const HISTORY: usize = 20_000;
pub const COLORS: [(f64, f64, f64); 8] = [
    (0.25, 0.86, 0.76),
    (0.99, 0.67, 0.33),
    (0.65, 0.60, 0.99),
    (0.38, 0.72, 0.99),
    (0.98, 0.43, 0.57),
    (0.73, 0.84, 0.35),
    (0.90, 0.60, 0.88),
    (0.73, 0.80, 0.88),
];

#[derive(Clone, Copy, PartialEq)]
pub enum PointerTool {
    Pan,
    CursorA,
    CursorB,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelProfileFile {
    format: String,
    version: u8,
    profile: ChannelProfile,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScanConfigFile {
    format: String,
    version: u8,
    config: ScanConfig,
}

type LoadedRecording = (Session, Option<ScanBuffer>, String, Option<String>);

pub struct State {
    pub session: Session,
    pub connection: Option<Connection>,
    pub demo: bool,
    pub running: bool,
    pub source: String,
    pub notice: String,
    pub logs: VecDeque<String>,
    pub visibility: BTreeMap<u16, bool>,
    pub generic_dropped_samples: u64,
    pub compression_auto: bool,
    pub selected: Option<u16>,
    pub follow: bool,
    pub start_s: f64,
    pub span_s: f64,
    pub stacked: bool,
    pub manual_y: Option<(f64, f64)>,
    pub cursors: [Option<f64>; 2],
    pub pointer_tool: PointerTool,
    pub pointer_fraction: f64,
    pub drag_start_s: f64,
    pub fs_text: String,
    pub statistics: Option<analysis::Statistics>,
    pub spectrum: Option<analysis::Spectrum>,
    pub analysis_notice: String,
    pub scan: Option<ScanBuffer>,
    pub scan_notice: String,
    pub recording_path: Option<String>,
    recording: Option<DataLog<BufWriter<File>>>,
    last_logging_status: String,
    loading: Option<Receiver<Result<LoadedRecording, String>>>,
    clock: Instant,
    next_demo_us: u64,
    demo_sequence: u32,
    last_describe: Instant,
    last_analysis: Instant,
    last_flush: Instant,
    default_enabled: bool,
    subscriptions_synced: bool,
    live_profile: ChannelProfile,
    preview_mode: bool,
    native_seen: bool,
    pending_subscriptions: VecDeque<Command>,
    observed_native_channels: BTreeSet<u16>,
}

impl State {
    pub fn new() -> Self {
        Self {
            session: Session::new(HISTORY),
            connection: None,
            demo: false,
            running: false,
            source: "Disconnected".into(),
            notice: "Connect a serial port or start Demo.".into(),
            logs: VecDeque::new(),
            visibility: BTreeMap::new(),
            generic_dropped_samples: 0,
            compression_auto: true,
            selected: None,
            follow: true,
            start_s: 0.0,
            span_s: 10.0,
            stacked: true,
            manual_y: None,
            cursors: [None, None],
            pointer_tool: PointerTool::Pan,
            pointer_fraction: 0.5,
            drag_start_s: 0.0,
            fs_text: String::new(),
            statistics: None,
            spectrum: None,
            analysis_notice: "Waiting for samples.".into(),
            scan: None,
            scan_notice: "Configure a timestamp-to-trace mapping to start scan views.".into(),
            recording_path: None,
            recording: None,
            last_logging_status: "Logging stopped. Choose a new file and start logging.".into(),
            loading: None,
            clock: Instant::now(),
            next_demo_us: 0,
            demo_sequence: 0,
            last_describe: Instant::now(),
            last_analysis: Instant::now(),
            last_flush: Instant::now(),
            default_enabled: true,
            subscriptions_synced: false,
            live_profile: ChannelProfile::default(),
            preview_mode: false,
            native_seen: false,
            pending_subscriptions: VecDeque::new(),
            observed_native_channels: BTreeSet::new(),
        }
    }

    pub fn log(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.notice.clone_from(&text);
        if self.logs.back() != Some(&text) {
            if self.logs.len() == 200 {
                self.logs.pop_front();
            }
            self.logs.push_back(text);
        }
    }

    pub fn stop_recording(&mut self) {
        if let Some(mut recorder) = self.recording.take() {
            match recorder.flush() {
                Ok(()) => {
                    self.last_logging_status = recorder.summary("SAVED");
                    self.log(format!(
                        "Data log saved: {}",
                        self.recording_path.as_deref().unwrap_or("")
                    ));
                }
                Err(error) => {
                    self.last_logging_status = format!(
                        "{}\nFlush failed: {error}. The file may be incomplete.",
                        recorder.summary("FAILED")
                    );
                    self.log(self.last_logging_status.clone());
                }
            }
        }
        self.recording_path = None;
    }

    pub fn is_logging(&self) -> bool {
        self.recording.is_some()
    }

    pub fn can_log(&self) -> bool {
        self.connection.is_some() || self.demo
    }

    pub fn logging_status(&self) -> String {
        self.recording
            .as_ref()
            .map(|recorder| recorder.summary("LOGGING"))
            .unwrap_or_else(|| self.last_logging_status.clone())
    }

    fn fail_recording(&mut self, error: impl std::fmt::Display) {
        if let Some(recorder) = self.recording.take() {
            self.last_logging_status = format!(
                "{}\nWrite failed: {error}. The file may be incomplete.",
                recorder.summary("FAILED")
            );
            self.recording_path = None;
            self.log(self.last_logging_status.clone());
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_recording();
        if let Some(connection) = self.connection.take() {
            let _ = connection.commands.try_send(Command::Shutdown);
            drop(connection);
        }
        self.running = false;
        self.demo = false;
        self.pending_subscriptions.clear();
        self.subscriptions_synced = false;
        self.native_seen = false;
        self.observed_native_channels.clear();
    }

    fn reset(&mut self) {
        self.shutdown();
        self.loading = None;
        self.clear_scan();
        self.session = Session::new(HISTORY);
        self.visibility.clear();
        self.generic_dropped_samples = 0;
        self.selected = None;
        self.follow = true;
        self.start_s = 0.0;
        self.cursors = [None, None];
        self.statistics = None;
        self.spectrum = None;
        self.fs_text.clear();
        self.manual_y = None;
        self.span_s = 10.0;
        self.default_enabled = true;
        self.subscriptions_synced = false;
        self.preview_mode = false;
    }

    pub fn connect(&mut self, mut config: Config) {
        config.port = config.port.trim().into();
        if let Err(error) = config.validate() {
            self.log(error);
            return;
        }
        let source = format!("{} / {}", config.port, config.line_description());
        self.prepare_connection();
        match serialrender_transport::spawn(config) {
            Ok(connection) => {
                self.connection = Some(connection);
                self.command(Command::Compression(self.compression_auto));
                self.source = source;
                self.last_describe = Instant::now();
                self.running = true;
                self.log(if self.live_profile.auto_discover {
                    "Connected. Using configured channels and discovering additional input."
                } else {
                    "Connected. Waiting for data matching the configured channels."
                });
            }
            Err(error) => {
                self.source = "Disconnected".into();
                self.log(format!("Connection failed: {error}"));
            }
        }
    }

    fn prepare_connection(&mut self) {
        self.reset();
        self.session
            .configure(self.live_profile.clone())
            .expect("stored channel profile was validated");
        self.restore_visibility(&[]);
    }

    pub fn demo(&mut self) {
        self.reset();
        self.demo = true;
        self.preview_mode = true;
        self.running = true;
        self.source = "DEMO / 100 samples/s".into();
        self.clock = Instant::now();
        self.next_demo_us = 0;
        self.demo_sequence = 0;
        self.accept(RecordEvent::Device(Message::Hello {
            session_id: 1,
            name: "Demo generator".into(),
        }));
        for (id, name) in ["Sine 5 Hz", "Cosine 2 Hz", "Triangle 1 Hz"]
            .into_iter()
            .enumerate()
        {
            self.accept(RecordEvent::Device(Message::Channel {
                id: id as u16,
                name: name.into(),
                unit: "V".into(),
            }));
        }
        self.log("Demo started. Scroll to zoom, drag to pan, or place two cursors.");
    }

    pub fn channel_profile(&self) -> &ChannelProfile {
        &self.live_profile
    }

    pub fn editable_definition(&self, id: u16) -> Option<ChannelDefinition> {
        let channel = self.session.channels.get(&id)?;
        Some(ChannelDefinition {
            source: channel.source.clone(),
            name: channel.name.clone(),
            unit: channel.unit.clone(),
            enabled: self.visibility.get(&id).copied().unwrap_or(true),
        })
    }

    pub fn add_or_update_channel(&mut self, definition: ChannelDefinition) -> Result<(), String> {
        let mut profile = self.live_profile.clone();
        if let Some(existing) = profile
            .channels
            .iter_mut()
            .find(|item| item.source == definition.source)
        {
            *existing = definition;
        } else {
            profile.channels.push(definition);
        }
        self.apply_channel_profile(profile)
    }

    pub fn remove_manual_channel(&mut self, source: &ChannelSource) -> Result<(), String> {
        let mut profile = self.live_profile.clone();
        let before = profile.channels.len();
        profile.channels.retain(|item| &item.source != source);
        if profile.channels.len() == before {
            return Err("This channel has no manual definition to remove.".into());
        }
        self.apply_channel_profile(profile)
    }

    pub fn set_auto_discovery(&mut self, enabled: bool) -> Result<(), String> {
        if self.live_profile.auto_discover == enabled {
            return Ok(());
        }
        let mut profile = self.live_profile.clone();
        profile.auto_discover = enabled;
        self.apply_channel_profile(profile)
    }

    fn restore_visibility(&mut self, previous: &[(ChannelSource, bool)]) {
        self.visibility = self
            .session
            .channels
            .iter()
            .map(|(&id, channel)| {
                let enabled = self
                    .session
                    .manual_definition(id)
                    .map(|definition| definition.enabled)
                    .or_else(|| {
                        previous
                            .iter()
                            .find(|(source, _)| source == &channel.source)
                            .map(|(_, enabled)| *enabled)
                    })
                    .unwrap_or(self.default_enabled);
                (id, enabled)
            })
            .collect();
    }

    fn apply_channel_profile(&mut self, profile: ChannelProfile) -> Result<(), String> {
        profile.validate()?;
        if !self.preview_mode
            && profile
                .clock_kind()
                .is_some_and(|kind| kind != self.session.clock_kind)
            && (self.recording.is_some()
                || (self.connection.is_some()
                    && (self.native_seen || self.session.session_id.is_some())))
        {
            return Err("Disconnect before switching between native channel IDs and Packet Device properties.".into());
        }
        let previous: Vec<_> = self
            .session
            .channels
            .iter()
            .filter_map(|(&id, channel)| {
                self.visibility
                    .get(&id)
                    .map(|enabled| (channel.source.clone(), *enabled))
            })
            .collect();
        let old_identity = (self.session.session_id, self.session.clock_kind);
        let had_samples = self.session.received_samples > 0;
        if self.preview_mode {
            // Editing the live setup leaves demo/replay. Their metadata must not
            // become the identity or retained measurements of the real device.
            let mut session = Session::new(HISTORY);
            session.configure(profile.clone())?;
            self.reset();
            self.session = session;
            self.source = "Channel setup / waiting for connection".into();
            self.restore_visibility(&[]);
        } else {
            self.session.configure(profile.clone())?;
            self.restore_visibility(&previous);
        }
        self.live_profile = profile.clone();
        self.subscriptions_synced = false;
        self.pending_subscriptions.clear();
        self.sync_channels(old_identity, had_samples);
        self.record(&RecordEvent::ChannelProfile(profile));
        self.log(if self.connection.is_some() {
            "Channel setup updated. Device subscriptions are being synchronized."
        } else {
            "Channel setup ready. Connect a device to receive matching data."
        });
        Ok(())
    }

    pub fn save_channel_profile(&mut self, path: &str) -> Result<(), String> {
        self.live_profile.validate()?;
        let file = ChannelProfileFile {
            format: "serialrender-channels".into(),
            version: 1,
            profile: self.live_profile.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&file).map_err(|error| error.to_string())?;
        if bytes.len() + 1 > 65_536 {
            bytes = serde_json::to_vec(&file).map_err(|error| error.to_string())?;
        }
        if bytes.len() + 1 > 65_536 {
            return Err("Channel setup exceeds the 64 KiB size limit.".into());
        }
        bytes.push(b'\n');
        let mut output = create_file(path).map_err(|error| error.to_string())?;
        output
            .write_all(&bytes)
            .and_then(|()| output.flush())
            .map_err(|error| error.to_string())?;
        self.log(format!("Channel setup saved: {}", path.trim()));
        Ok(())
    }

    pub fn load_channel_profile(&mut self, path: &str) -> Result<(), String> {
        let mut bytes = Vec::new();
        File::open(path.trim())
            .map_err(|error| error.to_string())?
            .take(65_537)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > 65_536 {
            return Err("Channel setup exceeds the 64 KiB size limit.".into());
        }
        let file: ChannelProfileFile =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if file.format != "serialrender-channels" || file.version != 1 {
            return Err("Unsupported channel setup file format or version.".into());
        }
        self.apply_channel_profile(file.profile)?;
        self.log(format!("Channel setup loaded: {}", path.trim()));
        Ok(())
    }

    fn persist_manual_enabled(&mut self) {
        if self.preview_mode {
            return;
        }
        let mut profile = self.live_profile.clone();
        for definition in &mut profile.channels {
            if let Some((&id, _)) = self
                .session
                .channels
                .iter()
                .find(|(_, channel)| channel.source == definition.source)
            {
                if let Some(enabled) = self.visibility.get(&id) {
                    definition.enabled = *enabled;
                }
            }
        }
        if profile != self.live_profile {
            if let Err(error) = self.session.configure(profile.clone()) {
                self.log(error);
                return;
            }
            self.live_profile = profile.clone();
            self.record(&RecordEvent::ChannelProfile(profile));
        }
    }

    fn subscription_plan(&self) -> VecDeque<Command> {
        let base = self.session.profile().auto_discover && self.default_enabled;
        let mut commands = VecDeque::from([Command::SetAllChannels(base)]);
        for (&id, channel) in &self.session.channels {
            if matches!(channel.source, ChannelSource::Native { .. }) {
                let enabled = self
                    .visibility
                    .get(&id)
                    .copied()
                    .unwrap_or(self.default_enabled);
                if enabled != base {
                    commands.push_back(Command::SetChannel {
                        channel_id: id,
                        enabled,
                    });
                }
            }
        }
        commands
    }

    fn queue_channel_subscription(&mut self, id: u16, enabled: bool) {
        if !self.native_seen || self.preview_mode {
            return;
        }
        self.pending_subscriptions.retain(|command| !matches!(command, Command::SetChannel { channel_id, .. } if *channel_id == id));
        self.pending_subscriptions.push_back(Command::SetChannel {
            channel_id: id,
            enabled,
        });
    }

    fn flush_subscriptions(&mut self) {
        if self.connection.is_none() || !self.native_seen {
            return;
        }
        for _ in 0..4 {
            let Some(command) = self.pending_subscriptions.front().cloned() else {
                break;
            };
            if !self.command(command) {
                break;
            }
            self.pending_subscriptions.pop_front();
        }
    }

    pub fn command(&mut self, command: Command) -> bool {
        if let Some(connection) = &self.connection {
            if let Err(error) = connection.commands.try_send(command) {
                self.log(format!("Command queue: {error}"));
                return false;
            }
            true
        } else {
            self.log("No device is connected.");
            false
        }
    }

    pub fn set_running(&mut self, running: bool) {
        if self.connection.is_none() && !self.demo {
            self.log("Connect a device or start Demo before resuming acquisition.");
            return;
        }
        self.running = running;
        self.log(if running {
            "Acquisition resumed. New samples retain their original timestamps."
        } else {
            "Acquisition paused. Incoming samples are discarded; the device and command connection remain active."
        });
    }

    pub fn send_text(&mut self, text: &str) {
        let text = text.trim();
        if !self.command(Command::Text(text.into())) {
            return;
        }
        if text == "SRC=0" {
            self.compression_auto = false;
        }
        if text == "SRC=1" {
            self.compression_auto = true;
        }
        // Keep explicit console subscription requests in sync with the controls.
        // Acknowledgements still arrive independently and are displayed as such.
        if self.session.clock_kind == ClockKind::Device {
            let subscription = text
                .strip_prefix("SRE=")
                .map(|value| (value, true))
                .or_else(|| text.strip_prefix("SRD=").map(|value| (value, false)));
            if let Some((value, enabled)) = subscription {
                self.apply_subscription_request(value, enabled);
            }
        }
        self.log(format!("TX request: {text}"));
    }

    fn apply_subscription_request(&mut self, value: &str, enabled: bool) {
        if value == "*" {
            self.default_enabled = enabled;
            self.visibility
                .values_mut()
                .for_each(|value| *value = enabled);
            self.pending_subscriptions.clear();
        } else if let Ok(id) = value.parse::<u16>() {
            if let Some(desired) = self.visibility.get_mut(&id) {
                *desired = enabled;
                self.queue_channel_subscription(id, enabled);
            }
        }
        self.persist_manual_enabled();
    }

    pub fn set_channel_enabled(&mut self, id: u16, enabled: bool) {
        if self.visibility.get(&id) == Some(&enabled) {
            return;
        }
        self.visibility.insert(id, enabled);
        self.persist_manual_enabled();
        self.queue_channel_subscription(id, enabled);
    }

    pub fn set_compression(&mut self, enabled: bool) {
        if self.compression_auto == enabled {
            return;
        }
        self.compression_auto = enabled;
        if self.connection.is_some() {
            self.command(Command::Compression(enabled));
        }
    }

    pub fn set_all_channels(&mut self, enabled: bool) {
        self.default_enabled = enabled;
        self.visibility
            .values_mut()
            .for_each(|value| *value = enabled);
        self.persist_manual_enabled();
        if self.connection.is_some() && self.native_seen {
            self.pending_subscriptions = self.subscription_plan();
            self.subscriptions_synced = true;
        }
    }

    fn record(&mut self, event: &RecordEvent) {
        if let Some(recorder) = self.recording.as_mut() {
            if let Err(error) = recorder.record(&self.session, event) {
                self.fail_recording(error);
            }
        }
    }

    /// Drain live input even when acquisition is paused. Metadata and acknowledgements
    /// remain useful while only the sample values are intentionally discarded.
    fn accept_live(&mut self, event: RecordEvent) {
        if let RecordEvent::Device(message) = &event {
            if self.native_message_excluded(message) {
                self.note_native_input();
                return;
            }
        }
        match &event {
            RecordEvent::Device(
                message @ Message::Samples {
                    channel_id,
                    sequence,
                    values,
                    ..
                },
            ) if !self.running
                || !self
                    .visibility
                    .get(channel_id)
                    .copied()
                    .unwrap_or(self.default_enabled) =>
            {
                let old_identity = (self.session.session_id, self.session.clock_kind);
                let had_samples = self.session.received_samples > 0;
                match self.session.skip_native(message) {
                    Ok(()) => {
                        self.native_seen = true;
                        self.sync_channels(old_identity, had_samples);
                        self.observe_native_channel(message);
                        self.record(&RecordEvent::SkippedNative {
                            channel_id: *channel_id,
                            sequence: *sequence,
                            count: values.len() as u16,
                        });
                    }
                    Err(error) => self.log(error),
                }
            }
            RecordEvent::Observed { time_us, values } => {
                if self.session.profile().clock_kind() == Some(ClockKind::Device) {
                    self.accept(event);
                    return;
                }
                let values: Vec<_> = values
                    .iter()
                    .filter(|(name, _)| {
                        self.running
                            && self.session.profile().accepts(&ChannelSource::Property {
                                property: name.clone(),
                            })
                            && self
                                .session
                                .channel_id(name)
                                .and_then(|id| self.visibility.get(&id).copied())
                                .unwrap_or(self.default_enabled)
                    })
                    .cloned()
                    .collect();
                if let RecordEvent::Observed {
                    values: original, ..
                } = &event
                {
                    self.generic_dropped_samples += (original.len() - values.len()) as u64;
                }
                if !values.is_empty() {
                    self.accept(RecordEvent::Observed {
                        time_us: *time_us,
                        values,
                    });
                }
            }
            _ => self.accept(event),
        }
    }

    pub fn accept(&mut self, event: RecordEvent) {
        let event = match event {
            RecordEvent::Device(message) if self.native_message_excluded(&message) => {
                self.note_native_input();
                return;
            }
            RecordEvent::Observed {
                time_us,
                mut values,
            } if self.session.profile().clock_kind() != Some(ClockKind::Device) => {
                values.retain(|(property, _)| {
                    self.session.profile().accepts(&ChannelSource::Property {
                        property: property.clone(),
                    })
                });
                if values.is_empty() {
                    return;
                }
                RecordEvent::Observed { time_us, values }
            }
            event => event,
        };
        let old_identity = (self.session.session_id, self.session.clock_kind);
        let had_samples = self.session.received_samples > 0;
        if let Err(error) = self.session.apply(&event) {
            self.log(error);
            return;
        }
        if matches!(&event, RecordEvent::Device(_)) {
            self.native_seen = true;
        }
        self.sync_channels(old_identity, had_samples);
        if let Err(error) = accumulate_scan(&mut self.scan, &self.session, &event, old_identity) {
            self.scan_notice = format!("Scan mapping: {error}");
        }
        if let RecordEvent::Device(message) = &event {
            self.observe_native_channel(message);
        }
        self.record(&event);
    }

    fn observe_native_channel(&mut self, message: &Message) {
        let (id, acknowledged) = match message {
            Message::Samples { channel_id, .. } => (*channel_id, None),
            Message::Channel { id, .. } => (*id, None),
            Message::Subscription {
                channel_id,
                enabled,
            } => (*channel_id, Some(*enabled)),
            _ => return,
        };
        let Some(&desired) = self.visibility.get(&id) else {
            return;
        };
        let first_input = self.observed_native_channels.insert(id);
        if first_input || acknowledged.is_some_and(|actual| actual != desired) {
            // The sketch may register a channel after the initial wildcard and
            // per-channel commands. A real observation/ack makes that ID usable.
            self.queue_channel_subscription(id, desired);
        }
    }

    fn native_message_excluded(&self, message: &Message) -> bool {
        if self.session.profile().clock_kind() == Some(ClockKind::HostArrival) {
            return false;
        }
        let channel_id = match message {
            Message::Samples { channel_id, .. } | Message::Subscription { channel_id, .. } => {
                *channel_id
            }
            Message::Channel { id, .. } => *id,
            _ => return false,
        };
        !self
            .session
            .profile()
            .accepts(&ChannelSource::Native { channel_id })
    }

    fn note_native_input(&mut self) {
        self.native_seen = true;
        if self.connection.is_some() && !self.subscriptions_synced {
            self.pending_subscriptions = self.subscription_plan();
            self.subscriptions_synced = true;
        }
    }

    fn sync_channels(&mut self, old_identity: (Option<u32>, ClockKind), had_samples: bool) {
        // Initial metadata may arrive after samples. Learning that first session ID
        // must not undo a channel choice made while discovery was in progress.
        if old_identity.1 != self.session.clock_kind
            || (old_identity.0.is_some() && old_identity.0 != self.session.session_id)
        {
            self.clear_scan();
            self.visibility.clear();
            self.generic_dropped_samples = 0;
            self.subscriptions_synced = false;
            self.pending_subscriptions.clear();
            self.observed_native_channels.clear();
            self.selected = None;
            self.cursors = [None, None];
            self.follow = true;
            self.start_s = 0.0;
            if had_samples {
                self.fs_text.clear();
            }
        }
        let new_channels: Vec<_> = self
            .session
            .channels
            .keys()
            .filter(|id| !self.visibility.contains_key(*id))
            .copied()
            .collect();
        for id in &new_channels {
            let enabled = self
                .session
                .manual_definition(*id)
                .map(|definition| definition.enabled)
                .unwrap_or(self.default_enabled);
            self.visibility.insert(*id, enabled);
        }
        self.visibility
            .retain(|id, _| self.session.channels.contains_key(id));
        if !self
            .selected
            .is_some_and(|id| self.session.channels.contains_key(&id))
        {
            self.selected = self.session.channels.keys().next().copied();
        }
        if self.session.clock_kind != ClockKind::Device {
            self.native_seen = false;
        }
        if self.connection.is_some() && self.native_seen {
            if !self.subscriptions_synced {
                self.pending_subscriptions = self.subscription_plan();
                self.subscriptions_synced = true;
            } else {
                // Reconcile channels registered by the sketch after an earlier
                // Disable All, including firmware that does not retain that default.
                for id in new_channels {
                    let desired = self.visibility[&id];
                    if self.session.channels[&id].enabled != Some(desired) {
                        self.queue_channel_subscription(id, desired);
                    }
                }
            }
        }
    }

    pub fn tick(&mut self) {
        for _ in 0..256 {
            let event = self
                .connection
                .as_ref()
                .and_then(|connection| connection.events.try_recv().ok());
            match event {
                Some(Event::Message(message)) => {
                    self.accept_live(RecordEvent::Device(message));
                }
                Some(Event::Observed { time_us, values }) => {
                    self.accept_live(RecordEvent::Observed { time_us, values });
                }
                Some(Event::Diagnostic(message)) => self.log(message),
                Some(Event::Disconnected(message)) => {
                    self.stop_recording();
                    self.log(format!("Disconnected: {message}"));
                    self.connection = None;
                    self.running = false;
                    break;
                }
                None => break,
            }
        }
        self.flush_subscriptions();
        if self.connection.is_some()
            && (self.session.channels.is_empty()
                || (self.session.clock_kind == ClockKind::Device
                    && self.session.session_id.is_none()))
            && self.last_describe.elapsed() >= Duration::from_secs(1)
        {
            self.command(Command::Describe);
            self.last_describe = Instant::now();
        }
        if self.demo {
            let now = self.clock.elapsed().as_micros() as u64;
            if now >= self.next_demo_us {
                let count = ((now - self.next_demo_us) / 10_000 + 1).min(128);
                for id in 0..3_u16 {
                    let values = (0..count)
                        .map(|i| {
                            let t = (self.next_demo_us + i * 10_000) as f64 / 1e6;
                            match id {
                                0 => (t * std::f64::consts::TAU * 5.0).sin() as f32,
                                1 => (t * std::f64::consts::TAU * 2.0).cos() as f32,
                                _ => (1.0 - 4.0 * (t.fract() - 0.5).abs()) as f32,
                            }
                        })
                        .collect();
                    self.accept_live(RecordEvent::Device(Message::Samples {
                        sequence: self.demo_sequence,
                        channel_id: id,
                        start_us: self.next_demo_us,
                        interval_us: 10_000,
                        values,
                    }));
                }
                self.next_demo_us += count * 10_000;
                self.demo_sequence = self.demo_sequence.wrapping_add(1);
            }
        }
        if let Some(result) = self
            .loading
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.loading = None;
            match result {
                Ok((session, scan, path, scan_error)) => {
                    self.session = session;
                    self.scan = scan;
                    self.scan_notice = if let Some(error) = scan_error {
                        format!("Session loaded; scan mapping needs attention: {error}")
                    } else if self.scan.is_some() {
                        "Scan rebuilt from the full session log using the configured mapping."
                            .into()
                    } else {
                        "Configure scan settings, then reopen the session log to reconstruct its full scan.".into()
                    };
                    self.visibility = self.session.channels.keys().map(|id| (*id, true)).collect();
                    self.selected = self.session.channels.keys().next().copied();
                    self.source = format!("RECORDING / {path}");
                    self.fit();
                    self.log("Recording loaded. Inspect retained history or export CSV.");
                }
                Err(error) => self.log(format!("Could not open recording: {error}")),
            }
        }
        if self.last_flush.elapsed() >= Duration::from_secs(1) {
            if let Some(recorder) = self.recording.as_mut() {
                if let Err(error) = recorder.flush() {
                    self.fail_recording(error);
                }
            }
            self.last_flush = Instant::now();
        }
        if self.last_analysis.elapsed() >= Duration::from_millis(250) {
            self.analyze();
            self.last_analysis = Instant::now();
        }
    }

    pub fn latest_s(&self) -> f64 {
        self.session
            .channels
            .values()
            .filter_map(|channel| channel.samples.back())
            .map(|sample| sample.time_us as f64 / 1e6)
            .fold(0.0, f64::max)
    }

    pub fn bounds(&self) -> (f64, f64) {
        let start = if self.follow {
            (self.latest_s() - self.span_s).max(0.0)
        } else {
            self.start_s
        };
        (start, start + self.span_s)
    }

    pub fn freeze(&mut self) {
        self.start_s = self.bounds().0;
        self.follow = false;
    }

    pub fn zoom(&mut self, factor: f64, fraction: f64) {
        let (start, _) = self.bounds();
        let fraction = fraction.clamp(0.0, 1.0);
        let anchor = start + fraction * self.span_s;
        self.span_s = (self.span_s * factor).clamp(0.000_01, 1_000_000.0);
        self.start_s = (anchor - fraction * self.span_s).max(0.0);
        self.follow = false;
    }

    pub fn fit(&mut self) {
        let first = self
            .session
            .channels
            .values()
            .filter_map(|channel| channel.samples.front())
            .map(|sample| sample.time_us as f64 / 1e6)
            .fold(f64::INFINITY, f64::min);
        self.start_s = if first.is_finite() { first } else { 0.0 };
        self.span_s = (self.latest_s() - self.start_s).max(0.1);
        self.follow = false;
        self.manual_y = None;
    }

    pub fn visible_samples(&self) -> Vec<Sample> {
        let (start, end) = self.bounds();
        self.selected
            .and_then(|id| self.session.channels.get(&id))
            .map(|channel| {
                channel
                    .samples
                    .iter()
                    .filter(|sample| {
                        let seconds = sample.time_us as f64 / 1e6;
                        seconds >= start && seconds <= end
                    })
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn analyze(&mut self) {
        let samples = self.visible_samples();
        self.statistics = analysis::statistics(&samples);
        let sample_rate = if self.fs_text.trim().is_empty() {
            None
        } else {
            match self.fs_text.trim().parse::<f64>() {
                Ok(value) if value.is_finite() && value > 0.0 => Some(value),
                _ => {
                    self.spectrum = None;
                    self.analysis_notice = "Enter a positive sample rate in Hz.".into();
                    return;
                }
            }
        };
        if self.session.clock_kind == ClockKind::HostArrival && sample_rate.is_none() {
            self.spectrum = None;
            self.analysis_notice = "PC arrival timing: enter the device's known sample rate for FFT. USB arrival intervals are not measurement intervals.".into();
            return;
        }
        match analysis::spectrum(&samples, sample_rate) {
            Ok(spectrum) => {
                self.analysis_notice = format!(
                    "{} samples | Fs {:.3} Hz | bin {:.4} Hz | peak {} | Hann, DC removed",
                    spectrum.samples_used,
                    spectrum.sample_rate_hz,
                    spectrum.bin_width_hz,
                    spectrum
                        .dominant_hz
                        .map(|hz| format!("{hz:.4} Hz"))
                        .unwrap_or_else(|| "none".into())
                );
                self.spectrum = Some(spectrum);
            }
            Err(error) => {
                self.spectrum = None;
                self.analysis_notice = error;
            }
        }
    }

    pub fn start_recording(&mut self, path: &str) {
        self.start_logging(path, LogFormat::Session);
    }

    pub fn start_logging(&mut self, path: &str, format: LogFormat) {
        if self.recording.is_some() {
            self.log("Stop the current data log first.");
            return;
        }
        if !self.can_log() {
            self.log("Connect a device or start Demo before logging.");
            return;
        }
        let path = path.trim();
        let result =
            create_file(path).and_then(|writer| DataLog::new(writer, format, path, &self.session));
        match result {
            Ok(recorder) => {
                self.recording = Some(recorder);
                self.recording_path = Some(path.into());
                self.last_flush = Instant::now();
                self.log(format!(
                    "Logging new samples as {} to {path}",
                    format.label()
                ));
            }
            Err(error) => self.log(format!("Could not start data log: {error}")),
        }
    }

    pub fn export_console_log(&mut self, path: &str) {
        let result = (|| -> std::io::Result<()> {
            let mut writer = create_file(path)?;
            writeln!(
                writer,
                "SerialRender console snapshot (latest {} messages; not a measurement data log)",
                self.logs.len()
            )?;
            for message in &self.logs {
                writeln!(writer, "{message}")?;
            }
            writer.flush()
        })();
        match result {
            Ok(()) => self.log(format!("Console snapshot saved: {}", path.trim())),
            Err(error) => self.log(format!("Could not save console snapshot: {error}")),
        }
    }

    pub fn open_recording(&mut self, path: String) {
        self.reset();
        self.preview_mode = true;
        self.source = "Loading recording".into();
        let (sender, receiver) = mpsc::channel();
        self.loading = Some(receiver);
        self.log("Loading recording in the background...");
        let scan_config = self.scan.as_ref().map(|scan| scan.config.clone());
        std::thread::spawn(move || {
            let result = (|| -> Result<LoadedRecording, String> {
                let file = File::open(&path).map_err(|error| error.to_string())?;
                let mut session = Session::new(HISTORY);
                let mut scan = scan_config.map(ScanBuffer::new).transpose()?;
                let mut scan_error = None;
                replay_events(BufReader::new(file), |event| {
                    let previous = (session.session_id, session.clock_kind);
                    session.apply(&event)?;
                    if let Err(error) = accumulate_scan(&mut scan, &session, &event, previous) {
                        scan_error.get_or_insert(error);
                    }
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
                Ok((session, scan, path, scan_error))
            })();
            let _ = sender.send(result);
        });
    }

    pub fn configure_scan(&mut self, config: ScanConfig) -> Result<(), String> {
        config.validate()?;
        if self.loading.is_some() {
            return Err(
                "Wait for the session log to finish loading before changing scan settings.".into(),
            );
        }
        if self.session.clock_kind != ClockKind::Device {
            return Err("Scan mapping needs native device timestamps. Packet Device property arrival times do not identify trace positions.".into());
        }
        // Changing a gate or statistic can reuse all cached trace samples.
        if let Some(scan) = self.scan.as_mut() {
            let mut previous = scan.config.clone();
            previous.gate_start = config.gate_start;
            previous.gate_end = config.gate_end;
            previous.metric = config.metric;
            if previous == config && !scan.traces.is_empty() {
                scan.config = config;
                self.scan_notice = "Scan gate updated; cached trace samples retained.".into();
                return Ok(());
            }
        }
        let mut scan = ScanBuffer::new(config)?;
        if let Some(channel) = self.session.channels.get(&scan.config.channel_id) {
            if matches!(channel.source, ChannelSource::Native { .. }) {
                for sample in &channel.samples {
                    scan.ingest(sample.time_us, 0, &[sample.value as f32])?;
                }
            }
        }
        self.scan = Some(scan);
        self.scan_notice = "Mapping applied to retained device samples. New accepted samples update the scan; reopen a session log to rebuild from all its events.".into();
        Ok(())
    }

    pub fn clear_scan(&mut self) {
        if self.loading.is_some() {
            self.scan_notice =
                "Wait for the session log to finish loading before clearing the scan.".into();
            return;
        }
        if let Some(scan) = self.scan.as_mut() {
            scan.clear();
            self.scan_notice = "Scan data cleared. Mapping and origin are unchanged; check the origin after a new acquisition or device restart.".into();
        }
    }

    pub fn save_scan_config(&mut self, path: &str) -> Result<(), String> {
        let config = self
            .scan
            .as_ref()
            .ok_or("Apply scan settings before saving them.")?
            .config
            .clone();
        config.validate()?;
        let file = ScanConfigFile {
            format: "serialrender-scan".into(),
            version: 1,
            config,
        };
        let mut bytes = serde_json::to_vec_pretty(&file).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        let mut writer = create_file(path).map_err(|error| error.to_string())?;
        writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .map_err(|error| error.to_string())?;
        self.scan_notice = format!("Scan settings saved: {}", path.trim());
        Ok(())
    }

    pub fn load_scan_config(&mut self, path: &str) -> Result<(), String> {
        let mut bytes = Vec::new();
        File::open(path.trim())
            .map_err(|error| error.to_string())?
            .take(16_385)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > 16_384 {
            return Err("Scan settings exceed the 16 KiB size limit.".into());
        }
        let file: ScanConfigFile =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if file.format != "serialrender-scan" || file.version != 1 {
            return Err("Unsupported scan settings format or version.".into());
        }
        self.configure_scan(file.config)?;
        self.scan_notice = format!(
            "Scan settings loaded: {}. Reopen a session log to rebuild from all its events.",
            path.trim()
        );
        Ok(())
    }

    pub fn export_csv(&mut self, path: &str) {
        match create_file(path)
            .and_then(|writer| serialrender_core::export_csv(&self.session, writer))
        {
            Ok(()) => self.log(format!("Exported retained history to {path}")),
            Err(error) => self.log(format!("CSV export failed: {error}")),
        }
    }

    pub fn cursor_readout(&self) -> String {
        let mut text = String::new();
        for (index, time) in self.cursors.iter().enumerate() {
            if let Some(time) = time {
                let value = self
                    .selected
                    .and_then(|id| self.session.channels.get(&id))
                    .and_then(|channel| {
                        channel.samples.iter().min_by(|a, b| {
                            (a.time_us as f64 / 1e6 - time)
                                .abs()
                                .total_cmp(&(b.time_us as f64 / 1e6 - time).abs())
                        })
                    })
                    .map(|sample| {
                        format!(
                            " = {:.6} (nearest @ {:.6}s)",
                            sample.value,
                            sample.time_us as f64 / 1e6
                        )
                    })
                    .unwrap_or_default();
                text.push_str(&format!(
                    "{}: {time:.6}s{value}   ",
                    if index == 0 { "A" } else { "B" }
                ));
            }
        }
        if let [Some(a), Some(b)] = self.cursors {
            let delta = b - a;
            text.push_str(&format!("Δt {delta:.6}s"));
            if delta.abs() > 1e-12 {
                text.push_str(&format!("   1/|Δt| {:.4} Hz", 1.0 / delta.abs()));
            }
        }
        if text.is_empty() {
            "Choose Cursor A or B, then click the plot. Values use the nearest sample.".into()
        } else {
            text
        }
    }
}

fn accumulate_scan(
    scan: &mut Option<ScanBuffer>,
    session: &Session,
    event: &RecordEvent,
    previous: (Option<u32>, ClockKind),
) -> Result<(), String> {
    let Some(scan) = scan.as_mut() else {
        return Ok(());
    };
    if previous.1 != session.clock_kind
        || (previous.0.is_some() && previous.0 != session.session_id)
    {
        scan.clear();
    }
    if session.clock_kind != ClockKind::Device {
        return Err("Scan mapping requires device timestamps, not PC arrival times.".into());
    }
    if let RecordEvent::Device(Message::Samples {
        channel_id,
        start_us,
        interval_us,
        values,
        ..
    }) = event
    {
        if *channel_id == scan.config.channel_id
            && session.profile().accepts(&ChannelSource::Native {
                channel_id: *channel_id,
            })
        {
            scan.ingest(*start_us, *interval_us, values)?;
        }
    }
    Ok(())
}

pub fn create_file(path: &str) -> std::io::Result<BufWriter<File>> {
    let path = Path::new(path.trim());
    if path.as_os_str().is_empty() {
        return Err(std::io::Error::other("Choose a file path."));
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    Ok(BufWriter::new(
        OpenOptions::new().write(true).create_new(true).open(path)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(id: u16, enabled: bool) -> ChannelDefinition {
        ChannelDefinition {
            source: ChannelSource::Native { channel_id: id },
            name: format!("Configured {id}"),
            unit: "V".into(),
            enabled,
        }
    }

    fn temporary_file(label: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "serialrender-{label}-{}-{stamp}.json",
            std::process::id()
        ))
    }

    #[test]
    fn csv_log_preserves_device_times_and_labels_while_omitting_dropped_values() {
        let mut state = live();
        state.add_or_update_channel(definition(4, true)).unwrap();
        state.set_auto_discovery(false).unwrap();
        let path = temporary_file("native-csv-log");
        state.start_logging(path.to_str().unwrap(), LogFormat::Csv);
        assert!(state.is_logging());
        assert!(state
            .logging_status()
            .contains("LOGGING · CSV · 0 sample values"));
        state.accept_live(sample(0, 100, 4, 1.25));
        state.accept_live(RecordEvent::Device(Message::Channel {
            id: 4,
            name: "Firmware label".into(),
            unit: "raw".into(),
        }));
        state.set_running(false);
        state.accept_live(sample(1, 200, 4, 999.0));
        state.set_running(true);
        state.set_channel_enabled(4, false);
        state.accept_live(sample(2, 300, 4, 888.0));
        state.set_channel_enabled(4, true);
        state.accept_live(sample(0, 100, 8, 777.0));
        let mut renamed = definition(4, true);
        renamed.name = "Renamed voltage".into();
        state.add_or_update_channel(renamed).unwrap();
        state.accept_live(sample(3, 400, 4, 2.5));
        state.stop_recording();
        assert!(!state.is_logging());
        assert!(state
            .logging_status()
            .contains("SAVED · CSV · 2 sample values"));
        assert!(state.recording_path.is_none());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.contains("device,7,4,\"Configured 4\",\"V\",100,1.25"));
        assert!(text.contains("device,7,4,\"Renamed voltage\",\"V\",400,2.5"));
        assert!(!text.contains("999") && !text.contains("888") && !text.contains("777"));
        assert!(!text.contains("Firmware label"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn generic_csv_log_uses_bound_property_precision_and_csv_escaping() {
        let mut state = State::new();
        state
            .add_or_update_channel(ChannelDefinition {
                source: ChannelSource::Property {
                    property: "env[1]".into(),
                },
                name: "Room, \"pressure\"".into(),
                unit: "Pa".into(),
                enabled: true,
            })
            .unwrap();
        state.set_auto_discovery(false).unwrap();
        state.demo = true; // Test input only; tick never runs the generator.
        state.running = true;
        let path = temporary_file("generic-csv-log");
        state.start_logging(path.to_str().unwrap(), LogFormat::Csv);
        state.accept_live(RecordEvent::Observed {
            time_us: 1234,
            values: vec![("env[0]".into(), 99.0), ("env[1]".into(), 101325.125)],
        });
        let id = state.session.channel_id("env[1]").unwrap();
        state.set_channel_enabled(id, false);
        state.accept_live(RecordEvent::Observed {
            time_us: 2000,
            values: vec![("env[1]".into(), 88.0)],
        });
        state.set_channel_enabled(id, true);
        state.set_running(false);
        state.accept_live(RecordEvent::Observed {
            time_us: 3000,
            values: vec![("env[1]".into(), 77.0)],
        });
        state.shutdown();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("host_arrival,0,0,\"Room, \"\"pressure\"\"\",\"Pa\",1234,101325.125"));
        assert!(state
            .logging_status()
            .contains("SAVED · CSV · 1 sample values"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn csv_log_retains_every_incoming_batch_beyond_plot_history() {
        let mut state = live();
        let path = temporary_file("long-csv-log");
        state.start_logging(path.to_str().unwrap(), LogFormat::Csv);
        for sequence in 0..21 {
            state.accept_live(RecordEvent::Device(Message::Samples {
                channel_id: 0,
                sequence,
                start_us: u64::from(sequence) * 1000,
                interval_us: 1,
                values: vec![sequence as f32; 1000],
            }));
        }
        assert_eq!(state.session.channels[&0].samples.len(), HISTORY);
        state.stop_recording();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 21_001);
        assert!(text.contains(",0,0\n"));
        assert!(text.ends_with(",20999,20\n"));
        assert!(state.logging_status().contains("21000 sample values"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn logging_rejects_existing_files_and_second_starts_and_preserves_finished_status() {
        let mut state = live();
        let first = temporary_file("first-log");
        let second = temporary_file("second-log");
        state.start_logging(first.to_str().unwrap(), LogFormat::Session);
        state.start_logging(second.to_str().unwrap(), LogFormat::Csv);
        assert!(!second.exists());
        assert_eq!(state.recording_path.as_deref(), first.to_str());
        state.accept_live(sample(0, 100, 0, 1.0));
        state.stop_recording();
        let status = state.logging_status();
        assert!(status.contains("SAVED · Session JSONL · 1 sample values"));
        let original = std::fs::read(&first).unwrap();
        state.start_logging(first.to_str().unwrap(), LogFormat::Csv);
        assert!(!state.is_logging());
        assert_eq!(std::fs::read(&first).unwrap(), original);
        state.log("Unrelated diagnostic");
        assert_eq!(state.logging_status(), status);
        state.shutdown();
        assert!(!state.can_log());
        assert_eq!(state.logging_status(), status);
        std::fs::remove_file(first).unwrap();
    }

    #[test]
    fn invalid_serial_settings_preserve_existing_acquisition_and_log() {
        let mut state = live();
        let path = temporary_file("invalid-serial-log");
        state.start_logging(path.to_str().unwrap(), LogFormat::Csv);
        state.accept_live(sample(0, 100, 0, 1.0));
        state.connect(Config::new("COM36", 0));
        assert!(state.demo && state.running && state.is_logging());
        assert_eq!(state.session.received_samples, 1);
        state.stop_recording();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn console_export_is_a_bounded_snapshot_and_never_overwrites() {
        let mut state = State::new();
        for index in 0..205 {
            state.log(format!("message {index}"));
        }
        let path = temporary_file("console-snapshot");
        state.export_console_log(path.to_str().unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(
            "SerialRender console snapshot (latest 200 messages; not a measurement data log)\n"
        ));
        assert_eq!(text.lines().count(), 201);
        assert!(!text.lines().any(|line| line == "message 0"));
        assert!(text.ends_with("message 204\n"));
        state.export_console_log(path.to_str().unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(state.notice.contains("Could not save console snapshot"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn manual_channel_waits_for_data_and_keeps_preferences_after_metadata() {
        let mut state = State::new();
        state.add_or_update_channel(definition(0, false)).unwrap();
        assert!(state.session.channels[&0].samples.is_empty());
        assert_eq!(state.session.session_id, None);
        assert!(!state.visibility[&0]);
        let plan = state.subscription_plan();
        assert!(matches!(plan[0], Command::SetAllChannels(true)));
        assert!(matches!(
            plan[1],
            Command::SetChannel {
                channel_id: 0,
                enabled: false
            }
        ));
        state.running = true;
        state.accept_live(sample(0, 100, 0, 9.0));
        state.accept_live(RecordEvent::Device(Message::Hello {
            session_id: 9,
            name: "real device".into(),
        }));
        state.accept_live(RecordEvent::Device(Message::Channel {
            id: 0,
            name: "Wire voltage".into(),
            unit: "mV".into(),
        }));
        state.accept_live(RecordEvent::Device(Message::Subscription {
            channel_id: 0,
            enabled: true,
        }));
        assert_eq!(state.session.channels[&0].name, "Configured 0");
        assert_eq!(state.session.channels[&0].unit, "V");
        assert!(!state.visibility[&0]);
        assert_eq!(state.session.dropped_samples, 1);
        state.set_channel_enabled(0, true);
        state.accept_live(sample(1, 200, 0, 2.0));
        assert_eq!(state.session.channels[&0].samples.len(), 1);
        assert_eq!(state.session.gaps, 0);
        assert!(state.channel_profile().channels[0].enabled);
    }

    #[test]
    fn manual_only_subscriptions_disable_unknown_channels_before_enabling_selected_ids() {
        let mut state = State::new();
        state.add_or_update_channel(definition(4, true)).unwrap();
        state.add_or_update_channel(definition(8, false)).unwrap();
        state.set_auto_discovery(false).unwrap();
        let plan = state.subscription_plan();
        assert_eq!(plan.len(), 2);
        assert!(matches!(plan[0], Command::SetAllChannels(false)));
        assert!(matches!(
            plan[1],
            Command::SetChannel {
                channel_id: 4,
                enabled: true
            }
        ));
        state.running = false;
        state.accept_live(sample(0, 100, 99, 123.0));
        state.accept_live(RecordEvent::Device(Message::Channel {
            id: 99,
            name: "Unconfigured".into(),
            unit: "".into(),
        }));
        assert_eq!(state.session.channels.len(), 2);
        assert_eq!(state.session.dropped_samples, 0);
        state.set_all_channels(true);
        let plan = state.subscription_plan();
        assert!(matches!(plan[0], Command::SetAllChannels(false)));
        assert_eq!(plan.len(), 3);
        assert!(state
            .channel_profile()
            .channels
            .iter()
            .all(|channel| channel.enabled));
    }

    #[test]
    fn late_firmware_registration_reapplies_configured_subscription() {
        let mut state = State::new();
        state.add_or_update_channel(definition(4, true)).unwrap();
        state.set_auto_discovery(false).unwrap();
        state.accept_live(RecordEvent::Device(Message::Hello {
            session_id: 7,
            name: "late registration".into(),
        }));
        // The initial enable may have reached firmware before addChannel(4).
        state.pending_subscriptions.clear();
        state.accept_live(RecordEvent::Device(Message::Channel {
            id: 4,
            name: "Registered later".into(),
            unit: "".into(),
        }));
        assert!(matches!(
            state.pending_subscriptions.back(),
            Some(Command::SetChannel {
                channel_id: 4,
                enabled: true
            })
        ));
        state.pending_subscriptions.clear();
        state.accept_live(RecordEvent::Device(Message::Subscription {
            channel_id: 4,
            enabled: false,
        }));
        assert!(state.visibility[&4]);
        assert!(matches!(
            state.pending_subscriptions.back(),
            Some(Command::SetChannel {
                channel_id: 4,
                enabled: true
            })
        ));
        state.pending_subscriptions.clear();
        state.accept_live(RecordEvent::Device(Message::Subscription {
            channel_id: 4,
            enabled: true,
        }));
        assert!(state.pending_subscriptions.is_empty());
    }

    #[test]
    fn individual_console_subscription_preserves_other_pending_choices() {
        let mut state = State::new();
        state.add_or_update_channel(definition(4, true)).unwrap();
        state.add_or_update_channel(definition(8, true)).unwrap();
        state.set_auto_discovery(false).unwrap();
        state.native_seen = true;
        state.pending_subscriptions = state.subscription_plan();
        state.apply_subscription_request("4", false);
        assert_eq!(state.pending_subscriptions.len(), 3);
        assert!(matches!(
            state.pending_subscriptions[0],
            Command::SetAllChannels(false)
        ));
        assert!(matches!(
            state.pending_subscriptions[1],
            Command::SetChannel {
                channel_id: 8,
                enabled: true
            }
        ));
        assert!(matches!(
            state.pending_subscriptions[2],
            Command::SetChannel {
                channel_id: 4,
                enabled: false
            }
        ));
        assert!(!state.channel_profile().channels[0].enabled);
        assert!(state.channel_profile().channels[1].enabled);
    }

    #[test]
    fn maximum_manual_profile_queues_every_enabled_channel_after_wildcard_disable() {
        let mut state = State::new();
        state
            .apply_channel_profile(ChannelProfile {
                auto_discover: false,
                channels: (0..64).map(|id| definition(id, true)).collect(),
            })
            .unwrap();
        let plan = state.subscription_plan();
        assert_eq!(plan.len(), 65);
        assert!(matches!(plan[0], Command::SetAllChannels(false)));
        for (id, command) in plan.iter().skip(1).enumerate() {
            assert!(
                matches!(command, Command::SetChannel { channel_id, enabled: true } if usize::from(*channel_id) == id)
            );
        }
    }

    #[test]
    fn property_binding_routes_by_source_after_manual_rename() {
        let mut state = State::new();
        state
            .add_or_update_channel(ChannelDefinition {
                source: ChannelSource::Property {
                    property: "env[0]".into(),
                },
                name: "Temperature".into(),
                unit: "C".into(),
                enabled: true,
            })
            .unwrap();
        state.set_auto_discovery(false).unwrap();
        state.running = true;
        let id = state.session.channel_id("env[0]").unwrap();
        state.accept_live(RecordEvent::Observed {
            time_us: 10,
            values: vec![("env[0]".into(), 12.5), ("env[1]".into(), 88.0)],
        });
        assert_eq!(state.session.channels.len(), 1);
        assert_eq!(state.session.channels[&id].name, "Temperature");
        assert_eq!(state.session.channel_id("Temperature"), None);
        assert_eq!(
            state.session.channels[&id].samples.back().unwrap().value,
            12.5
        );
        state.set_channel_enabled(id, false);
        state.accept_live(RecordEvent::Observed {
            time_us: 20,
            values: vec![("env[0]".into(), 99.0)],
        });
        assert_eq!(state.session.channels[&id].samples.len(), 1);
        assert!(!state.channel_profile().channels[0].enabled);
    }

    #[test]
    fn demo_and_reconnect_do_not_replace_live_setup() {
        let mut state = State::new();
        state.add_or_update_channel(definition(11, false)).unwrap();
        state.set_auto_discovery(false).unwrap();
        let saved = state.channel_profile().clone();
        state.demo();
        assert_eq!(state.session.channels.len(), 3);
        assert_eq!(state.channel_profile(), &saved);
        state.prepare_connection();
        assert!(!state.demo);
        assert_eq!(state.session.channels.len(), 1);
        assert_eq!(state.session.channels[&11].name, "Configured 11");
        assert!(!state.visibility[&11]);
        state.demo();
        state.add_or_update_channel(definition(12, true)).unwrap();
        assert!(!state.demo);
        assert!(!state.running);
        assert_eq!(state.session.channels.len(), 2);
        assert!(!state.session.channels.contains_key(&0));
        assert_eq!(state.session.session_id, None);
    }

    #[test]
    fn channel_profile_file_round_trip_and_invalid_load_are_atomic() {
        let mut state = State::new();
        state.add_or_update_channel(definition(5, false)).unwrap();
        state.set_auto_discovery(false).unwrap();
        let expected = state.channel_profile().clone();
        let valid = temporary_file("channels-valid");
        state.save_channel_profile(valid.to_str().unwrap()).unwrap();
        assert!(state.save_channel_profile(valid.to_str().unwrap()).is_err());
        state.add_or_update_channel(definition(6, true)).unwrap();
        state.load_channel_profile(valid.to_str().unwrap()).unwrap();
        assert_eq!(state.channel_profile(), &expected);
        let invalid = temporary_file("channels-invalid");
        std::fs::write(&invalid, br#"{"format":"serialrender-channels","version":99,"profile":{"auto_discover":true,"channels":[]}}"#).unwrap();
        assert!(state
            .load_channel_profile(invalid.to_str().unwrap())
            .is_err());
        assert_eq!(state.channel_profile(), &expected);
        std::fs::write(&invalid, vec![b' '; 65_537]).unwrap();
        assert!(state
            .load_channel_profile(invalid.to_str().unwrap())
            .is_err());
        assert_eq!(state.channel_profile(), &expected);
        std::fs::remove_file(valid).unwrap();
        std::fs::remove_file(invalid).unwrap();
    }

    #[test]
    fn maximum_escaped_profile_can_be_saved_and_loaded_within_size_limit() {
        let mut state = State::new();
        let channels = (0..64)
            .map(|index| ChannelDefinition {
                source: ChannelSource::Property {
                    property: format!("{index:02}{}", "\"".repeat(318)),
                },
                name: "\"".repeat(63),
                unit: "\"".repeat(63),
                enabled: true,
            })
            .collect();
        state
            .apply_channel_profile(ChannelProfile {
                auto_discover: false,
                channels,
            })
            .unwrap();
        let expected = state.channel_profile().clone();
        let path = temporary_file("channels-maximum");
        state.save_channel_profile(path.to_str().unwrap()).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() <= 65_536);
        let mut loaded = State::new();
        loaded.load_channel_profile(path.to_str().unwrap()).unwrap();
        assert_eq!(loaded.channel_profile(), &expected);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn recording_retains_manual_edits_and_replay_does_not_replace_live_setup() {
        let mut state = State::new();
        state.add_or_update_channel(definition(4, true)).unwrap();
        state.demo = true; // Unit-test input source; no actual generator tick is used.
        state.running = true;
        let path = temporary_file("manual-recording");
        state.start_recording(path.to_str().unwrap());
        assert!(state.recording.is_some());
        state.accept_live(sample(0, 100, 4, 1.0));
        let mut renamed = definition(4, true);
        renamed.name = "Renamed signal".into();
        state.add_or_update_channel(renamed).unwrap();
        state.accept_live(sample(1, 200, 4, 2.0));
        state.stop_recording();
        let mut replayed = Session::new(10);
        replay_events(BufReader::new(File::open(&path).unwrap()), |event| {
            replayed.apply(&event)
        })
        .unwrap();
        assert_eq!(replayed.channels[&4].name, "Renamed signal");
        assert_eq!(replayed.channels[&4].samples.len(), 2);
        let mut viewer = State::new();
        viewer.add_or_update_channel(definition(9, false)).unwrap();
        let live_setup = viewer.channel_profile().clone();
        viewer.open_recording(path.to_string_lossy().into_owned());
        let deadline = Instant::now() + Duration::from_secs(2);
        while viewer.loading.is_some() && Instant::now() < deadline {
            viewer.tick();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(viewer.loading.is_none());
        assert_eq!(viewer.session.channels[&4].name, "Renamed signal");
        assert_eq!(viewer.channel_profile(), &live_setup);
        viewer.prepare_connection();
        assert!(viewer.session.channels.contains_key(&9));
        assert!(!viewer.session.channels.contains_key(&4));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn scan_positions_survive_pause_disabled_channels_late_hello_and_history_clear() {
        let mut state = State::new();
        state
            .configure_scan(ScanConfig {
                channel_id: 4,
                origin_us: 100,
                sample_interval_us: 10,
                samples_per_trace: 4,
                trace_period_us: 40,
                columns: 4,
                rows: 1,
                gate_start: 0,
                gate_end: 4,
                ..ScanConfig::default()
            })
            .unwrap();
        state.demo = true;
        state.running = true;
        let batch = |sequence: u32| {
            RecordEvent::Device(Message::Samples {
                sequence,
                channel_id: 4,
                start_us: 100 + u64::from(sequence) * 40,
                interval_us: 10,
                values: vec![1.0, 2.0, 3.0, 4.0],
            })
        };
        state.accept_live(batch(0));
        state.accept_live(RecordEvent::Device(Message::Hello {
            session_id: 7,
            name: "Scan source".into(),
        }));
        assert_eq!(state.scan.as_ref().unwrap().sample_count(), 4);
        state.set_running(false);
        state.accept_live(batch(1));
        state.set_running(true);
        state.accept_live(batch(2));
        state.session.clear_history();
        state.accept_live(batch(3));
        let scan = state.scan.as_ref().unwrap();
        assert_eq!(scan.frame_index, Some(0));
        assert_eq!(scan.sample_count(), 12);
        assert!(!scan.traces.contains_key(&1));
        assert!(scan.traces.contains_key(&2));
        assert_eq!(state.session.channels[&4].samples.len(), 4);
        state.set_channel_enabled(4, false);
        state.accept_live(batch(4));
        assert_eq!(state.scan.as_ref().unwrap().frame_index, Some(0));
        state.set_channel_enabled(4, true);
        state.accept_live(batch(5));
        let scan = state.scan.as_ref().unwrap();
        assert_eq!(scan.frame_index, Some(1));
        assert_eq!(scan.traces.keys().copied().collect::<Vec<_>>(), [1]);
        state.accept_live(RecordEvent::Device(Message::Hello {
            session_id: 8,
            name: "Scan source".into(),
        }));
        assert_eq!(state.scan.as_ref().unwrap().sample_count(), 0);
        assert_eq!(state.scan.as_ref().unwrap().config.origin_us, 100);
    }

    #[test]
    fn full_recording_rebuilds_scan_beyond_plot_retention_and_bad_mapping_keeps_log_openable() {
        let config = ScanConfig {
            channel_id: 4,
            sample_interval_us: 1,
            samples_per_trace: 1000,
            trace_period_us: 1000,
            columns: 32,
            rows: 1,
            gate_end: 1000,
            ..ScanConfig::default()
        };
        let mut state = State::new();
        state.configure_scan(config.clone()).unwrap();
        state.demo = true;
        state.running = true;
        let path = temporary_file("scan-full-recording");
        state.start_recording(path.to_str().unwrap());
        for sequence in 0..24 {
            state.accept_live(RecordEvent::Device(Message::Samples {
                sequence,
                channel_id: 4,
                start_us: u64::from(sequence) * 1000,
                interval_us: 1,
                values: vec![sequence as f32; 1000],
            }));
        }
        state.stop_recording();
        assert_eq!(state.session.channels[&4].samples.len(), HISTORY);
        assert_eq!(state.scan.as_ref().unwrap().sample_count(), 24_000);
        let mut viewer = State::new();
        viewer.configure_scan(config.clone()).unwrap();
        viewer.open_recording(path.to_string_lossy().into_owned());
        let deadline = Instant::now() + Duration::from_secs(5);
        while viewer.loading.is_some() && Instant::now() < deadline {
            viewer.tick();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(viewer.loading.is_none(), "{}", viewer.notice);
        assert_eq!(viewer.session.channels[&4].samples.len(), HISTORY);
        assert_eq!(viewer.scan.as_ref().unwrap().sample_count(), 24_000);
        assert_eq!(viewer.scan.as_ref().unwrap().gate_value(23), Some(23.0));
        let mut wrong = State::new();
        wrong
            .configure_scan(ScanConfig {
                sample_interval_us: 2,
                trace_period_us: 2000,
                ..config
            })
            .unwrap();
        wrong.open_recording(path.to_string_lossy().into_owned());
        let deadline = Instant::now() + Duration::from_secs(5);
        while wrong.loading.is_some() && Instant::now() < deadline {
            wrong.tick();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(wrong.loading.is_none());
        assert_eq!(wrong.session.received_samples, 24_000);
        assert!(wrong.scan_notice.contains("interval"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn scan_config_files_and_gate_edits_preserve_mapping_atomically() {
        let mut state = State::new();
        state
            .configure_scan(ScanConfig {
                samples_per_trace: 4,
                gate_end: 4,
                ..ScanConfig::default()
            })
            .unwrap();
        state.accept(RecordEvent::Device(Message::Samples {
            sequence: 0,
            channel_id: 0,
            start_us: 0,
            interval_us: 10_000,
            values: vec![1.0, -5.0, 3.0, 2.0],
        }));
        let mut config = state.scan.as_ref().unwrap().config.clone();
        config.gate_start = 2;
        state.configure_scan(config.clone()).unwrap();
        assert_eq!(state.scan.as_ref().unwrap().sample_count(), 4);
        assert_eq!(state.scan.as_ref().unwrap().gate_value(0), Some(3.0));
        let path = temporary_file("scan-settings");
        state.save_scan_config(path.to_str().unwrap()).unwrap();
        assert!(state.save_scan_config(path.to_str().unwrap()).is_err());
        state.clear_scan();
        state.load_scan_config(path.to_str().unwrap()).unwrap();
        assert_eq!(state.scan.as_ref().unwrap().config, config);
        assert_eq!(state.scan.as_ref().unwrap().sample_count(), 4);
        let invalid = temporary_file("scan-settings-invalid");
        std::fs::write(&invalid, br#"{"format":"serialrender-scan","version":99}"#).unwrap();
        assert!(state.load_scan_config(invalid.to_str().unwrap()).is_err());
        assert_eq!(state.scan.as_ref().unwrap().config, config);
        state.accept(RecordEvent::Observed {
            time_us: 5,
            values: vec![("ambient".into(), 3.0)],
        });
        assert!(state
            .configure_scan(config)
            .unwrap_err()
            .contains("device timestamps"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(invalid).unwrap();
    }

    fn sample(sequence: u32, time_us: u64, channel_id: u16, value: f32) -> RecordEvent {
        RecordEvent::Device(Message::Samples {
            sequence,
            channel_id,
            start_us: time_us,
            interval_us: 0,
            values: vec![value],
        })
    }

    fn live() -> State {
        let mut state = State::new();
        state.demo = true;
        state.running = true;
        state.accept_live(RecordEvent::Device(Message::Hello {
            session_id: 7,
            name: "test device".into(),
        }));
        state
    }

    #[test]
    fn pause_drops_values_but_processes_metadata_and_preserves_device_time() {
        let mut state = live();
        state.accept_live(sample(0, 100, 2, 1.0));
        state.set_running(false);
        state.accept_live(sample(1, 200, 2, 99.0));
        state.accept_live(RecordEvent::Device(Message::Channel {
            id: 2,
            name: "Voltage".into(),
            unit: "V".into(),
        }));
        state.accept_live(RecordEvent::Device(Message::Subscription {
            channel_id: 2,
            enabled: true,
        }));
        assert_eq!(state.session.channels[&2].samples.len(), 1);
        assert_eq!(state.session.channels[&2].name, "Voltage");
        assert_eq!(state.session.channels[&2].enabled, Some(true));
        assert_eq!(state.session.dropped_samples, 1);
        state.set_running(true);
        state.accept_live(sample(2, 300, 2, 3.0));
        let samples = &state.session.channels[&2].samples;
        assert_eq!(
            samples
                .iter()
                .map(|sample| sample.time_us)
                .collect::<Vec<_>>(),
            vec![100, 300]
        );
        assert_eq!(state.session.gaps, 0);
    }

    #[test]
    fn desired_subscription_survives_stale_acknowledgement_and_late_hello() {
        let mut state = State::new();
        state.running = true;
        state.accept_live(sample(0, 100, 2, 1.0));
        state.set_channel_enabled(2, false);
        state.accept_live(RecordEvent::Device(Message::Hello {
            session_id: 7,
            name: "late metadata".into(),
        }));
        state.accept_live(RecordEvent::Device(Message::Subscription {
            channel_id: 2,
            enabled: true,
        }));
        assert!(!state.visibility[&2]);
        assert_eq!(state.session.channels[&2].enabled, Some(true));
        state.accept_live(sample(1, 200, 2, 5.0));
        assert_eq!(state.session.channels[&2].samples.len(), 1);
        assert_eq!(state.session.dropped_samples, 1);
        state.set_all_channels(false);
        state.accept_live(RecordEvent::Device(Message::Channel {
            id: 9,
            name: "New channel".into(),
            unit: "".into(),
        }));
        assert!(!state.visibility[&9]);
        state.set_all_channels(true);
        state.accept_live(sample(2, 300, 2, 3.0));
        assert_eq!(state.session.channels[&2].samples.len(), 2);
        assert_eq!(state.session.gaps, 0);
    }

    #[test]
    fn generic_pause_and_disabled_channel_filter_values_individually() {
        let mut state = live();
        let observed = |time_us| RecordEvent::Observed {
            time_us,
            values: vec![("env[0]".into(), 1.0), ("env[1]".into(), 2.0)],
        };
        state.accept_live(observed(10));
        let first = state.session.channel_id("env[0]").unwrap();
        let second = state.session.channel_id("env[1]").unwrap();
        state.set_channel_enabled(first, false);
        state.accept_live(observed(20));
        assert_eq!(state.session.channels[&first].samples.len(), 1);
        assert_eq!(state.session.channels[&second].samples.len(), 2);
        state.set_running(false);
        state.accept_live(observed(30));
        assert_eq!(state.session.channels[&second].samples.len(), 2);
        assert_eq!(state.generic_dropped_samples, 3);
    }

    #[test]
    fn paused_recording_stores_skip_metadata_without_sample_values() {
        let mut state = live();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "serialrender-pause-{}-{stamp}.sr.jsonl",
            std::process::id()
        ));
        state.start_recording(path.to_str().unwrap());
        assert!(state.recording.is_some());
        state.accept_live(sample(0, 100, 2, 1.0));
        state.set_running(false);
        state.accept_live(sample(1, 200, 2, 12345.0));
        state.set_running(true);
        state.accept_live(sample(2, 300, 2, 3.0));
        state.stop_recording();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("12345"));
        assert!(text.contains("SkippedNative"));
        let mut replayed = Session::new(10);
        replay_events(BufReader::new(File::open(&path).unwrap()), |event| {
            replayed.apply(&event)
        })
        .unwrap();
        assert_eq!(replayed.channels[&2].samples.len(), 2);
        assert_eq!(replayed.dropped_samples, 1);
        assert_eq!(replayed.gaps, 0);
        std::fs::remove_file(path).unwrap();
    }
}
