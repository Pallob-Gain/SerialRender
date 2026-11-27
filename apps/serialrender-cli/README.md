# SerialRender CLI

Run from the repository root (or use the built `target/debug/serialrender` binary):

```sh
cargo run -p serialrender-cli -- ports
cargo run -p serialrender-cli -- probe --port COM36 --seconds 5
cargo run -p serialrender-cli -- capture --port COM36 --seconds 10 --output recordings/board.sr.jsonl
cargo run -p serialrender-cli -- demo --output recordings/demo.sr.jsonl
cargo run -p serialrender-cli -- replay recordings/demo.sr.jsonl --csv recordings/demo.csv
```

Serial defaults to 115200 baud; use `--baud` to override. On Linux use a device
such as `/dev/ttyUSB0`; on macOS use the actual `/dev/cu.*` device name.
Probe and capture accept `--parity none|odd|even`, `--stop-bits 1|2`, and
`--flow-control none|hardware`. Defaults are **8N1, no flow control**. The selected
line format is printed before acquisition. For a device configured for 8E2:

```sh
cargo run -p serialrender-cli -- capture --port COM36 --baud 230400 --parity even --stop-bits 2 --output recordings/8e2.sr.jsonl
```

Settings must match the firmware and be supported by the serial adapter. Hardware
flow control uses RTS/CTS and requires those signals to be wired. Packet Device
binary frames require eight data bits and cannot use XON/XOFF, which consumes
bytes that can appear in frame payloads. Those unsupported settings are rejected.

Probe requests `SRH` metadata and upstream `VNR`; it does not request streaming.
Capture discovers generic numeric properties and vector elements automatically.
Native SerialRender firmware is started after its Hello. Capture fails if no
numeric samples arrive. Strings/raw structures remain diagnostics. Generic
recordings identify timestamps as PC arrival time; native data uses device time.
Exiting capture or closing a connection does not pause the board.
Capture negotiates adaptive lossless compression by default; use
`--compression raw` to compare raw dense transfer. The final summary reports
measured bytes/s, samples/s, compressed packets, and sample wire-byte savings.

Output files must be new; existing recordings are never overwritten. Recordings
preserve every accepted sample and its timing source. CSV export streams the entire
recording, independent of the bounded live history. Replay currently runs as fast
as possible and provides validation/export, not timed GUI playback.
Native live histories are ordered by measurement timestamp; full streaming CSV
preserves recording event order and exposes `time_us` for downstream sorting.
Desktop intentional-drop markers are replayed without emitting CSV sample rows.

The opt-in physical-board integration test expects the supplied three-channel
example, including subscriptions and `ECH`. Close other serial applications first:

```powershell
$env:SERIALRENDER_TEST_PORT = 'COM36'
cargo test -p serialrender-cli --test hardware -- --ignored --nocapture
```

This test changes channel enable states, restores all channels enabled, verifies
local drops and command responses, and checks that disconnect leaves streaming active.

The separate high-density firmware example runs at 921600 baud. After uploading
it, compare raw and adaptive operation with a repeatable synthetic workload:

```powershell
cargo run --release -p serialrender-cli -- benchmark --port COM36 --baud 921600 --seconds 5 --pattern 0 --rate 10000
```

Patterns are 0 ADC/ramp, 1 sine, 2 random finite floats, and 3 flatline. Rate is
requested samples/s per channel (three channels). Results include firmware CPU
encoding time and missed synthetic generation windows. This test checks transport
integrity, and leaves adaptive mode selected. See [limits and measured results](../../docs/high-density.md).
Benchmark uses the high-density example's fixed 8N1 format without flow control.
