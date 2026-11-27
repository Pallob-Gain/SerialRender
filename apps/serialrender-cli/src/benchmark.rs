//! Repeatable UART comparison using the ESP32S3HighDensity example.
use serialrender_core::Session;
use serialrender_protocol::Message;
use serialrender_transport::{Command, Config, Connection, Event, TrafficSnapshot};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn receive(connection: &Connection, session: &mut Session) -> Result<Option<String>> {
    match connection.events.recv_timeout(Duration::from_millis(50)) {
        Ok(Event::Message(message)) => session.ingest(message)?,
        Ok(Event::Diagnostic(text)) if text.contains("console") => return Ok(Some(text)),
        Ok(Event::Diagnostic(text)) => return Err(text.into()),
        Ok(Event::Disconnected(text)) => return Err(text.into()),
        Ok(Event::Observed { .. }) => {
            return Err("benchmark requires the native high-density example".into())
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(None)
}

fn drain(connection: &Connection, session: &mut Session, duration: Duration) -> Result<()> {
    let began = Instant::now();
    while began.elapsed() < duration {
        receive(connection, session)?;
    }
    Ok(())
}

fn difference(after: TrafficSnapshot, before: TrafficSnapshot) -> TrafficSnapshot {
    TrafficSnapshot {
        bytes_received: after.bytes_received - before.bytes_received,
        samples_received: after.samples_received - before.samples_received,
        sample_packets: after.sample_packets - before.sample_packets,
        compressed_packets: after.compressed_packets - before.compressed_packets,
        raw_sample_bytes: after.raw_sample_bytes - before.raw_sample_bytes,
        transferred_sample_bytes: after.transferred_sample_bytes - before.transferred_sample_bytes,
        max_command_write_us: after.max_command_write_us,
    }
}

pub fn run(port: String, baud: u32, seconds: u64, pattern: u8, rate: u32) -> Result<()> {
    let connection = serialrender_transport::spawn(Config::new(port, baud))?;
    let mut session = Session::new(2048);
    connection.commands.send(Command::SetAllChannels(true))?;
    connection
        .commands
        .send(Command::Text(format!("PAT={pattern}")))?;
    connection
        .commands
        .send(Command::Text(format!("RAT={rate}")))?;
    drain(&connection, &mut session, Duration::from_secs(1))?;
    if !matches!(
        session.transfer,
        Some(Message::Transfer {
            compression_supported: true,
            ..
        })
    ) {
        return Err("device did not advertise compression; upload ESP32S3HighDensity first".into());
    }
    println!("Synthetic target: 3 channels x {rate} samples/s, pattern={pattern}, UART={baud} baud; no recording or GTK in this test.");
    println!("mode,seconds,wire_bytes_per_s,samples_per_s,compressed_packets,total_packets,sample_wire_saved_percent,missing_batches");
    for enabled in [false, true] {
        connection.commands.send(Command::Compression(enabled))?;
        drain(&connection, &mut session, Duration::from_millis(500))?;
        if !matches!(session.transfer, Some(Message::Transfer { compression_enabled, .. }) if compression_enabled == enabled)
        {
            return Err("device did not acknowledge the requested compression mode".into());
        }
        connection.commands.send(Command::Text("HRS".into()))?;
        let before = connection.traffic();
        let gaps = session.gaps;
        let began = Instant::now();
        drain(&connection, &mut session, Duration::from_secs(seconds))?;
        let elapsed = began.elapsed().as_secs_f64();
        let traffic = difference(connection.traffic(), before);
        println!(
            "{},{elapsed:.3},{:.1},{:.1},{},{},{:.2},{}",
            if enabled { "auto" } else { "raw" },
            traffic.bytes_received as f64 / elapsed,
            traffic.samples_received as f64 / elapsed,
            traffic.compressed_packets,
            traffic.sample_packets,
            traffic.saved_percent(),
            session.gaps.saturating_sub(gaps)
        );
        if traffic.samples_received == 0 {
            return Err("no samples during benchmark".into());
        }
        if !enabled && traffic.compressed_packets != 0 {
            return Err("raw mode still received compressed packets".into());
        }
        if session.gaps != gaps {
            return Err("packet loss occurred during benchmark".into());
        }
        connection.commands.send(Command::Text("HST".into()))?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut report = None;
        while Instant::now() < deadline {
            if let Some(text) = receive(&connection, &mut session)? {
                if let Some(offset) = text.find("HST elapsed_us=") {
                    report = Some(text[offset..].to_owned());
                    break;
                }
            }
        }
        let report = report.ok_or("no HST timing report; benchmark requires ESP32S3HighDensity")?;
        println!("{report}");
        println!(
            "Host maximum command write: {} us",
            connection.traffic().max_command_write_us
        );
    }
    println!("Left device in adaptive compression mode; firmware reports missed synthetic production deadlines separately from serial packet gaps.");
    Ok(())
}
