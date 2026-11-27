//! Serial I/O worker. UI and disk consumers never own the serial port.
#![forbid(unsafe_code)]

mod adapter;
pub use adapter::{PacketAdapter, MAX_OBSERVED_CHANNELS_PER_PACKET, MAX_OBSERVED_NAME_BYTES};
pub use serialport::{DataBits, FlowControl, Parity, StopBits};

use packet_device::{DevicePacketParser, Packet};
use serialrender_protocol::{Message, CMD_DISABLE, CMD_ENABLE, CMD_HELLO, CMD_PAUSE, CMD_START};
use std::io::{self, Read, Write};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Config {
    pub port: String,
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
}

impl Config {
    /// Standard Packet Device serial configuration: eight data bits, no parity,
    /// one stop bit, and no flow control.
    pub fn new(port: impl Into<String>, baud_rate: u32) -> Self {
        Self {
            port: port.into(),
            baud_rate,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: StopBits::One,
            flow_control: FlowControl::None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.port.trim().is_empty() {
            return Err("Choose a serial port first.".into());
        }
        if self.baud_rate == 0 {
            return Err("Baud rate must be greater than zero.".into());
        }
        if self.data_bits != DataBits::Eight {
            return Err("Packet Device binary frames require 8 data bits. Select 8 data bits on both the PC and device.".into());
        }
        if self.flow_control == FlowControl::Software {
            return Err("XON/XOFF flow control consumes bytes used by Packet Device binary frames. Select no flow control or wired RTS/CTS.".into());
        }
        Ok(())
    }

    pub fn line_description(&self) -> String {
        let parity = match self.parity {
            Parity::None => 'N',
            Parity::Odd => 'O',
            Parity::Even => 'E',
        };
        let flow = match self.flow_control {
            FlowControl::None => "no flow control",
            FlowControl::Hardware => "RTS/CTS flow control",
            FlowControl::Software => "XON/XOFF flow control",
        };
        format!(
            "{} baud, {}{parity}{}, {flow}",
            self.baud_rate,
            u8::from(self.data_bits),
            u8::from(self.stop_bits)
        )
    }

    fn builder(&self) -> Result<serialport::SerialPortBuilder, String> {
        self.validate()?;
        Ok(serialport::new(self.port.trim(), self.baud_rate)
            .data_bits(self.data_bits)
            .parity(self.parity)
            .stop_bits(self.stop_bits)
            .flow_control(self.flow_control)
            .timeout(Duration::from_millis(50))
            .dtr_on_open(false))
    }
}

#[derive(Debug)]
pub enum Event {
    Message(Message),
    /// Automatically named values using connection-relative host arrival time.
    Observed {
        time_us: u64,
        values: Vec<(String, f64)>,
    },
    Diagnostic(String),
    Disconnected(String),
}

#[derive(Clone, Debug)]
pub enum Command {
    Start,
    Pause,
    Describe,
    Probe,
    SetChannel {
        channel_id: u16,
        enabled: bool,
    },
    SetAllChannels(bool),
    /// Negotiate lossless adaptive compression; false requests raw dense batches.
    Compression(bool),
    Text(String),
    Shutdown,
}

pub struct Connection {
    pub events: Receiver<Event>,
    pub commands: SyncSender<Command>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    traffic: Arc<Traffic>,
}

/// Serial bytes include all received data. Sample byte counters include the
/// complete Packet Device frame (20 bytes overhead for the `sr` byte array).
#[derive(Clone, Copy, Debug, Default)]
pub struct TrafficSnapshot {
    pub bytes_received: u64,
    pub samples_received: u64,
    pub sample_packets: u64,
    pub compressed_packets: u64,
    pub raw_sample_bytes: u64,
    pub transferred_sample_bytes: u64,
    pub max_command_write_us: u64,
}

#[derive(Default)]
struct Traffic {
    bytes_received: AtomicU64,
    samples_received: AtomicU64,
    sample_packets: AtomicU64,
    compressed_packets: AtomicU64,
    raw_sample_bytes: AtomicU64,
    transferred_sample_bytes: AtomicU64,
    max_command_write_us: AtomicU64,
}

impl Connection {
    pub fn traffic(&self) -> TrafficSnapshot {
        let load = |value: &AtomicU64| value.load(Ordering::Relaxed);
        TrafficSnapshot {
            bytes_received: load(&self.traffic.bytes_received),
            samples_received: load(&self.traffic.samples_received),
            sample_packets: load(&self.traffic.sample_packets),
            compressed_packets: load(&self.traffic.compressed_packets),
            raw_sample_bytes: load(&self.traffic.raw_sample_bytes),
            transferred_sample_bytes: load(&self.traffic.transferred_sample_bytes),
            max_command_write_us: load(&self.traffic.max_command_write_us),
        }
    }
}

impl TrafficSnapshot {
    pub fn saved_percent(&self) -> f64 {
        if self.raw_sample_bytes == 0 {
            return 0.0;
        }
        100.0
            * self
                .raw_sample_bytes
                .saturating_sub(self.transferred_sample_bytes) as f64
            / self.raw_sample_bytes as f64
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn ports() -> Result<Vec<serialport::SerialPortInfo>, serialport::Error> {
    serialport::available_ports()
}

/// Validate a single text command before its delimiter is appended by Packet Device.
pub fn validate_text_command(text: &str) -> Result<(), &'static str> {
    if text.trim().is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
        Err("commands must contain 1 through 256 UTF-8 bytes and no control characters")
    } else {
        Ok(())
    }
}

fn subscription_command(channel_id: Option<u16>, enabled: bool) -> String {
    let command = if enabled { CMD_ENABLE } else { CMD_DISABLE };
    let target = channel_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| "*".into());
    format!("{command}={target}")
}

// Bound memory and fail explicitly on a sustained slow consumer. We never silently
// drop telemetry and claim acquisition is healthy.
fn deliver(
    sender: &SyncSender<Event>,
    mut event: Event,
    stop: &AtomicBool,
    timeout: Option<Duration>,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) {
            return Err("acquisition stopped".into());
        }
        match sender.try_send(event) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Disconnected(_)) => return Err("event consumer closed".into()),
            Err(TrySendError::Full(returned)) => event = returned,
        }
        if timeout.is_some_and(|limit| started.elapsed() >= limit) {
            return Err(
                "event queue saturated; acquisition stopped, recording may be incomplete".into(),
            );
        }
        thread::sleep(Duration::from_millis(2));
    }
}

pub fn spawn(config: Config) -> Result<Connection, Box<dyn std::error::Error + Send + Sync>> {
    let mut port = config.builder().map_err(io::Error::other)?.open()?;
    let mut output = port.try_clone()?;
    let mut parser = DevicePacketParser::new(8192)?;
    let (event_tx, events) = mpsc::sync_channel(512);
    let (commands, command_rx) = mpsc::sync_channel(32);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let traffic = Arc::new(Traffic::default());
    let worker_traffic = Arc::clone(&traffic);
    let (output_tx, output_rx) = mpsc::sync_channel::<Vec<u8>>(32);
    let (write_error_tx, write_error_rx) = mpsc::channel();
    let writer_stop = Arc::clone(&stop);
    let writer_traffic = Arc::clone(&traffic);
    let writer = thread::Builder::new()
        .name("serialrender-write".into())
        .spawn(move || {
            while !writer_stop.load(Ordering::Acquire) {
                match output_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(bytes) => {
                        let began = Instant::now();
                        let result = output.write_all(&bytes);
                        writer_traffic.max_command_write_us.fetch_max(
                            began.elapsed().as_micros().min(u64::MAX as u128) as u64,
                            Ordering::Relaxed,
                        );
                        if let Err(error) = result {
                            let _ = write_error_tx
                                .send(format!("serial command write failed: {error}"));
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
    // A driver write must not block the reader while dense telemetry arrives.
    // Packet Device still supplies command framing; queue saturation is explicit.
    parser.set_stream_capture_callback(move |bytes| {
        output_tx
            .try_send(bytes.to_vec())
            .map_err(|error| io::Error::other(format!("serial output queue: {error}")))
    });
    let worker = thread::Builder::new()
        .name("serialrender-serial".into())
        .spawn(move || {
            let mut adapter = PacketAdapter::new();
            let mut compression = true;
            let run = || -> Result<(), String> {
                let mut buffer = [0_u8; 2048];
                let mut last_bytes = Instant::now();
                let mut received_since_reset = false;
                parser
                    .writer()
                    .write_text_command(CMD_HELLO)
                    .map_err(|e| e.to_string())?;
                while !worker_stop.load(Ordering::Acquire) {
                    if let Ok(error) = write_error_rx.try_recv() {
                        return Err(error);
                    }
                    for command in command_rx.try_iter().take(32) {
                        let text = match command {
                            Command::Start => CMD_START.to_owned(),
                            Command::Pause => CMD_PAUSE.to_owned(),
                            Command::Describe => CMD_HELLO.to_owned(),
                            Command::Probe => "VNR".to_owned(),
                            Command::SetChannel {
                                channel_id,
                                enabled,
                            } => subscription_command(Some(channel_id), enabled),
                            Command::SetAllChannels(enabled) => subscription_command(None, enabled),
                            Command::Compression(enabled) => {
                                compression = enabled;
                                if !adapter.is_native() {
                                    continue;
                                }
                                format!("SRC={}", u8::from(enabled))
                            }
                            Command::Text(text) => {
                                if let Err(error) = validate_text_command(&text) {
                                    deliver(
                                        &event_tx,
                                        Event::Diagnostic(error.into()),
                                        &worker_stop,
                                        Some(Duration::from_millis(250)),
                                    )?;
                                    continue;
                                }
                                if text == "SRC=0" {
                                    compression = false;
                                }
                                if text == "SRC=1" {
                                    compression = true;
                                }
                                text
                            }
                            Command::Shutdown => return Ok(()),
                        };
                        parser
                            .writer()
                            .write_text_command(&text)
                            .map_err(|e| e.to_string())?;
                    }
                    match port.read(&mut buffer) {
                        Ok(0) => thread::sleep(Duration::from_millis(5)),
                        Ok(count) => {
                            worker_traffic
                                .bytes_received
                                .fetch_add(count as u64, Ordering::Relaxed);
                            last_bytes = Instant::now();
                            received_since_reset = true;
                            let report = parser.process_bytes(&buffer[..count]);
                            for error in report.errors {
                                deliver(
                                    &event_tx,
                                    Event::Diagnostic(format!("packet error: {error}")),
                                    &worker_stop,
                                    Some(Duration::from_millis(250)),
                                )?;
                            }
                            for packet in report.packets {
                                let native_payload = match &packet {
                                    Packet::Array { property, data, .. }
                                        if property == serialrender_protocol::PROPERTY =>
                                    {
                                        Some((
                                            data.len(),
                                            data.get(1)
                                                == Some(
                                                    &serialrender_protocol::COMPRESSED_SAMPLES_KIND,
                                                ),
                                        ))
                                    }
                                    _ => None,
                                };
                                let event = adapter.adapt(packet);
                                if let Event::Observed { values, .. } = &event {
                                    worker_traffic
                                        .samples_received
                                        .fetch_add(values.len() as u64, Ordering::Relaxed);
                                }
                                if let Event::Message(Message::Samples { values, .. }) = &event {
                                    if let Some((payload_len, compressed)) = native_payload {
                                        worker_traffic
                                            .samples_received
                                            .fetch_add(values.len() as u64, Ordering::Relaxed);
                                        worker_traffic
                                            .sample_packets
                                            .fetch_add(1, Ordering::Relaxed);
                                        worker_traffic
                                            .compressed_packets
                                            .fetch_add(u64::from(compressed), Ordering::Relaxed);
                                        worker_traffic.raw_sample_bytes.fetch_add(
                                            (42 + 4 * values.len()) as u64,
                                            Ordering::Relaxed,
                                        );
                                        worker_traffic.transferred_sample_bytes.fetch_add(
                                            (20 + payload_len) as u64,
                                            Ordering::Relaxed,
                                        );
                                    }
                                }
                                if matches!(&event, Event::Message(Message::Hello { .. })) {
                                    // SRH restores legacy-safe output. Negotiate again after
                                    // every description/restart, preserving an explicit raw choice.
                                    parser
                                        .writer()
                                        .write_text_command(&format!(
                                            "SRC={}",
                                            u8::from(compression)
                                        ))
                                        .map_err(|e| e.to_string())?;
                                }
                                deliver(
                                    &event_tx,
                                    event,
                                    &worker_stop,
                                    Some(Duration::from_millis(250)),
                                )?;
                            }
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                            ) =>
                        {
                            if received_since_reset && last_bytes.elapsed() > Duration::from_secs(2)
                            {
                                parser.reset();
                                received_since_reset = false;
                            }
                        }
                        Err(error) => return Err(format!("serial read failed: {error}")),
                    }
                }
                Ok(())
            };
            let mut run = run;
            let result = run();
            // Closing a viewer must not change the device's acquisition state.
            if let Err(error) = result {
                let _ = deliver(&event_tx, Event::Disconnected(error), &worker_stop, None);
            }
            worker_stop.store(true, Ordering::Release);
            let _ = writer.join();
        })?;
    Ok(Connection {
        events,
        commands,
        stop,
        worker: Some(worker),
        traffic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn serial_defaults_and_selected_line_format_reach_the_port_builder() {
        let mut config = Config::new(" COM36 ", 115_200);
        assert_eq!(
            config.line_description(),
            "115200 baud, 8N1, no flow control"
        );
        assert_eq!(
            config.builder().unwrap(),
            serialport::new("COM36", 115_200)
                .timeout(Duration::from_millis(50))
                .dtr_on_open(false)
        );
        config.baud_rate = 921_600;
        config.parity = Parity::Even;
        config.stop_bits = StopBits::Two;
        config.flow_control = FlowControl::Hardware;
        assert_eq!(
            config.line_description(),
            "921600 baud, 8E2, RTS/CTS flow control"
        );
        assert_eq!(
            config.builder().unwrap(),
            serialport::new("COM36", 921_600)
                .data_bits(DataBits::Eight)
                .parity(Parity::Even)
                .stop_bits(StopBits::Two)
                .flow_control(FlowControl::Hardware)
                .timeout(Duration::from_millis(50))
                .dtr_on_open(false)
        );
    }

    #[test]
    fn serial_settings_reject_binary_corruption_before_opening_a_port() {
        assert!(Config::new("  ", 115_200).validate().is_err());
        assert!(Config::new("not-a-real-port", 0).validate().is_err());
        for bits in [DataBits::Five, DataBits::Six, DataBits::Seven] {
            let mut config = Config::new("not-a-real-port", 115_200);
            config.data_bits = bits;
            let error = spawn(config).err().expect("invalid format must fail");
            assert!(error.to_string().contains("require 8 data bits"));
        }
        let mut config = Config::new("not-a-real-port", 115_200);
        config.flow_control = FlowControl::Software;
        let error = spawn(config).err().expect("invalid flow must fail");
        assert!(error.to_string().contains("XON/XOFF"));
    }

    #[test]
    fn subscriptions_use_single_packet_device_commands() {
        assert_eq!(subscription_command(Some(0), true), "SRE=0");
        assert_eq!(subscription_command(Some(u16::MAX), false), "SRD=65535");
        assert_eq!(subscription_command(None, true), "SRE=*");
        assert_eq!(subscription_command(None, false), "SRD=*");
    }

    #[test]
    fn real_packet_device_framing_survives_bytewise_reads() {
        let original = Message::Hello {
            session_id: 0x12345678,
            name: "ESP32-S3".into(),
        };
        let payload = serialrender_protocol::encode(&original).unwrap();
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = bytes.clone();
        let mut writer = packet_device::PacketWriter::default();
        writer.set_stream_capture_callback(move |data| {
            sink.lock().unwrap().extend_from_slice(data);
            Ok(())
        });
        writer
            .rest_array_out(serialrender_protocol::PROPERTY, &payload)
            .unwrap();
        let bytes = bytes.lock().unwrap();
        let mut parser = DevicePacketParser::new(4096).unwrap();
        let mut decoded = Vec::new();
        let mut adapter = PacketAdapter::new();
        for byte in bytes.iter() {
            let report = parser.process_bytes(&[*byte]);
            assert!(report.errors.is_empty());
            for packet in report.packets {
                if let Event::Message(message) = adapter.adapt(packet) {
                    decoded.push(message);
                }
            }
        }
        assert_eq!(decoded, vec![original]);
        let mut corrupted = bytes.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        assert!(!parser.process_bytes(&corrupted).errors.is_empty());
    }
}
