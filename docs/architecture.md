# Architecture

SerialRender has two deliverables and one shared contract: the Rust desktop/CLI,
the Arduino library, and the telemetry format in [protocol.md](protocol.md).

```mermaid
flowchart LR
    Firmware[Arduino application] --> Library[SerialRender C++ library]
    Library <--> Parser[DevicePacketParser]
    Parser <--> Serial[USB serial / UART]
    Serial <--> Worker[Rust serial worker + packet-device]
    Worker --> Session[Session state and history]
    Session --> GUI[GTK4 drawing]
    Worker --> Recording[Desktop / CLI recording]
    Recording --> Replay[Replay / CSV export]
```

## Boundaries

`serialrender-protocol` defines payloads independently of serial I/O or GTK.
The wire format explicitly encodes numeric fields; no C++/Rust struct layouts
are shared. The Arduino wrapper supports 16 described channels and float32 batches;
the desktop core now supports up to 64 channels and f64 values internally.
Dense transfer negotiates up to 1,024 values per batch and lossless XOR/ULEB128
compression. Legacy output remains raw with at most 256 samples. Both encodings
decode into the same sample messages; rendering and recording remain independent
of the codec. See [density and throughput](high-density.md) for measured limits.

Serial configuration is explicit: baud, data bits, parity, stop bits, and flow
control are applied when opening the port. Validation requires eight data bits
and rejects XON/XOFF because arbitrary binary payload bytes must remain intact.
The desktop exposes supported parity/stop-bit choices and optional RTS/CTS.

`serialrender-transport` owns the Packet Device parser on a receive worker and
sends framed commands through a separate writer so a driver write cannot delay
incoming telemetry. UI commands and outgoing writes travel through bounded queues;
decoded events use a
bounded event queue. Sustained consumer backpressure terminates acquisition with
an error instead of silently dropping messages. Acquisition does not wait for a
plot redraw. There is no automatic retransmission or reconnect in this version.

`serialrender-core` holds bounded live history, checks device session/channel
state, orders native samples by their device timestamps, and tracks batch sequences.
It rejects duplicate batches and accepts delayed batches within a bounded
256-sequence window, correcting pending gap counts when they arrive.
A sequence gap reports missing batches, not an exact count of lost samples.
Native device timestamps define measurement time. Generic Packet Device numbers
produce named observations with explicitly labeled PC arrival time. Unknown
native IDs acquire provisional labels until metadata arrives. A different boot
ID or timing source clears live state. Measurement and arrival clocks are not mixed.
Channel profiles separate source bindings (native IDs or raw property names) from
display labels and units. They can seed empty channels before data arrives and
restrict acquisition to a fixed list. Profiles survive device resets; firmware
metadata remains separate from user labels. A profile selects one clock kind.

The desktop and CLI record accepted messages before they fall out of live history. The
versioned JSONL stream retains accepted sample values and can be validated
or exported without loading the entire capture into memory. File writes and
queue failures are reported. This is not a durability guarantee against power
loss; periodic flushes do not perform an fsync.
The desktop can also stream accepted sample events directly to a CSV log. CSV
contains timestamps and current display labels but does not retain the full
session metadata/drop events needed for replay. Both formats write new events
independently of retained history, report file errors, and close on disconnect.

Desktop Pause keeps the event consumer running but discards sample values.
Native sequence-only drop markers distinguish this from missing packets during
recording replay. Metadata, acknowledgments, and command responses remain active.
Channel choices send enable/disable requests to native firmware; confirmed device
state is separate from the user's desired checkbox state. Profile subscriptions
are reconciled through a bounded queue, including channels registered after the
initial handshake. The desktop keeps live setup separate from Demo and replay;
recordings include setup changes so exported labels remain reproducible.

The GTK4 application consumes the same events and core state. Widgets and Cairo
drawing run on GTK's main thread, with bounded event polling. The initial renderer
offers stacked/overlaid channels, cursor/viewport tools, and per-pixel extrema
reduction. Statistics and bounded FFT updates are throttled separately from drawing.
A later renderer can replace it without modifying the protocol, serial worker,
or recording format.

Optional firmware channel buffers collect fixed-size batches and flush partial
batches at a configured latency. UART writes are still synchronous; production
sensor code must schedule acquisition independently when a write could overrun
its sampling deadline. Buffering and compression do not guarantee a physical
sampling rate or bypass the serial link's bit-rate limit.

## Firmware

The Arduino wrapper owns a `DevicePacketParser` and uses a `Stream` as transport.
All calls must run from one task; the upstream callback interface permits only
one active wrapper instance. It targets ESP32 Arduino initially, not all Arduino
architectures. Fixed limits bound channels, strings, and payload buffers.

Streaming starts at `begin()`. `SRH` describes the device, channels, and enabled
states; `SRE=<id>` / `SRD=<id>` change a channel subscription, with `*` for all.
Legacy `SRS` / `SRP` explicitly control the whole stream from the command console;
desktop Pause and disconnect do not send them. Custom three-character commands
can be registered through the library and respond through its console output.
The demo batches ten points per enabled channel at 100 Hz. This keeps
framing overhead comfortably below 115200-baud UART capacity. Real sensor code
must timestamp when it measures values and should batch without inventing
timestamps for missed physical samples.

CRC detects accidental corruption; it does not authenticate a device. Protocol
validation and CRC checks do not guarantee lossless delivery. Tests separately
cover codecs, the actual Packet Device envelope, C++ interoperability, and the
physical ESP32-S3 connection.

## Next milestones

1. Add trigger capture, signal math/filtering, and saved layouts.
2. Add timed replay, reconnect, and general command correlation/timeouts.
3. Benchmark throughput and latency with defined channel/rate workloads.
4. Benchmark the existing display reduction and evaluate an accelerated renderer.
5. Package and validate on Windows, Linux, and macOS; expand firmware targets.
