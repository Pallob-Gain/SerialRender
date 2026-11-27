# High-density sample transfer

SerialRender keeps Packet Device framing and CRC, batches measurements, and
optionally compresses the float values without losing precision. Both ends use
the same timestamps and channel subscriptions as ordinary acquisition. The
desktop decompresses before plotting, analysis, or recording, so those consumers
receive the original sample values.

## Batching and link capacity

Send a batch with a shared channel ID, first device timestamp, and sample interval.
This reduces metadata and frame overhead without removing measurements. A
negotiated batch contains up to 1,024 float32 samples. Before negotiation, the
firmware splits larger calls into legacy batches of at most 256 samples.

The pinned Packet Device writer produces exactly `42 + 4N` wire bytes for a raw
`sr` batch of N samples: 22 application-header bytes, 4N sample bytes, and 20 bytes
of Packet Device envelope/framing/CRC. This is measured by the framed host
benchmark, rather than inferred from an unframed sample buffer.

| Samples per raw batch | Wire bytes | Wire bytes per sample |
| --- | --- | --- |
| 1 | 46 | 46.00 |
| 16 | 106 | 6.63 |
| 64 | 298 | 4.66 |
| 256 | 1,066 | 4.16 |
| 1,024 | 4,138 | 4.04 |

For the current 8N1 UART configuration, each byte requires ten line bits. At
921,600 baud the arithmetic ceiling is 92,160 wire bytes/s: approximately 22,132
raw samples/s with 256-sample batches, or 22,806 with 1,024-sample batches, shared
across all channels. These ceilings exclude metadata, controls, scheduling gaps,
and other work. Three channels at 10,000 raw samples/s each exceed that link.
Native USB CDC needs separate measurement; its configured baud value does not
establish USB throughput.

Bigger batches also increase waiting time before transmission. At 10,000 samples/s,
256 measurements span 25.5 ms from first to last, before encoding and wire time.
Use the optional `SerialRenderBufferedChannel<Capacity>` helper when individual
measurements need a configurable capacity and latency limit. Its `push(actualTime,
value)` and `flushIfDue(now)` split batches at irregular intervals instead of
inventing timestamps. Calling `flushIfDue()` regularly is necessary; a blocking
write or late caller can exceed the requested latency. Independent channels need
independent helpers. See the [Arduino API](../firmware/arduino/SerialRender/README.md#dense-transfer-and-optional-buffering)
for a complete usage fragment and failure behavior.

## Adaptive lossless compression

The first float in each compressed batch is a literal IEEE-754 word. Each next
word is XORed with its predecessor and encoded as canonical unsigned LEB128.
Repeated values and some correlated measurements produce small XOR values;
unpredictable words can cost more to encode. Every finite float bit is retained,
including negative zero and subnormals. There is no quantization or decimation.
Each batch is independently decodable, so packet loss does not damage later ones.

Adaptive mode uses compression only when the complete application payload saves
at least `max(8, ceil(raw_payload_bytes / 20))` bytes. That means at least eight
bytes and five percent, including the codec overhead. Otherwise the transmitter
uses the existing raw encoding, with no increase in transmitted sample bytes.
The attempt still costs CPU time on incompressible input. After an unprofitable
attempt, the MCU sends that channel raw for 100 ms before trying again. This
limits repeated CPU work on noise while periodically checking for a change in
the signal. A successful attempt clears the cooldown; `SRC` resets probing.
Raw mode skips attempts entirely and is useful when measurement shows no benefit.

The host requests `SRC=1` for adaptive mode or `SRC=0` for raw dense transfer.
Both select the larger batch capability. The device acknowledges its capability
and setting with a Transfer message. `SRH` resets negotiation to legacy raw/256
for reconnect safety; the current host requests its selected setting again after
Hello. [The protocol specification](protocol.md) defines exact bytes and bounds.

Compare saved wire time with the added encoding/decoding work, using the intended
data and link. For UART, a saving of B bytes avoids approximately `10B / baud`
seconds on the line. This arithmetic is useful for assessing a result; it is not
an end-to-end latency measurement, since work and buffered transmission can overlap.

## Repeatable host benchmark

Run from the repository root:

```powershell
cargo run --release -p serialrender-transport --example throughput -- .artifacts/high-density/host-pipeline.csv
```

The example checks 40 cases: constant values, sine, an ADC-like signal, and finite
float bit noise; five batch sizes; raw and adaptive encoding. It verifies exact
float bits, uses real Packet Device CRC/framing, and feeds the parser in 512-byte
fragments. Its CSV measures host payload encoding and parser/adapter receiving.
It excludes the MCU, serial I/O, session history, GTK, and recording. The calculated
UART columns are theoretical line limits, not measured hardware throughput.

The local release run on 2026-11-27 measured these 256-sample frames:

| Input | Raw wire bytes | Adaptive wire bytes | Wire reduction |
| --- | --- | --- | --- |
| Constant | 1,066 | 302 | 71.7% |
| ADC-like | 1,066 | 610 | 42.8% |
| Sine | 1,066 | 823 | 22.8% |
| Float bit noise | 1,066 | 1,066 | 0%; raw fallback |

For these four cases, adaptive payload encoding took approximately 0.22–0.81 us
per batch on this PC. These host CPU results do not establish ESP32 encoding
cost, sustained acquisition rate, or overall application throughput. Rerun the
benchmark on the target computer and use the physical test below for MCU/link cost.

## Physical-device comparison

Build and upload the dedicated `ESP32S3HighDensity` example before this test.
It uses UART0 at 921600 baud, three synthetic channels, 256-sample batches, and
commands for input pattern/rate selection. The original telemetry example remains
at 115200 baud and does not implement the benchmark controls. Build/upload details
are in the [Arduino README](../firmware/arduino/SerialRender/README.md#build-and-upload).

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-firmware.ps1 -Example ESP32S3HighDensity
# After uploading that example, close other applications using COM36:
cargo run --release -p serialrender-cli -- benchmark --port COM36 --baud 921600 --pattern 0 --rate 10000 --seconds 5
```

The command compares raw and adaptive transfer, checks acknowledgments and missing
batch counts, and prints actual received bytes/s, samples/s, and compression
savings. Pattern 0 is an ADC-like ramp, 1 a sine, 2 finite float bit noise, and 3
constant. The `--rate` target is per channel, rounded by firmware to an integer
microsecond sample interval. Repeat with the data pattern closest to the intended
instrument; no one compression ratio describes all signals.

The firmware `HST` response reports its own elapsed interval, attempted samples,
wire/payload bytes, compressed batches/attempts, encoding time, and missed synthetic
generation windows. Encoding time excludes input validation, Packet Device CRC/
framing, and blocking Stream writes. Missed generation windows are different
from packets lost in transport: device timestamps retain those gaps even if the
missing-batch count is zero. This example evaluates synthetic values; it is not
a real-time sensor acquisition guarantee. The benchmark leaves adaptive mode
selected. Use `SRC=0` from the command console or `capture --compression raw`
when measurements favor raw transfer.

### Measured ESP32-S3 / COM36 results

The final 2026-11-27 run used 921600 baud, three synthetic channels requesting
10,000 samples/s each, 256-sample batches, and four-second measurement windows.
The host ran the release CLI, with concurrent receiving and command writing.

| Input | Raw received samples/s | Adaptive received samples/s | Sample wire reduction |
| --- | ---: | ---: | ---: |
| ADC/ramp | 15,023 | 26,362 | 37.3% |
| Sine | 15,011 | 14,959 | 25.0% |
| Random finite floats | 15,021 | 14,959 | 0%; raw fallback |
| Constant | 15,022 | 30,003 | 71.7% |

Rates are aggregate across all three channels and are measurements of this timed
synthetic workload, not maximum UART capacity. The raw link cannot meet the
30,000-sample/s target. This example skips whole scheduled generation windows
when it misses a deadline, so small wire-time changes can cross a scheduling
boundary. Sine compression saved bytes without increasing delivered rate here.
The small raw/auto differences for noise are not a measured speed benefit.

MCU encoding averaged about 73 us/raw batch, 110 us/ADC compressed batch,
122 us/sine compressed batch, and 79 us/constant compressed batch. The ADC run
avoided roughly 1.78 seconds of UART wire time over its firmware reporting
interval, versus approximately 15 ms of extra encoding work for the same number
of batches. This supports the measured gain on this UART; it is not a claim
about native USB or every signal. The noise cooldown limited attempts to 117 of
234 batches in its reporting window. Noise encoding still cost about 135 us/batch
on average, so explicit raw mode remains useful for known incompressible data.

All four final comparisons completed with zero detected missing batches and no
CRC diagnostics. Two earlier mode-change runs stopped on CRC errors. Mixed-stream
host regression tests did not reproduce a codec/parser error; raw RX bytes were
not captured, so the original cause is unproven. Command writes now use a separate
thread and cannot stall serial reads. The final run measured command writes up to
28.3 ms; this change removes that receive delay without claiming guaranteed
lossless delivery. Damaged frames are rejected and subsequent independent batches
remain decodable.

GTK also passed high-rate acquisition, local pause/drop/resume, recording/replay,
and CSV/PNG export with 60,000 retained samples. Recording stores decoded values;
wire compression does not compress the JSONL recording. The normal demo was
returned to COM36 at 115200 baud with the new library after benchmark testing.
