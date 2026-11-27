# serialrender-transport

Owns serial I/O on separate reader and command-writer threads and uses the actual `packet-device` crate
for CRC-checked parsing and command transmission. `Config` selects port, baud rate,
data bits, parity, stop bits, and flow control. `Config::new(port, baud_rate)` uses
8N1 without flow control. `validate()` checks the format before opening a port,
and `line_description()` provides a readable summary for UI and diagnostics.
The desktop and CLI consume the same typed events. A `PacketAdapter` automatically
recognizes ordinary numeric Packet Device traffic as well as SerialRender's
native channel/sample protocol.

Packet Device requires eight data bits to preserve binary frame bytes. XON/XOFF
software flow control is rejected because its control bytes can occur in payloads.
Supported parity choices are none, odd, and even, with one or two stop bits and
either no flow control or hardware RTS/CTS. Device firmware, adapter support, and
wiring must match the selected format. Settings apply when opening the connection;
the host does not silently change the firmware's UART format. DTR is not asserted
on open, preserving the existing connection/reset behavior.

## Automatic channels

- A scalar such as `restOut("voltage", value)` creates a channel named `voltage`.
- An array such as `restArrayOut("env", values, 5)` creates `env[0]` through
  `env[4]`. Each array is a vector snapshot; its elements are **not** assumed to
  be successive samples of one signal. Repeated names identify the same channels.
- Supported wire numeric types are signed/unsigned integers of 8, 16, 32, and
  64 bits, the ESP32 32-bit int/long aliases, float32, float64, and booleans.
  Numeric payloads are decoded explicitly as little endian. Values retain f64
  precision internally; integer magnitudes above 2^53 may round when converted.
- Generic values use monotonically increasing **host arrival time** relative to
  connection start. Their timing does not establish device sampling rate, device
  synchronization, or missing-sample counts. Equal host microsecond timestamps
  are advanced by one microsecond to preserve ordering.
- Numeric vectors have at most 64 elements per packet. Generated channel names
  have at most 320 UTF-8 bytes and contain no control characters; this allows the
  packet's full property name plus an array index suffix. Invalid numeric
  widths, NaN/infinity, or over-limit vectors produce diagnostics, not partial data.
- Strings, text lines, and raw structs stay diagnostics because their numeric
  fields cannot be inferred from the packet's type. CSV/text parsing is not
  enabled by this adapter. Avoid scalar property names that collide with an
  array's generated `name[index]` names.
- `sr` arrays are reserved for the native SerialRender protocol. Once a valid
  native message arrives, the connection uses native telemetry until reconnect;
  unrelated properties remain diagnostics so host and device clocks never mix.

The public `PacketAdapter::adapt_at` method permits deterministic tests or other
ordered byte transports to provide connection-relative arrival timestamps.

## Worker and commands

- 8192-byte parser capacity; 50 ms serial timeout; partial state resets after 2 s idle.
- Bounded 512-event, 32-command, and 32-outgoing-write queues. A driver command
  write cannot block the receive loop; output saturation is reported explicitly.
- Sustained consumer backpressure ends acquisition with an explicit error.
- Closing a connection joins the worker and releases the port without changing
  the device's streaming state. Local acquisition pause is handled by consumers
  that continue draining events and discard sample values.
- No automatic reconnect yet; reconnect explicitly to start a new handshake.
- `Probe` sends the upstream demonstration's `VNR` command. `Describe`, `Start`,
  and `Pause` use the SerialRender protocol commands.
- `SetChannel { channel_id, enabled }` sends `SRE=<id>` or `SRD=<id>`.
  `SetAllChannels(bool)` uses a single wildcard command for all channels.
  Native `Message::Subscription` events acknowledge the resulting device state.
- `Compression(bool)` negotiates adaptive lossless or raw dense batches through
  `SRC=1` / `SRC=0`. The worker repeats the selected mode after Hello, because
  discovery resets firmware to legacy raw output. Generic-only input receives no
  automatic compression command. Valid compressed packets become ordinary Samples
  events before consumers see them.
- `Connection::traffic()` reports received bytes, decoded sample counts, native
  packet counts, and sample wire bytes versus equivalent raw frames. These include
  incoming samples intentionally discarded by a paused viewer.
  It also tracks the longest command-write duration for benchmark diagnostics.
- One initial description request is sent when the port opens. The worker does
  not periodically poll a generic source or require metadata to emit observations.
- `Text(String)` sends one explicit console command through Packet Device's text
  writer. Commands must be nonempty, at most 256 UTF-8 bytes, and contain no control
  characters. Invalid commands produce a diagnostic without closing the port.

`cargo test -p serialrender-transport` checks real Packet Device framing across
byte-by-byte reads and CRC corruption, automatic legacy channel discovery, all
numeric representations, validation, and generic/native mode selection. It does
not require attached hardware.

Run `cargo run --release -p serialrender-transport --example throughput -- .artifacts/high-density/host-pipeline.csv`
to benchmark payload encoding and the actual CRC/framing/fragmented receive path.
This CPU-only benchmark does not establish serial or GUI throughput.
