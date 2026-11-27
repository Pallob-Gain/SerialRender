use packet_device::{DevicePacketParser, Packet, PacketWriter};
use serialrender_protocol::Message;
use serialrender_transport::{validate_text_command, Event, PacketAdapter};
use std::sync::{Arc, Mutex};

fn scalar(name: &str, type_id: u8, data: Vec<u8>) -> Packet {
    Packet::Value {
        property: name.into(),
        type_id,
        data,
    }
}

fn array(name: &str, type_id: u8, width: u8, count: u16, data: Vec<u8>) -> Packet {
    Packet::Array {
        property: name.into(),
        type_id,
        element_size: width,
        count,
        data,
    }
}

fn observation(event: Event) -> (u64, Vec<(String, f64)>) {
    match event {
        Event::Observed { time_us, values } => (time_us, values),
        other => panic!("expected observed values, got {other:?}"),
    }
}

#[test]
fn framed_legacy_arrays_and_late_scalar_discover_stable_names() {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let sink = bytes.clone();
    let mut writer = PacketWriter::default();
    writer.set_stream_capture_callback(move |packet| {
        sink.lock().unwrap().extend_from_slice(packet);
        Ok(())
    });
    writer
        .rest_array_out("env", &[10.0_f32, 20.0, 30.0, 40.0, 50.0])
        .unwrap();
    writer
        .rest_array_out("env", &[11.0_f32, 21.0, 31.0, 41.0, 51.0])
        .unwrap();
    writer.rest_out("temperature", &23.125_f64).unwrap();
    let bytes = bytes.lock().unwrap();
    let mut parser = DevicePacketParser::new(4096).unwrap();
    let mut adapter = PacketAdapter::new();
    let mut received = Vec::new();
    for &byte in bytes.iter() {
        let report = parser.process_bytes(&[byte]);
        assert!(report.errors.is_empty());
        for packet in report.packets {
            received.push(observation(adapter.adapt_at(packet, 100)));
        }
    }
    assert_eq!(received.len(), 3);
    assert_eq!(
        received.iter().map(|(time, _)| *time).collect::<Vec<_>>(),
        vec![100, 101, 102]
    );
    for index in 0..5 {
        assert_eq!(
            received[0].1[index],
            (format!("env[{index}]"), (index + 1) as f64 * 10.0)
        );
        assert_eq!(
            received[1].1[index],
            (format!("env[{index}]"), (index + 1) as f64 * 10.0 + 1.0)
        );
    }
    assert_eq!(received[2].1, vec![("temperature".into(), 23.125)]);
    assert!(!adapter.is_native());
}

#[test]
fn every_numeric_type_uses_explicit_width_and_little_endian() {
    let cases = vec![
        (
            1,
            9_007_199_254_740_992_u64.to_le_bytes().to_vec(),
            9_007_199_254_740_992.0,
        ),
        (
            2,
            (-9_007_199_254_740_992_i64).to_le_bytes().to_vec(),
            -9_007_199_254_740_992.0,
        ),
        (3, 3_000_000_001_u32.to_le_bytes().to_vec(), 3_000_000_001.0),
        (4, (-123_456_i32).to_le_bytes().to_vec(), -123_456.0),
        (5, 60001_u16.to_le_bytes().to_vec(), 60001.0),
        (6, (-12345_i16).to_le_bytes().to_vec(), -12345.0),
        (7, vec![250], 250.0),
        (8, vec![(-101_i8) as u8], -101.0),
        (9, (-123_456_i32).to_le_bytes().to_vec(), -123_456.0),
        (
            10,
            3_000_000_001_u32.to_le_bytes().to_vec(),
            3_000_000_001.0,
        ),
        (11, 1.25_f32.to_le_bytes().to_vec(), 1.25),
        (
            12,
            1.000_000_000_000_01_f64.to_le_bytes().to_vec(),
            1.000_000_000_000_01,
        ),
        (13, (-123_456_i32).to_le_bytes().to_vec(), -123_456.0),
        (
            14,
            3_000_000_001_u32.to_le_bytes().to_vec(),
            3_000_000_001.0,
        ),
        (16, vec![0], 0.0),
        (16, vec![1], 1.0),
    ];
    let mut adapter = PacketAdapter::new();
    for (type_id, bytes, expected) in cases {
        let (_, values) = observation(adapter.adapt_at(scalar("value", type_id, bytes), 0));
        assert_eq!(values, vec![("value".into(), expected)], "type {type_id}");
    }
}

#[test]
fn malformed_numeric_data_cannot_create_partial_observations() {
    let mut adapter = PacketAdapter::new();
    let cases = [
        scalar("short", 12, vec![0; 4]),
        scalar("bool", 16, vec![2]),
        scalar("nan", 11, f32::NAN.to_le_bytes().to_vec()),
        scalar("infinity", 12, f64::INFINITY.to_le_bytes().to_vec()),
        array("wrong_width", 11, 8, 1, vec![0; 8]),
        array("wrong_length", 11, 4, 2, vec![0; 4]),
        array("empty", 11, 4, 0, Vec::new()),
        array("too_many", 11, 4, 65, vec![0; 65 * 4]),
        array(
            "nan_later",
            11,
            4,
            2,
            [1.0_f32.to_le_bytes(), f32::NAN.to_le_bytes()].concat(),
        ),
        scalar("", 7, vec![1]),
        scalar("control\nname", 7, vec![1]),
        scalar(&"x".repeat(321), 7, vec![1]),
        array(&"x".repeat(318), 7, 1, 1, vec![1]),
    ];
    for packet in cases {
        assert!(matches!(adapter.adapt_at(packet, 0), Event::Diagnostic(_)));
    }
    let (time, values) = observation(adapter.adapt_at(scalar("good", 7, vec![1]), 0));
    assert_eq!(
        time, 0,
        "rejected packets must not advance the observation clock"
    );
    assert_eq!(values, vec![("good".into(), 1.0)]);
}

#[test]
fn raw_structures_and_strings_stay_diagnostics() {
    let mut adapter = PacketAdapter::new();
    for packet in [
        scalar("mdt", 0, vec![0; 900]),
        scalar("version", 15, b"Packet Device".to_vec()),
        scalar("unknown", 200, vec![1]),
        array("structs", 0, 4, 1, vec![0; 4]),
        Packet::Text(b"a,b,c\r\n".to_vec()),
    ] {
        assert!(matches!(adapter.adapt_at(packet, 0), Event::Diagnostic(_)));
    }
}

#[test]
fn native_messages_take_precedence_only_after_valid_decoding() {
    let mut adapter = PacketAdapter::new();
    assert!(matches!(
        adapter.adapt_at(array("sr", 7, 1, 2, vec![99, 1]), 0),
        Event::Diagnostic(_)
    ));
    assert!(!adapter.is_native());
    observation(adapter.adapt_at(scalar("voltage", 11, 3.3_f32.to_le_bytes().to_vec()), 10));
    let hello = Message::Hello {
        session_id: 8,
        name: "native".into(),
    };
    let payload = serialrender_protocol::encode(&hello).unwrap();
    let event = adapter.adapt_at(array("sr", 7, 1, payload.len() as u16, payload), 20);
    assert!(matches!(event, Event::Message(message) if message == hello));
    assert!(adapter.is_native());
    assert!(matches!(
        adapter.adapt_at(scalar("voltage", 11, 3.3_f32.to_le_bytes().to_vec()), 30),
        Event::Diagnostic(_)
    ));
}

#[test]
fn vector_limit_and_utf8_name_limit_are_supported() {
    let mut adapter = PacketAdapter::new();
    let (_, values) = observation(adapter.adapt_at(array("v", 7, 1, 64, (0..64).collect()), 0));
    assert_eq!(values.len(), 64);
    assert_eq!(values[63], ("v[63]".into(), 63.0));
    let unicode = "温".repeat(106) + "ab";
    assert_eq!(unicode.len(), 320);
    let (_, values) = observation(adapter.adapt_at(scalar(&unicode, 7, vec![2]), 1));
    assert_eq!(values[0].0, unicode);
}

#[test]
fn text_console_accepts_one_bounded_command() {
    for command in ["VNR", "SET:value=3.3", "LED=1", &"x".repeat(256)] {
        assert!(validate_text_command(command).is_ok());
    }
    for command in [
        "",
        "   ",
        "VNR\r\nSRS",
        "hello\0world",
        "tab\tvalue",
        &"x".repeat(257),
        &"温".repeat(86),
    ] {
        assert!(validate_text_command(command).is_err());
    }
}
