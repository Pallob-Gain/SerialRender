use packet_device::{DevicePacketParser, PacketWriter};
use serialrender_core::{
    csv_event, csv_header, replay_events, ClockKind, RecordEvent, Recorder, Session,
};
use serialrender_protocol::Message;
use serialrender_transport::{Event, PacketAdapter};
use std::fs;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

fn framed(write: impl FnOnce(&mut PacketWriter)) -> Vec<u8> {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let sink = bytes.clone();
    let mut writer = PacketWriter::default();
    writer.set_stream_capture_callback(move |packet| {
        sink.lock().unwrap().extend_from_slice(packet);
        Ok(())
    });
    write(&mut writer);
    let result = bytes.lock().unwrap().clone();
    result
}

fn native(writer: &mut PacketWriter, message: Message) {
    let payload = serialrender_protocol::encode(&message).unwrap();
    writer
        .rest_array_out(serialrender_protocol::PROPERTY, &payload)
        .unwrap();
}

struct Capture {
    session: Session,
    events: Vec<RecordEvent>,
    recording: Vec<u8>,
    diagnostics: Vec<String>,
}

/// Exercises actual framing, arbitrary fragmentation, adaptation, session
/// validation, and recording. A one-point live history ensures recordings do
/// not accidentally depend on the amount of data the plot currently retains.
fn capture(bytes: &[u8]) -> Capture {
    let mut parser = DevicePacketParser::new(4096).unwrap();
    let mut adapter = PacketAdapter::new();
    let mut session = Session::new(1);
    let mut recording = Vec::new();
    let mut events = Vec::new();
    let mut diagnostics = Vec::new();
    {
        let mut recorder = Recorder::new(&mut recording).unwrap();
        let mut position = 0;
        for size in [1, 2, 11, 3, 7, 29].into_iter().cycle() {
            if position == bytes.len() {
                break;
            }
            let end = (position + size).min(bytes.len());
            let report = parser.process_bytes(&bytes[position..end]);
            position = end;
            assert!(
                report.errors.is_empty(),
                "framing errors: {:?}",
                report.errors
            );
            for packet in report.packets {
                let event = match adapter.adapt_at(packet, 100) {
                    Event::Message(message) => RecordEvent::Device(message),
                    Event::Observed { time_us, values } => {
                        RecordEvent::Observed { time_us, values }
                    }
                    Event::Diagnostic(message) => {
                        diagnostics.push(message);
                        continue;
                    }
                    Event::Disconnected(message) => {
                        panic!("in-memory connection disconnected: {message}")
                    }
                };
                session.apply(&event).unwrap();
                recorder.record_event(&event).unwrap();
                events.push(event);
            }
        }
        recorder.flush().unwrap();
    }
    Capture {
        session,
        events,
        recording,
        diagnostics,
    }
}

fn replay_csv(recording: &[u8]) -> (Session, Vec<RecordEvent>, String) {
    let mut session = Session::new(1);
    let mut events = Vec::new();
    let mut csv = Vec::new();
    csv_header(&mut csv).unwrap();
    replay_events(recording, |event| {
        session.apply(&event)?;
        csv_event(&session, &event, &mut csv).map_err(|error| error.to_string())?;
        events.push(event);
        Ok(())
    })
    .unwrap();
    (session, events, String::from_utf8(csv).unwrap())
}

#[test]
fn generic_stream_is_discovered_recorded_replayed_and_exported_by_cli() {
    let precise = 1.000_000_000_000_001_f64;
    // This ordinary finite value exposes a one-ULP loss in JSON readers that
    // do not use correctly rounded float parsing.
    let next_precise = 51.248_178_375_505_404_f64;
    let bytes = framed(|writer| {
        writer
            .rest_array_out("env", &[10.0_f32, 20.0, 30.0, 40.0, 50.0])
            .unwrap();
        writer.rest_out("precision", &precise).unwrap();
        writer
            .rest_array_out("env", &[11.0_f32, 21.0, 31.0, 41.0, 51.0])
            .unwrap();
        writer.rest_out("late", &99_u16).unwrap();
        writer.rest_out("precision", &next_precise).unwrap();
    });
    let capture = capture(&bytes);
    assert!(capture.diagnostics.is_empty());
    assert_eq!(capture.events.len(), 5);
    assert_eq!(capture.session.clock_kind, ClockKind::HostArrival);
    assert_eq!(capture.session.channels.len(), 7);
    assert_eq!(capture.session.received_samples, 13);
    for index in 0..5 {
        assert_eq!(
            capture.session.channel_id(&format!("env[{index}]")),
            Some(index)
        );
        assert_eq!(capture.session.channels[&index].samples.len(), 1);
    }
    assert_eq!(capture.session.channel_id("precision"), Some(5));
    assert_eq!(capture.session.channel_id("late"), Some(6));
    assert_eq!(
        capture.session.channels[&5]
            .samples
            .back()
            .unwrap()
            .value
            .to_bits(),
        next_precise.to_bits()
    );

    let (replayed, events, csv) = replay_csv(&capture.recording);
    assert_eq!(events, capture.events);
    assert_eq!(replayed.received_samples, 13);
    assert_eq!(replayed.channel_id("precision"), Some(5));
    assert_eq!(replayed.channel_id("late"), Some(6));
    assert_eq!(csv.lines().count(), 14);
    assert!(csv.contains("host_arrival,0,0,\"env[0]\",\"\",100,10"));
    assert!(csv.contains("host_arrival,0,0,\"env[0]\",\"\",102,11"));
    let precision_values: Vec<f64> = csv
        .lines()
        .filter(|line| line.contains(",\"precision\","))
        .map(|line| line.rsplit(',').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(precision_values, vec![precise, next_precise]);

    // Execute the shipped CLI entry point as well as testing the core exporter.
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("serialrender-cli-{}-{nonce}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let input = directory.join("capture.sr.jsonl");
    let output = directory.join("capture.csv");
    fs::write(&input, &capture.recording).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_serialrender"))
        .arg("replay")
        .arg(&input)
        .arg("--csv")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let summary = String::from_utf8(result.stdout).unwrap();
    assert!(summary.contains("channels: 7 | samples: 13"), "{summary}");
    assert!(summary.contains("PC arrival time"));
    assert_eq!(fs::read_to_string(&output).unwrap(), csv);
    fs::remove_file(output).unwrap();
    fs::remove_file(input).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[test]
fn generic_to_native_transition_preserves_recording_without_mixing_clocks() {
    let bytes = framed(|writer| {
        writer.rest_array_out("env", &[1.0_f32, 2.0]).unwrap();
        native(
            writer,
            Message::Hello {
                session_id: 42,
                name: "native".into(),
            },
        );
        native(
            writer,
            Message::Samples {
                sequence: 0,
                channel_id: 9,
                start_us: 1000,
                interval_us: 10,
                values: vec![3.0, 4.0],
            },
        );
        native(
            writer,
            Message::Channel {
                id: 9,
                name: "Voltage".into(),
                unit: "V".into(),
            },
        );
        native(
            writer,
            Message::Samples {
                sequence: 1,
                channel_id: 9,
                start_us: 1020,
                interval_us: 10,
                values: vec![5.0, 6.0],
            },
        );
        // Native mode must not convert an unrelated legacy value onto device time.
        writer.rest_out("unrelated", &12.0_f32).unwrap();
    });
    let capture = capture(&bytes);
    assert_eq!(capture.diagnostics.len(), 1);
    assert_eq!(capture.events.len(), 5);
    assert_eq!(capture.session.clock_kind, ClockKind::Device);
    assert_eq!(capture.session.session_id, Some(42));
    assert_eq!(capture.session.channels.len(), 1);
    assert_eq!(capture.session.channels[&9].name, "Voltage");
    assert_eq!(
        capture.session.channels[&9].samples.back().unwrap().value,
        6.0
    );
    assert_eq!(capture.session.received_samples, 4);
    assert_eq!(capture.session.gaps, 0);

    let (replayed, events, csv) = replay_csv(&capture.recording);
    assert_eq!(events, capture.events);
    assert_eq!(replayed.clock_kind, ClockKind::Device);
    assert_eq!(replayed.received_samples, 4);
    assert_eq!(
        csv.lines()
            .filter(|line| line.starts_with("host_arrival,"))
            .count(),
        2
    );
    assert_eq!(
        csv.lines()
            .filter(|line| line.starts_with("device,42,"))
            .count(),
        4
    );
    assert_eq!(csv.lines().count(), 7);
    assert!(csv.contains("device,42,9,\"Voltage\",\"V\",1030,6"));
}
