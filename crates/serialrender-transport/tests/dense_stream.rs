//! Regression coverage for dense data mixed with transfer acknowledgements and
//! framed console responses, including writes during partially received frames.
use packet_device::{DevicePacketParser, PacketWriter, DATA_TYPE_UINT8_T};
use serialrender_protocol::{encode, encode_with_compression, Message, PROPERTY};
use serialrender_transport::{Event, PacketAdapter};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

enum Expected {
    Native(Message),
    Console(String),
}

struct Fixture {
    writer: PacketWriter,
    frames: Arc<Mutex<Vec<Vec<u8>>>>,
    expected: VecDeque<Expected>,
}

impl Fixture {
    fn new() -> Self {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&frames);
        let mut writer = PacketWriter::default();
        writer.set_stream_capture_callback(move |bytes| {
            sink.lock().unwrap().push(bytes.to_vec());
            Ok(())
        });
        Self {
            writer,
            frames,
            expected: VecDeque::new(),
        }
    }

    fn native(&mut self, message: Message, compressed: bool) {
        let payload = encode_with_compression(&message, compressed).unwrap();
        self.writer
            .rest_array_bytes(
                PROPERTY,
                DATA_TYPE_UINT8_T,
                1,
                payload.len() as u16,
                &payload,
            )
            .unwrap();
        self.expected.push_back(Expected::Native(message));
    }

    fn console(&mut self, text: String) {
        self.writer.rest_out_str("console", &text).unwrap();
        self.expected.push_back(Expected::Console(text));
    }
}

fn check_event(event: Event, expected: Expected) {
    match (event, expected) {
        (Event::Message(actual), Expected::Native(expected)) => {
            // Re-encoding checks float bits, including signed zero, as well as
            // every header field. Derived f32 equality would not distinguish +/-0.
            assert_eq!(encode(&actual).unwrap(), encode(&expected).unwrap());
        }
        (Event::Diagnostic(actual), Expected::Console(expected)) => {
            assert!(actual.contains("Packet Device value \"console\""));
            assert!(actual.contains(&format!("bytes={}", expected.len())));
            assert!(actual.ends_with(&expected[..expected.len().min(256)]));
        }
        (unexpected, _) => panic!("unexpected event: {unexpected:?}"),
    }
}

fn samples(sequence: u32, count: usize) -> Message {
    Message::Samples {
        sequence,
        channel_id: (sequence % 3) as u16,
        start_us: u64::from(sequence) * 200_000 + (1_u64 << 40),
        interval_us: 100,
        values: (0..count)
            .map(|index| {
                if index % 31 == 0 {
                    -0.0
                } else {
                    (index as f32 + (sequence % 4096) as f32) / 16.0
                }
            })
            .collect(),
    }
}

#[test]
fn mixed_dense_stream_survives_fragmentation_and_concurrent_command_writes() {
    for seed in 1..=16_u32 {
        let mut fixture = Fixture::new();
        fixture.native(
            Message::Hello {
                session_id: seed,
                name: "Dense stream fixture".into(),
            },
            false,
        );
        for sequence in 0..256 {
            let compressed = (sequence / 4) % 2 == 1;
            if sequence % 4 == 0 {
                let mut console = format!("HST elapsed_us={sequence} samples=123456 compressed=0 ");
                // A frame signature and delimiter inside a string body must not
                // be interpreted as framing or a text-command boundary.
                console.push_str("\r\n<\u{0}-\u{0}*\u{0}-\u{f}>");
                console.push_str(&"x".repeat(180));
                fixture.console(console);
                fixture.native(
                    Message::Transfer {
                        max_samples: 1024,
                        compression_supported: true,
                        compression_enabled: compressed,
                    },
                    false,
                );
            }
            fixture.native(
                samples(sequence, [1, 16, 256, 1024][sequence as usize % 4]),
                compressed,
            );
        }
        let bytes: Vec<u8> = fixture.frames.lock().unwrap().concat();
        let mut parser = DevicePacketParser::new(8192).unwrap();
        parser.set_stream_capture_callback(|_| Ok(()));
        let mut adapter = PacketAdapter::new();
        let mut random = seed;
        let mut offset = 0;
        let mut fragments = 0;
        while offset < bytes.len() {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            let len = match fragments % 11 {
                0 => 1,
                1 => 2,
                2 => 9,
                3 => 2048,
                _ => random as usize % 2048 + 1,
            };
            let end = (offset + len).min(bytes.len());
            // Real transport writes commands through this same parser's writer
            // while arbitrary RX frame prefixes remain buffered.
            parser.writer().write_text_command("HST").unwrap();
            parser
                .writer()
                .write_text_command(if fragments % 2 == 0 { "SRC=1" } else { "SRC=0" })
                .unwrap();
            let report = parser.process_bytes(&bytes[offset..end]);
            assert!(
                report.errors.is_empty(),
                "seed {seed}, offset {offset}: {:?}",
                report.errors
            );
            for packet in report.packets {
                check_event(
                    adapter.adapt(packet),
                    fixture.expected.pop_front().expect("one event per frame"),
                );
            }
            offset = end;
            fragments += 1;
        }
        assert!(
            fixture.expected.is_empty(),
            "seed {seed} did not decode every frame"
        );
    }
}

#[test]
fn corrupted_dense_batch_does_not_poison_following_batch_or_console() {
    for compression in [false, true] {
        let mut fixture = Fixture::new();
        fixture.native(samples(0, 1024), compression);
        fixture.native(samples(1, 1024), compression);
        fixture.console("HST elapsed_us=5000000 samples=65536".into());
        fixture.native(
            Message::Transfer {
                max_samples: 1024,
                compression_supported: true,
                compression_enabled: !compression,
            },
            false,
        );
        fixture.native(samples(2, 1024), !compression);
        let mut frames = fixture.frames.lock().unwrap().clone();
        // Damage one sample body without changing its frame length.
        frames[1][50] ^= 0x40;
        fixture.expected.remove(1);
        let bytes = frames.concat();
        let mut parser = DevicePacketParser::new(8192).unwrap();
        let mut adapter = PacketAdapter::new();
        let mut errors = 0;
        for chunk in bytes.chunks(37) {
            let report = parser.process_bytes(chunk);
            errors += report.errors.len();
            for packet in report.packets {
                check_event(adapter.adapt(packet), fixture.expected.pop_front().unwrap());
            }
        }
        assert_eq!(errors, 1);
        assert!(fixture.expected.is_empty());
    }
}
