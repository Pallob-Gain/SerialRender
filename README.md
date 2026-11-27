# SerialRender

A Rust desktop serial plotter with a companion Arduino C++ telemetry library.
SerialRender uses [Packet Device](https://github.com/Pallob-Gain/packet_device)
for packet framing and CRC checks, with a small versioned telemetry protocol
for channel discovery, device timestamps, and batched samples.

High-density transfer supports negotiated batches of up to 1,024 samples and
adaptive, lossless compression. The desktop's **Auto compression** control
negotiates the mode, falls back to raw data when compression does not help, and
shows actual receive rates and wire-byte savings. See [high-density transfer](docs/high-density.md)
for the firmware buffer helper, link limits, and repeatable benchmarks.

**Status: working foundation, not a finished plotting product.** The repository
contains a GTK4 live plotter, a diagnostic/recording CLI, and an ESP32-S3 example.
The first implementation focuses on an independently testable acquisition path.

## Project layout

```text
apps/
  serialrender-desktop/     GTK4 UI, live serial plots, synthetic demo
  serialrender-cli/         Port discovery, probing, recording, replay, CSV
crates/
  serialrender-protocol/    Versioned telemetry messages and wire codecs
  serialrender-core/        Bounded history, session state, recording/replay
  serialrender-transport/   Serial worker using packet-device
firmware/
  arduino/SerialRender/     Arduino library and ESP32-S3 telemetry example
docs/                      Architecture, protocol, setup, validation
scripts/                   Repeatable builds and checks
tests/interop/             C++/Rust interoperability checks
```

Each application, crate, and firmware component has its own README.

## Try it without hardware

Install a current stable Rust toolchain, then run from this directory:

```sh
cargo test --workspace
cargo run -p serialrender-cli -- demo --output recordings/demo.sr.jsonl
cargo run -p serialrender-cli -- replay recordings/demo.sr.jsonl --csv recordings/demo.csv
```

Output files must be new. Pick another filename when repeating these examples.
The CLI and libraries build without GTK. Linux serial builds need the libudev
development package (`libudev-dev` on Ubuntu/Debian).

For the desktop on Windows with an MSVC GTK4 installation:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -GtkRoot C:\gtk
```

The desktop starts with three synthetic signals. The helper sets GTK paths for
its process and repairs relocated pkg-config prefixes in a local copy. It does
not alter the GTK installation. See [setup](docs/getting-started.md) for other
platforms and [desktop details](apps/serialrender-desktop/README.md).

## Connect an ESP32-S3

The supplied example uses UART0 at 115200 baud and three generated signals at
100 samples/second/channel. The signals are demonstrations, not sensor readings.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-packet-device.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-firmware.ps1
```

Builds require an installed Arduino CLI and Espressif Arduino core. Follow the
[firmware instructions](firmware/README.md) to upload; uploading replaces the
board's application. COM36 is a local example port, never an automatic default.

To build from **Arduino IDE**, install the libraries into its sketchbook first:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-arduino-libraries.ps1
```

Restart Arduino IDE, then open **File > Examples > SerialRender > ESP32S3Telemetry**.
Opening the repository's `.ino` file alone does not make `SerialRender.h`
discoverable. The build script above supplies library paths explicitly; IDE
builds use the sketchbook installation. See the [Arduino library README](firmware/arduino/SerialRender/README.md)
for a custom sketchbook location and installation details.

After uploading:

```powershell
cargo run -p serialrender-cli -- ports
cargo run -p serialrender-cli -- probe --port COM36
cargo run -p serialrender-cli -- capture --port COM36 --seconds 10 --output recordings/board.sr.jsonl
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -Port COM36
```

Only one application should open the port at a time. Use **Add channel** to define
channels by native device ID or Packet Device property before connecting. Set
their display names, units, and enabled states, and turn **Auto-discover** off for
a fixed channel list. **Channels** saves and loads reusable profiles.

The desktop can also discover incoming numeric channels automatically. Ordinary Packet Device scalars become
named channels; vectors become `name[0]`, `name[1]`, and so on. No channel list
or SerialRender-specific firmware wrapper is required for those packets.
The companion library adds measurement timestamps, units, batch sequences, and
acknowledged channel subscriptions. Native history follows device timestamp order,
including delayed batches. Unchecking a channel tells the board to stop sending it.
Pause drops incoming samples on the PC while the board and command connection
remain active. Use **Commands** for custom commands such as `ECH=hello` or
`FRQ=2` with the example firmware. The port picker scans connected COM ports on
startup and includes a refresh icon beside the picker.
The connection bar's **Settings** popover selects baud rate, parity, stop bits, and flow
control before connecting. Defaults are 115200 baud, 8N1, and no flow control.
Packet Device requires eight data bits; RTS/CTS is available for devices wired
for hardware flow control. Settings must match the firmware.
See [manual channels and automatic discovery](docs/channel-discovery.md) for details.

Use **Data logging** to choose an output file and start or stop a session log
(JSONL, which can be reopened) or a continuous CSV log for spreadsheets. The panel
shows the active file, elapsed time, and saved sample count. Logging writes new
accepted samples independently of the plot's bounded history. Pause discards new
sample values locally, so that interval is also absent from the data log.

In the **Waveforms** header, choose **Shared plot** to draw enabled channels
together on one Y axis, or **Separate plots** for individual plots with aligned
time axes and independent automatic Y scales. The layout can change during
acquisition and logging.

The **A / B / C scans** view adds a waveform view, a trace intensity image, and
a gated raster map for a selected native channel. Configure trace timing, gate,
and raster dimensions, then apply the setup. Missing samples remain blank;
axes use device-time delay and raster indices. See [scan views](docs/scan-views.md)
for mapping, setup files, replay, and current timing/position limits.

## Implemented and planned

Implemented: manual channel definitions and saved profiles, optional automatic
numeric channel discovery, CRC checks, native timestamped
batches, timestamp ordering, bounded buffers, up to 64 channels, acknowledged native
channel enable/disable controls, local acquisition pause, stacked/overlaid
plots, zoom/pan, live follow/freeze, two cursors, automatic/manual vertical range,
session/CSV data logging, opening captures, CSV/PNG export, serial line settings,
a command console, and
[FFT/RMS/frequency analysis](docs/signal-analysis.md). Dense drawing preserves
per-pixel extrema; recordings retain the acquired values.

Next: trigger acquisition, filters and channel math, saved workspaces, timed
playback, automatic reconnection, general command correlation, GPU rendering
benchmarks, packaging, and broader board/OS validation.
GTK4 currently draws plots with Cairo. Performance targets are not yet claimed.

See [architecture](docs/architecture.md), [wire protocol](docs/protocol.md),
[development](CONTRIBUTING.md), and [validation results](docs/validation.md).

## License

SerialRender is MIT licensed. Packet Device is a separate MIT-licensed dependency;
its source is fetched at a pinned commit for reproducible firmware builds.
