//! Measure host CPU cost of payload encoding and the real Packet Device receive path.
//!
//! cargo run --release -p serialrender-transport --example throughput --
//!   .artifacts/high-density/host-pipeline.csv
//! These measurements exclude UART/USB transfer, MCU work, GTK, and recording.
use packet_device::{DevicePacketParser, PacketWriter, DATA_TYPE_UINT8_T};
use serialrender_protocol::{encode_with_compression, Message, PROPERTY};
use serialrender_transport::{Event, PacketAdapter};
use std::hint::black_box;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const PARSER_CAPACITY: usize = 8192;
const READ_CHUNK_BYTES: usize = 512;

fn waveform(pattern: &str, count: usize) -> Vec<f32> {
    let mut random = 0x9e37_79b9_u32;
    (0..count)
        .map(|index| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            let phase = index as f64 * std::f64::consts::TAU / 1000.0;
            match pattern {
                "constant" => 1.0,
                "sine" => phase.sin() as f32,
                "adc12" => {
                    (2048.0 + (100.0 * phase.sin()).round()) as f32 + (random % 5) as f32 - 2.0
                }
                // All exponent/sign/mantissa bits can vary, but never NaN/Inf.
                "noise" => {
                    let bits = if random & 0x7f80_0000 == 0x7f80_0000 {
                        random ^ 0x0080_0000
                    } else {
                        random
                    };
                    f32::from_bits(bits)
                }
                _ => unreachable!(),
            }
        })
        .collect()
}

fn frame(payload: &[u8]) -> Result<Vec<u8>> {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&bytes);
    let mut writer = PacketWriter::default();
    writer.set_stream_capture_callback(move |chunk| {
        sink.lock()
            .expect("frame sink lock")
            .extend_from_slice(chunk);
        Ok(())
    });
    // Avoid the generic writer's per-element allocations when building a byte array.
    writer.rest_array_bytes(
        PROPERTY,
        DATA_TYPE_UINT8_T,
        1,
        payload.len() as u16,
        payload,
    )?;
    drop(writer);
    let bytes = Arc::try_unwrap(bytes)
        .expect("writer dropped its callback")
        .into_inner()
        .expect("frame sink lock");
    Ok(bytes)
}

fn parse_frame(
    parser: &mut DevicePacketParser,
    adapter: &mut PacketAdapter,
    wire: &[u8],
    mut consume: impl FnMut(Message),
) -> Result<()> {
    for chunk in wire.chunks(READ_CHUNK_BYTES) {
        let report = parser.process_bytes(black_box(chunk));
        if let Some(error) = report.errors.first() {
            return Err(format!("Packet Device parse error: {error}").into());
        }
        for packet in report.packets {
            match adapter.adapt(packet) {
                Event::Message(message) => consume(message),
                unexpected => {
                    return Err(format!("unexpected decoded event: {unexpected:?}").into())
                }
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let argument = std::env::args().nth(1);
    if matches!(argument.as_deref(), Some("--help" | "-h")) {
        println!("Usage: cargo run --release -p serialrender-transport --example throughput -- [output.csv]");
        println!("CPU-only, real Packet Device CRC/framing and fragmented reads; excludes hardware, rendering, recording.");
        return Ok(());
    }
    let path = PathBuf::from(
        argument.unwrap_or_else(|| ".artifacts/high-density/host-pipeline.csv".into()),
    );
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut output = BufWriter::new(std::fs::File::create(&path)?);
    writeln!(output, "pattern,batch_samples,mode,wire_bytes,raw_wire_bytes,wire_saving_percent,compressed,iterations,read_chunk_bytes,encode_us_per_batch,receive_us_per_batch,receive_msamples_per_s,wire_limit_samples_per_s_at_115200,wire_limit_samples_per_s_at_921600")?;
    println!("Host CPU benchmark: Packet Device CRC + fragmented parsing + adapter; no serial I/O, GTK, or disk recording.");
    for count in [1, 16, 64, 256, 1024] {
        for pattern in ["constant", "sine", "adc12", "noise"] {
            let values = waveform(pattern, count);
            let message = Message::Samples {
                sequence: 7,
                channel_id: 2,
                start_us: 1_000_000,
                interval_us: 100,
                values: values.clone(),
            };
            let raw_wire_bytes = frame(&encode_with_compression(&message, false)?)?.len();
            for (mode, compression) in [("raw", false), ("auto", true)] {
                let payload = encode_with_compression(&message, compression)?;
                let wire = frame(&payload)?;
                let compressed = payload[1] == 5;
                let iterations = (1_048_576 / count).clamp(2048, 131_072);
                let mut parser = DevicePacketParser::new(PARSER_CAPACITY)?;
                let mut adapter = PacketAdapter::new();
                let mut verified = 0;
                parse_frame(&mut parser, &mut adapter, &wire, |decoded| {
                    let Message::Samples {
                        sequence,
                        channel_id,
                        start_us,
                        interval_us,
                        values: decoded,
                    } = decoded
                    else {
                        panic!("expected samples");
                    };
                    assert_eq!(
                        (sequence, channel_id, start_us, interval_us),
                        (7, 2, 1_000_000, 100)
                    );
                    assert_eq!(decoded.len(), values.len());
                    assert!(decoded
                        .iter()
                        .zip(&values)
                        .all(|(a, b)| a.to_bits() == b.to_bits()));
                    verified += 1;
                })?;
                assert_eq!(verified, 1);

                let encode_started = Instant::now();
                for _ in 0..iterations {
                    black_box(encode_with_compression(black_box(&message), compression)?);
                }
                let encode_us = encode_started.elapsed().as_secs_f64() * 1e6 / iterations as f64;
                let mut decoded_frames = 0_u64;
                let mut decoded_samples = 0_u64;
                let receive_started = Instant::now();
                for _ in 0..iterations {
                    parse_frame(&mut parser, &mut adapter, &wire, |decoded| {
                        if let Message::Samples { values, .. } = decoded {
                            decoded_frames += 1;
                            decoded_samples += values.len() as u64;
                            black_box(values);
                        }
                    })?;
                }
                let receive_seconds = receive_started.elapsed().as_secs_f64();
                assert_eq!(decoded_frames, iterations as u64);
                assert_eq!(decoded_samples, (iterations * count) as u64);
                let receive_us = receive_seconds * 1e6 / iterations as f64;
                let msamples_per_second = decoded_samples as f64 / receive_seconds / 1e6;
                let saving = (1.0 - wire.len() as f64 / raw_wire_bytes as f64) * 100.0;
                // UART 8N1 has ten line bits per byte. These are arithmetic ceilings,
                // not observed serial throughput or combined encode/transmit timing.
                let line_limit = |baud: f64| baud / 10.0 / wire.len() as f64 * count as f64;
                writeln!(output, "{pattern},{count},{mode},{},{raw_wire_bytes},{saving:.3},{compressed},{iterations},{READ_CHUNK_BYTES},{encode_us:.3},{receive_us:.3},{msamples_per_second:.3},{:.3},{:.3}", wire.len(), line_limit(115200.0), line_limit(921600.0))?;
                println!("{pattern:8} n={count:4} {mode:4}: {:4} wire B, {saving:5.1}% saved, encode {encode_us:6.2} us, receive {msamples_per_second:6.2} M samples/s", wire.len());
            }
        }
    }
    output.flush()?;
    println!("CSV: {}", path.display());
    Ok(())
}
