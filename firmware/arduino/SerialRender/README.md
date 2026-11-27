# SerialRender Arduino library

An ESP32 Arduino library that publishes named `float` channels using
[`DevicePacketParser`](https://github.com/Pallob-Gain/packet_device). The desktop
and firmware share the [SerialRender v1 payload contract](../../../docs/protocol.md).

## Dependencies and installation

- Espressif **ESP32 Arduino core**, with an ESP32-S3 board selected for the demo.
- [`Packet_Device`](https://github.com/Pallob-Gain/packet_device), version 1.0.15
  or later. Install the repository as an Arduino library: its `library.properties`
  and `src` directory must be at the installed library root.
- Install this `SerialRender` directory as another Arduino library, or supply it
  explicitly to `arduino-cli --library` as the repository build script does.

The `architectures=esp32` restriction is deliberate: the current upstream parser
depends on ESP32/FreeRTOS types. This integration does not claim AVR support.

### Arduino IDE installation

Opening `examples/ESP32S3Telemetry/ESP32S3Telemetry.ino` directly does not install
the parent library. If the IDE reports `SerialRender.h: No such file or directory`,
run the following from the repository root:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-packet-device.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-arduino-libraries.ps1
```

The installer discovers the configured sketchbook and creates library junctions
for `SerialRender` (this directory) and `Packet_Device` (the pinned dependency).
Existing library directories are preserved outside the active library search
path before replacement. If Arduino IDE uses a custom sketchbook, pass it explicitly:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-arduino-libraries.ps1 -Sketchbook "D:\My Arduino"
```

Restart Arduino IDE after installation. Open **File > Examples > SerialRender >
ESP32S3Telemetry**, or reopen the repository example. Keep the repository at its
current location while using these junctions; firmware source edits are then
available to IDE builds without copying the library again.

For a manual installation, copy this whole library directory into
`<sketchbook>/libraries/SerialRender` and install Packet_Device 1.0.15 or newer
alongside it. Each installed directory must contain `library.properties` and
`src` directly. Copying only the header is insufficient because the IDE must
also compile `SerialRender.cpp` and discover Packet_Device.

### Build and upload

Select the actual board and
USB mode before uploading. For a board connected through its native USB port,
enable **USB CDC On Boot**. For a USB-to-UART bridge connected to UART0, leave
USB CDC disabled so `Serial` selects the UART. COM36 identifies the serial port,
not which connector or flash/PSRAM configuration the board uses.

The command-line build uses a pinned Packet_Device checkout and keeps build
output, temporary files, and the Arduino CLI configuration inside the repository.
It reads your installed ESP32 core and passes both library paths explicitly, so
it does not require or change the sketchbook installation.
From the repository root on Windows:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-packet-device.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-firmware.ps1
```

The default FQBN is `esp32:esp32:esp32s3` with UART0, a 4 MB flash layout, and
PSRAM disabled. This matches the COM36 USB-to-UART connection for the initial
integration. Override `-Fqbn` for the actual board configuration. Native USB
users can pass `-Fqbn 'esp32:esp32:esp32s3:CDCOnBoot=cdc'`. The build script also
accepts `-ArduinoCli`, `-ArduinoData`, and `-PacketDevicePath` overrides.
Use `-Example ESP32S3HighDensity` for the 921600-baud throughput example; its
separate output is `.artifacts/arduino/ESP32S3HighDensity/output`.

The pinned Packet_Device revision is
`153518bf3369dc5b91512bc7558886442d043f8f` (Arduino library 1.0.15).
The script needs an installed ESP32 Arduino core; the initial build uses 3.3.10.
Binaries are written to `.artifacts/arduino/output`. To upload a completed build
with the same board options, run:

```powershell
arduino-cli --config-file .artifacts/arduino/arduino-cli.yaml upload --port COM36 --fqbn esp32:esp32:esp32s3 --input-dir .artifacts/arduino/output firmware/arduino/SerialRender/examples/ESP32S3Telemetry
```

Use the full path to `arduino-cli.exe` if it is installed with Arduino IDE but
absent from `PATH`. Uploading replaces the existing firmware. Close desktop
connections to COM36 before uploading. USB devices can re-enumerate on another
port during upload.

## Application API

```cpp
#include <SerialRender.h>

SerialRender telemetry;
bool ready = false;

void setup() {
  Serial.begin(115200);
  ready = telemetry.addChannel(0, "Voltage", "V") &&
          telemetry.begin(Serial, "My instrument");
}

void loop() {
  if (!ready) { delay(100); return; }
  telemetry.poll();
  if (telemetry.streaming() && telemetry.channelEnabled(0)) {
    telemetry.sample(0, SerialRender::nowMicros(), 3.3f);
  }
  delay(10);
}
```

- `begin(stream, name, sessionId = 0)` attaches an initialized Arduino `Stream`.
  It creates the parser after the Arduino runtime starts. A zero session argument
  generates a boot session ID using `esp_random()`. Streaming starts immediately;
  the first `poll()` announces the device, channels, and enabled states.
- `addChannel(id, name, unit)` registers one of at most 16 channels. Duplicate IDs
  and invalid metadata are rejected. Names and units are valid UTF-8 with at most
  63 bytes each; the device and channel names must be nonempty.
- `poll(maxBytes = 256)` processes a bounded amount of received data and handles
  metadata requests, subscriptions, and custom commands. Call it regularly,
  including when all channels are disabled or an explicit device stop is active.
- `sample(id, timestampUs, value)` sends one timestamped measurement.
- `samples(id, startUs, intervalUs, values, count)` sends 1–1024 evenly spaced
  measurements from the caller's array. The array is consumed synchronously and
  need not outlive the call. Only finite IEEE-754 `float` values are accepted.
  Before dense transfer is negotiated, calls larger than 256 samples are split
  into legacy batches, each with its own sequence and exact timestamp offset.
- `channelEnabled(id)` reports whether the PC has subscribed to that channel.
  Check it before reading a sensor or preparing a batch. `sample()` and `samples()`
  also reject disabled channels without sending or advancing their sequence.
- `announce()` sends the device hello, channel descriptions, and enabled states.
- `streaming()` is initially true. It reflects explicit legacy `SRS`/`SRP`
  commands; the desktop's normal Pause/Resume controls do not change it.
- `onCommand(name, callback)` registers a custom command after `begin()`. The
  callback may take no arguments (`void handler()`) or a value (`void handler(String)`).
  Names must be three uppercase ASCII letters/digits; `SRH`, `SRS`, `SRP`, `SRE`,
  `SRD`, and `SRC` are reserved. Registrations last until `end()`.
- `sendConsole(message)` sends a framed UTF-8 text reply of at most 256 bytes,
  displayed in the desktop device command console. Call it after command callbacks
  return, as shown by the demo, and check the result for write failures.
- `transmissionFailures()` counts failed packet writes observed by the wrapper.
- `transferStats()` returns sample batch/count totals, compressed batch/attempt counts,
  raw-equivalent and sent payload bytes, payload encoding microseconds, and actual
  wire bytes accepted by the Stream. Payload/sample counters count transmission
  attempts; check the failure counter. Encoding time excludes validation, Packet
  Device framing/CRC, and Stream blocking. Wire bytes include metadata and console
  responses. `resetTransferStats()` starts a new measurement window.
- `end()` detaches the stream. Channel registrations are retained; a subsequent
  `begin()` starts a new session, resets channel sequence counters to zero, and
  enables all registered channels.

`bool` results must be checked in production firmware. A successful send means
the bytes were accepted by the local Stream, not acknowledged by the desktop.

## Host control and measurement timing

The device starts streaming independently of the PC. The desktop's **Pause**
drops incoming samples locally while continuing to read serial data, metadata,
acknowledgments, and command replies. It does not stop MCU sampling or sending.

| Command | Device action |
| --- | --- |
| `SRH` | Announce identity, channel descriptions, and enabled states. |
| `SRE=0` / `SRD=0` | Enable / disable channel ID 0. |
| `SRE=*` / `SRD=*` | Enable / disable all current and subsequently registered channels. |
| `SRS` / `SRP` | Explicit legacy global start / stop, available through the console. |
| `SRC=1` / `SRC=0` | Negotiate dense adaptive-compressed / dense raw sample transfer. |
| `ECH=hello` | Demo: reply with `hello` in the device console. |
| `FRQ=2` | Demo: change generated waveform frequency to 2 Hz (range 0.1–20 Hz). |

Send these commands as CRLF-terminated text. The upstream binary command frames
also support the no-argument commands. A valid enable/disable request returns a
SerialRender `Subscription` message for each affected channel, even when its
state was already correct. Unknown IDs and malformed subscription values are
ignored. Channel enable state is independent of an explicit legacy global stop.

Custom callbacks run synchronously inside `poll()`. Keep them short; store the
requested setting or a pending reply and perform expensive work after `poll()`
returns. Do not call `poll()` or `end()` recursively from a callback.

Sample timestamps are microseconds from the device's monotonic clock, provided
by `esp_timer_get_time()`. Each channel has its own wrapping 32-bit batch
sequence number. The PC orders samples using these device timestamps, including
when batches arrive late. A sequence advances once per attempted batch transmission;
disabled channels and invalid batches do not advance it. Enabling a channel,
pausing the desktop, or explicitly stopping/starting does not reset it.
Retransmitted metadata carries the same
session ID. A new boot session tells the host to start a new acquisition epoch.

The demo evaluates synthetic waveforms at exact device timestamps, sends batches
of ten samples, and targets 100 Hz per channel. Batching keeps serial traffic
below the capacity of a 115,200-baud UART. Disabled channels skip generation and
transmission; enabling them resumes with current device times and no buffered
backlog. For real sensors, collect measurements
independently of transport and send batches with their actual acquisition times;
this example does not promise hard real-time sensor sampling.

## Resource and concurrency boundaries

The wrapper has a fixed 4,118-byte payload buffer, a fixed 16-channel table, and a
2,048-byte parser receive buffer. The upstream parser allocates its receive
buffer and command maps, so this library is not allocation-free. Packet Device
adds its own framing and CRC around the explicitly encoded payload bytes.

Only **one active SerialRender instance** is supported because the upstream
parser's stream and command callbacks are plain function pointers. Call every
method from the same task and never from an interrupt. Stream writes are
synchronous and can block according to the selected Arduino transport. Partial
writes are completed; a zero-byte write aborts the current packet and increments
the failure counter. The protocol does not provide delivery acknowledgements or
automatic retransmission. Do not mix `Serial.print` diagnostics into this stream.

The demo's fixed buffers and these limits suit the initial integration. Pin the
upstream Packet_Device commit when reproducible firmware builds are required.

## Dense transfer and optional buffering

Batching is the first optimization: a shared timestamp/interval and one Packet
Device frame carry many samples. Dense batches hold up to 1024 float32 samples.
The host sends `SRC=1` to permit lossless previous-value XOR/ULEB128 compression;
the MCU selects it only when the complete payload saves at least eight bytes and
5%. Otherwise it sends the existing raw encoding. This preserves every finite
float bit, including negative zero, and never expands a transmitted sample payload.
After an attempted block fails the savings threshold, that channel sends raw
blocks for 100 ms before trying compression again. This bounds repeated codec
work on persistent noise. A successful compressed block clears the cooldown;
`SRC=0`, `SRC=1`, and `begin()` reset it. Very small blocks that cannot possibly
meet the savings threshold skip the codec without starting a cooldown. A signal
that becomes compressible during cooldown is still sent losslessly as raw data.
Each block is independently decodable, so losing a block does not desynchronize
compression for subsequent blocks. Compression does cost CPU time; byte savings
alone are not a universal speed guarantee, particularly on fast native USB links.

`SRC=0` explicitly selects dense raw blocks. A new `SRH` resets the connection to
legacy raw/256-sample transfer, so an older host does not inherit compression from
a previous connection. The new host renegotiates after Hello. The Transfer message
advertises the 1024-sample capability and acknowledged compression setting.

For individual measurements, use the optional accumulator:

```cpp
#include <SerialRenderBufferedChannel.h>

SerialRender telemetry;
SerialRenderBufferedChannel<128> voltage(telemetry, 0, 10000);

// In setup(): initialize Serial, register channel 0, and call telemetry.begin().
// In the acquisition task after each real measurement:
bool queued = voltage.push(actualMeasurementTimeUs, measuredVoltage);
// In the normal loop, even if no new measurement is ready:
telemetry.poll();
bool flushed = voltage.flushIfDue(SerialRender::nowMicros());
```

The helper owns `Capacity` floats and flushes on capacity, elapsed latency, or an
interval change. It preserves actual irregular timestamps by splitting batches;
it does not infer missing measurements. Call `flushIfDue()` frequently: its latency
limit depends on caller scheduling and blocking Stream writes, not an interrupt
deadline. Check return values. Disabled/global-stopped channels clear pending data,
including a disable/enable cycle occurring between helper calls. A failed send is
not retried automatically. Create independent helpers for independent channels.

### Throughput example

`ESP32S3HighDensity` generates three synthetic channels, initially requesting
10,000 samples/s/channel with 256-sample batches over UART0 at 921600 baud. Set
the desktop baud rate to match. Raw traffic at this requested rate exceeds the
UART's capacity; the example counts skipped generation windows as `missed` and
preserves timestamp gaps. This is an intentional transport stress workload,
not a guarantee of real sensor acquisition performance.

| Command | Example action |
| --- | --- |
| `PAT=0` | ADC-like integer ramp, default. |
| `PAT=1` | Smooth sine waves. |
| `PAT=2` | Deterministic finite float bit noise, stressing raw fallback. |
| `PAT=3` | Constant values. |
| `RAT=10000` | Requested samples/s/channel; 100–50000, rounded to an integer microsecond interval. |
| `HRS` | Reset counters and measurement interval. |
| `HST` | Print measured samples, payload/wire bytes, compression count, encoding time, and skipped generation windows. |

Compare `SRC=0` and `SRC=1` using the same pattern and rate after `HRS`. Use the
reported elapsed interval when calculating rates. For 8N1 UART, a payload-byte
saving avoids approximately ten wire bits per byte; compare that saved wire time
against encoding cost. Native USB CDC needs separate measurements because its
baud setting does not establish USB throughput. The baseline `ESP32S3Telemetry`
example remains at 115200 baud with its original three 100-Hz channels.
