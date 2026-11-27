use packet_device::{DevicePacketParser, Packet, DATA_TYPE_STRING, DATA_TYPE_UINT8_T};
use serialrender_protocol::{decode, Message, PROPERTY};

fn transfer(enabled: bool) -> Message {
    Message::Transfer {
        max_samples: 1024,
        compression_supported: true,
        compression_enabled: enabled,
    }
}

fn noise() -> Vec<f32> {
    let mut random = 0x12345678u32;
    (0..128)
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            f32::from_bits((random & 0x807fffff) | ((random % 254 + 1) << 23))
        })
        .collect()
}

fn metadata(session_id: u32, name: &str) -> [Message; 6] {
    [
        Message::Hello {
            session_id,
            name: name.into(),
        },
        Message::Channel {
            id: 0x1234,
            name: "V".into(),
            unit: "V".into(),
        },
        Message::Subscription {
            channel_id: 0x1234,
            enabled: true,
        },
        Message::Channel {
            id: 0x1235,
            name: "I".into(),
            unit: "A".into(),
        },
        Message::Subscription {
            channel_id: 0x1235,
            enabled: true,
        },
        transfer(false),
    ]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("usage: serialrender-interop-check <cpp-output.bin>")?;
    let bytes = std::fs::read(path)?;
    let mut expected = Vec::new();
    expected.extend(metadata(0x1234_5678, "S3!")); // Initial automatic announcements.
    expected.extend(metadata(0x1234_5678, "S3!")); // SRH discovery.
    expected.push(Message::Samples {
        sequence: 0,
        channel_id: 0x1234,
        start_us: 1000,
        interval_us: 10,
        values: vec![1.0, -2.5],
    });
    expected.push(Message::Samples {
        sequence: 1,
        channel_id: 0x1234,
        start_us: 2000,
        interval_us: 10,
        values: (0..256).map(|i| i as f32 / 4.0).collect(),
    });
    expected.push(Message::Subscription {
        channel_id: 0x1234,
        enabled: false,
    });
    expected.push(Message::Samples {
        sequence: 0,
        channel_id: 0x1235,
        start_us: 5000,
        interval_us: 0,
        values: vec![2.0],
    });
    expected.push(Message::Subscription {
        channel_id: 0x1234,
        enabled: true,
    });
    expected.push(Message::Samples {
        sequence: 2,
        channel_id: 0x1234,
        start_us: 6000,
        interval_us: 0,
        values: vec![3.0],
    });
    for enabled in [false, true] {
        for channel_id in [0x1234, 0x1235] {
            expected.push(Message::Subscription {
                channel_id,
                enabled,
            });
        }
    }
    expected.extend(metadata(0x1234_5678, "S3!")); // Explicit SRP then SRH preserves identity.
    expected.extend(metadata(0x1234_5678, "S3!")); // Explicit legacy SRS resumes.
    expected.push(Message::Samples {
        sequence: 3,
        channel_id: 0x1234,
        start_us: 10000,
        interval_us: 0,
        values: vec![-3.0],
    });
    expected.push(Message::Subscription {
        channel_id: 0x1234,
        enabled: false,
    });
    expected.extend(metadata(0x8765_4321, "S3 restarted"));
    expected.push(Message::Samples {
        sequence: 0,
        channel_id: 0x1234,
        start_us: 0x1_0000_0064,
        interval_us: 0,
        values: vec![4.0],
    });

    expected.push(transfer(true));
    for (sequence, start_us, values) in [
        (
            1,
            5_000_000_000,
            [0x3f800000, 0x3f800001, 0x3f800003, 0x3f800000]
                .map(f32::from_bits)
                .to_vec(),
        ),
        (2, 6_000_000_000, vec![-0.0; 1024]),
        (3, 7_000_000_000, noise()),
    ] {
        expected.push(Message::Samples {
            sequence,
            channel_id: 0x1234,
            start_us,
            interval_us: 10,
            values,
        });
    }
    expected.push(Message::Samples {
        sequence: 4,
        channel_id: 0x1234,
        start_us: 7_100_000_000,
        interval_us: 10,
        values: noise(),
    });
    expected.push(transfer(true));
    for (sequence, start_us, values) in [
        (5, 7_200_000_000, noise()),
        (6, 7_300_000_000, vec![-0.0; 1024]),
        (7, 7_400_000_000, vec![-0.0; 1024]),
    ] {
        expected.push(Message::Samples {
            sequence,
            channel_id: 0x1234,
            start_us,
            interval_us: 10,
            values,
        });
    }
    expected.push(transfer(false));
    expected.push(Message::Samples {
        sequence: 8,
        channel_id: 0x1234,
        start_us: 8_000_000_000,
        interval_us: 10,
        values: (0..1024).map(|i| i as f32 / 4.0).collect(),
    });
    expected.extend(metadata(0x8765_4321, "S3 restarted"));
    for batch in 0..4 {
        expected.push(Message::Samples {
            sequence: 9 + batch,
            channel_id: 0x1234,
            start_us: 9_000_000_000 + u64::from(batch) * 256 * u64::from(u32::MAX),
            interval_us: u32::MAX,
            values: (batch * 256..(batch + 1) * 256)
                .map(|i| i as f32 / 4.0)
                .collect(),
        });
    }
    let base = 10_000_000_000_000;
    for (sequence, offset, interval_us, values) in [
        (0, 0, 10, vec![0.0, 1.0, 2.0, 3.0]),
        (1, 100, 10, vec![4.0, 5.0]),
        (2, 125, 0, vec![6.0]),
    ] {
        expected.push(Message::Samples {
            sequence,
            channel_id: 0x1235,
            start_us: base + offset,
            interval_us,
            values,
        });
    }
    for enabled in [false, true] {
        expected.push(Message::Subscription {
            channel_id: 0x1235,
            enabled,
        });
    }
    expected.push(Message::Samples {
        sequence: 3,
        channel_id: 0x1235,
        start_us: base + 3000,
        interval_us: 0,
        values: vec![1.0],
    });

    let mut parser = DevicePacketParser::new(8192)?;
    let mut actual = Vec::new();
    let mut console_responses = 0;
    let mut compressed_frames = 0;
    let mut largest_payload = 0;
    for byte in &bytes {
        let report = parser.process_bytes(&[*byte]);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        for packet in report.packets {
            match packet {
                Packet::Array {
                    property,
                    type_id,
                    element_size,
                    count,
                    data,
                } => {
                    assert_eq!(property, PROPERTY);
                    assert_eq!(type_id, DATA_TYPE_UINT8_T);
                    assert_eq!(element_size, 1);
                    assert_eq!(usize::from(count), data.len());
                    largest_payload = largest_payload.max(data.len());
                    if data[1] == 5 {
                        compressed_frames += 1;
                    }
                    actual.push(decode(&data)?);
                }
                Packet::Value {
                    property,
                    type_id,
                    data,
                } => {
                    assert_eq!(property, "console");
                    assert_eq!(type_id, DATA_TYPE_STRING);
                    assert_eq!(data, b"custom command received");
                    console_responses += 1;
                }
                other => panic!("unexpected C++ packet: {other:?}"),
            }
        }
    }
    assert_eq!(
        actual, expected,
        "C++ output differs from the Rust contract"
    );
    assert_eq!(console_responses, 1);
    assert_eq!(compressed_frames, 3);
    assert_eq!(largest_payload, 4118);
    for (actual, expected) in actual.iter().zip(&expected) {
        if let (Message::Samples { values: a, .. }, Message::Samples { values: e, .. }) =
            (actual, expected)
        {
            assert_eq!(
                a.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                e.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "float bits changed in C++/Rust transfer"
            );
        }
    }

    // The fixture ends with a CRC-protected sample frame. A one-bit error in
    // its CRC must be reported and that message must not reach the application.
    let mut corrupted = bytes;
    *corrupted.last_mut().ok_or("empty fixture")? ^= 1;
    parser.reset();
    let report = parser.process_bytes(&corrupted);
    assert_eq!(report.errors.len(), 1, "corrupt CRC was not rejected");
    assert_eq!(report.packets.len(), expected.len() + console_responses - 1);
    println!(
        "PASS: {} real C++ wrapper/Packet Device frames decoded bytewise in Rust; lossless compressed/raw 1024-sample blocks, incompressible fallback, legacy splitting, bounded-latency buffering, subscriptions, commands, 64-bit timestamps, session reset, and CRC checked.",
        actual.len() + console_responses
    );
    Ok(())
}
