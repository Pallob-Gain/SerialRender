mod benchmark;
use clap::{Parser, Subcommand};
use serialrender_core::{
    csv_event, csv_header, replay_events, ClockKind, RecordEvent, Recorder, Session,
};
use serialrender_protocol::Message;
use serialrender_transport::{Command, Config, Event, FlowControl, Parity, StopBits};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, clap::ValueEnum)]
enum CompressionMode {
    Auto,
    Raw,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ParityOption {
    None,
    Odd,
    Even,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum FlowOption {
    None,
    Hardware,
}

#[derive(clap::Args)]
struct SerialOptions {
    #[arg(long)]
    port: String,
    #[arg(long, default_value_t = 115200, value_parser = clap::value_parser!(u32).range(1..))]
    baud: u32,
    /// Must match the device; Packet Device always uses eight data bits.
    #[arg(long, value_enum, default_value = "none")]
    parity: ParityOption,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=2))]
    stop_bits: u8,
    /// Hardware flow control requires connected RTS/CTS signals.
    #[arg(long, value_enum, default_value = "none")]
    flow_control: FlowOption,
}

impl SerialOptions {
    fn into_config(self) -> Config {
        let mut config = Config::new(self.port, self.baud);
        config.parity = match self.parity {
            ParityOption::None => Parity::None,
            ParityOption::Odd => Parity::Odd,
            ParityOption::Even => Parity::Even,
        };
        config.stop_bits = if self.stop_bits == 2 {
            StopBits::Two
        } else {
            StopBits::One
        };
        config.flow_control = match self.flow_control {
            FlowOption::None => FlowControl::None,
            FlowOption::Hardware => FlowControl::Hardware,
        };
        config
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(
    name = "serialrender",
    version,
    about = "SerialRender device diagnostics and recording tools"
)]
struct Args {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List the serial ports reported by the operating system.
    Ports,
    /// Compare raw/adaptive transfer with the ESP32S3HighDensity example.
    Benchmark {
        #[arg(long)]
        port: String,
        #[arg(long, default_value_t = 921600)]
        baud: u32,
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=60))]
        seconds: u64,
        /// Synthetic input: 0 ADC/ramp, 1 sine, 2 random finite floats, 3 flatline.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u8).range(0..=3))]
        pattern: u8,
        #[arg(long, default_value_t = 10000, value_parser = clap::value_parser!(u32).range(100..=50000))]
        rate: u32,
    },
    /// Request SerialRender metadata and the upstream Packet Device version.
    Probe {
        #[command(flatten)]
        serial: SerialOptions,
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=3600))]
        seconds: u64,
    },
    /// Stream samples, report gaps, and optionally save a new recording.
    Capture {
        #[command(flatten)]
        serial: SerialOptions,
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=86400))]
        seconds: u64,
        #[arg(long)]
        output: Option<PathBuf>,
        /// Negotiate adaptive lossless compression or raw dense batches.
        #[arg(long, value_enum, default_value = "auto")]
        compression: CompressionMode,
    },
    /// Generate a deterministic 3-channel recording without hardware.
    Demo {
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=3600))]
        seconds: u64,
    },
    /// Validate a recording, summarize it, and optionally export full samples.
    Replay {
        input: PathBuf,
        #[arg(long)]
        csv: Option<PathBuf>,
    },
}

fn create(path: &Path) -> Result<BufWriter<File>> {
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

fn summary(session: &Session) {
    println!(
        "Device: {} | channels: {} | samples: {} | missing native batches: {}",
        session.device_name.as_deref().unwrap_or("unknown"),
        session.channels.len(),
        session.received_samples,
        session.gaps
    );
    println!("Timing: {}", session.clock_kind);
    for (id, channel) in &session.channels {
        println!(
            "  {id}: {} [{}], {} samples in live history",
            channel.name,
            channel.unit,
            channel.samples.len()
        );
    }
}

fn acquire(
    config: Config,
    seconds: u64,
    output: Option<PathBuf>,
    probe: bool,
    compression: CompressionMode,
) -> Result<()> {
    config.validate()?;
    println!(
        "Serial: {} / {}",
        config.port.trim(),
        config.line_description()
    );
    let connection = serialrender_transport::spawn(config)?;
    connection.commands.send(Command::Compression(matches!(
        compression,
        CompressionMode::Auto
    )))?;
    let mut recorder = output
        .as_ref()
        .map(|path| create(path).and_then(|writer| Ok(Recorder::new(writer)?)))
        .transpose()?;
    let mut session = Session::new(10_000);
    let mut diagnostics = 0_u64;
    let mut valid_events = 0_u64;
    if probe {
        connection.commands.send(Command::Probe)?;
    }
    let began = Instant::now();
    let mut last_request = Instant::now();
    let mut last_status = Instant::now();
    while began.elapsed() < Duration::from_secs(seconds) {
        if session.session_id.is_none() && last_request.elapsed() >= Duration::from_secs(1) {
            connection.commands.try_send(Command::Describe)?;
            if probe {
                connection.commands.try_send(Command::Probe)?;
            }
            last_request = Instant::now();
        }
        match connection.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Message(message)) => {
                valid_events += 1;
                let first_hello = (session.session_id.is_none()
                    || session.clock_kind == ClockKind::HostArrival)
                    && matches!(message, Message::Hello { .. });
                if probe && !matches!(message, Message::Samples { .. }) {
                    println!("{message:?}");
                }
                session.ingest(message.clone())?;
                if let Some(recorder) = recorder.as_mut() {
                    recorder.record(&message)?;
                }
                if first_hello && !probe {
                    connection.commands.try_send(Command::Start)?;
                }
            }
            Ok(Event::Observed { time_us, values }) => {
                valid_events += 1;
                if probe && valid_events <= 10 {
                    println!("Discovered values: {values:?}");
                }
                let event = RecordEvent::Observed { time_us, values };
                session.apply(&event)?;
                if let Some(recorder) = recorder.as_mut() {
                    recorder.record_event(&event)?;
                }
            }
            Ok(Event::Diagnostic(text)) => {
                diagnostics += 1;
                if diagnostics <= 20 {
                    eprintln!("{text}");
                } else if diagnostics == 21 {
                    eprintln!("Further diagnostics suppressed; total shown at end.");
                }
            }
            Ok(Event::Disconnected(error)) => return Err(error.into()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("serial worker stopped".into())
            }
        }
        if !probe && last_status.elapsed() >= Duration::from_secs(1) {
            println!(
                "samples={} missing_batches={} diagnostics={}",
                session.received_samples, session.gaps, diagnostics
            );
            if let Some(recorder) = recorder.as_mut() {
                recorder.flush()?;
            }
            last_status = Instant::now();
        }
    }
    if let Some(recorder) = recorder.as_mut() {
        recorder.flush()?;
    }
    summary(&session);
    let traffic = connection.traffic();
    let elapsed = began.elapsed().as_secs_f64();
    println!("Link: {:.0} bytes/s | {:.0} samples/s | {} compressed / {} sample packets | {:.1}% sample wire bytes saved",
        traffic.bytes_received as f64 / elapsed, traffic.samples_received as f64 / elapsed,
        traffic.compressed_packets, traffic.sample_packets, traffic.saved_percent());
    println!("Data events={valid_events}; diagnostics={diagnostics}");
    if probe && valid_events == 0 && diagnostics == 0 {
        return Err("no response; check baud rate, firmware, and board connection".into());
    }
    if !probe && session.received_samples == 0 {
        return Err("no numeric samples received; check firmware output and baud rate".into());
    }
    if let Some(output) = output {
        println!("Recording: {}", output.display());
    }
    Ok(())
}

fn demo(output: PathBuf, seconds: u64) -> Result<()> {
    let mut recorder = Recorder::new(create(&output)?)?;
    let mut session = Session::new(10_000);
    let mut accept = |message: Message| -> Result<()> {
        session.ingest(message.clone())?;
        recorder.record(&message)?;
        Ok(())
    };
    accept(Message::Hello {
        session_id: 1,
        name: "SerialRender demo".into(),
    })?;
    for (id, name, unit) in [(0, "Sine", "V"), (1, "Cosine", "V"), (2, "Ramp", "V")] {
        accept(Message::Channel {
            id,
            name: name.into(),
            unit: unit.into(),
        })?;
    }
    for batch in 0..seconds * 10 {
        for channel_id in 0..3_u16 {
            let values = (0..10)
                .map(|index| {
                    let t = (batch * 10 + index) as f32 / 100.0;
                    match channel_id {
                        0 => (t * std::f32::consts::TAU).sin(),
                        1 => (t * std::f32::consts::TAU).cos(),
                        _ => 2.0 * (t % 1.0) - 1.0,
                    }
                })
                .collect();
            accept(Message::Samples {
                sequence: batch as u32,
                channel_id,
                start_us: batch * 100_000,
                interval_us: 10_000,
                values,
            })?;
        }
    }
    recorder.flush()?;
    summary(&session);
    println!("Recording: {}", output.display());
    Ok(())
}

fn replay_file(input: PathBuf, csv: Option<PathBuf>) -> Result<()> {
    let reader = BufReader::new(File::open(input)?);
    let mut csv = csv.map(|path| create(&path)).transpose()?;
    if let Some(writer) = csv.as_mut() {
        csv_header(writer)?;
    }
    let mut session = Session::new(10_000);
    replay_events(reader, |event| {
        session.apply(&event)?;
        if let Some(writer) = csv.as_mut() {
            csv_event(&session, &event, writer).map_err(|error| error.to_string())?;
        }
        Ok(())
    })?;
    if let Some(writer) = csv.as_mut() {
        writer.flush()?;
    }
    summary(&session);
    Ok(())
}

fn main() -> Result<()> {
    match Args::parse().command {
        Action::Benchmark {
            port,
            baud,
            seconds,
            pattern,
            rate,
        } => benchmark::run(port, baud, seconds, pattern, rate)?,
        Action::Ports => {
            for port in serialrender_transport::ports()? {
                println!("{} {:?}", port.port_name, port.port_type);
            }
        }
        Action::Probe { serial, seconds } => acquire(
            serial.into_config(),
            seconds,
            None,
            true,
            CompressionMode::Auto,
        )?,
        Action::Capture {
            serial,
            seconds,
            output,
            compression,
        } => acquire(serial.into_config(), seconds, output, false, compression)?,
        Action::Demo { output, seconds } => demo(output, seconds)?,
        Action::Replay { input, csv } => replay_file(input, csv)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_and_probe_forward_serial_format_flags() {
        for command in ["capture", "probe"] {
            let args = Args::try_parse_from([
                "serialrender",
                command,
                "--port",
                "COM36",
                "--baud",
                "921600",
                "--parity",
                "odd",
                "--stop-bits",
                "2",
                "--flow-control",
                "hardware",
            ])
            .unwrap();
            let config = match args.command {
                Action::Capture { serial, .. } | Action::Probe { serial, .. } => {
                    serial.into_config()
                }
                _ => unreachable!(),
            };
            assert_eq!(config.port, "COM36");
            assert_eq!(config.baud_rate, 921_600);
            assert_eq!(config.parity, Parity::Odd);
            assert_eq!(config.stop_bits, StopBits::Two);
            assert_eq!(config.flow_control, FlowControl::Hardware);
            assert!(config.validate().is_ok());
        }
    }

    #[test]
    fn serial_cli_defaults_and_invalid_settings_are_explicit() {
        let args = Args::try_parse_from(["serialrender", "probe", "--port", "COM36"]).unwrap();
        let Action::Probe { serial, .. } = args.command else {
            unreachable!()
        };
        assert_eq!(
            serial.into_config().line_description(),
            "115200 baud, 8N1, no flow control"
        );
        for (flag, value) in [
            ("--baud", "0"),
            ("--parity", "mark"),
            ("--stop-bits", "3"),
            ("--flow-control", "software"),
        ] {
            assert!(Args::try_parse_from([
                "serialrender",
                "probe",
                "--port",
                "COM36",
                flag,
                value
            ])
            .is_err());
        }
    }
}
