# SerialRender application protocol v1

SerialRender adds channel descriptions and measurement timing above the existing
[Packet Device protocol](https://github.com/Pallob-Gain/packet_device). It does not
replace Packet Device's framing, packet lengths, or CRC. The Rust implementation
is in `crates/serialrender-protocol`; the C++ implementation is in the Arduino
library.

## Transport envelope

Send each application message as a Packet Device binary array with property `sr`,
element type `uint8_t` (type ID 7), element size 1, and count equal to the payload
length. Use binary framing, enabled CRC, and CRC seed `0x0000` on both peers.
The Packet Device library supplies framing and CRC; do not add another frame or
CRC inside the application payload.

All multibyte fields **inside the SerialRender payload** are little endian.
Packet Device's own frame lengths and CRC retain their existing byte order.
Never serialize native C++ or Rust structs directly: padding and platform types
are not part of this contract.

Every payload starts with:

| Offset | Type | Meaning |
| --- | --- | --- |
| 0 | `u8` | Version, exactly `1` |
| 1 | `u8` | Kind: `1` Hello, `2` Channel, `3` Samples, `4` Subscription, `5` Compressed Samples, `6` Transfer |

Unknown versions or kinds, truncated messages, and trailing bytes are errors.
Strings are UTF-8, are not NUL terminated, and have at most 63 **bytes** each.
Empty strings are permitted; useful channel and device names are recommended.

## Hello (kind 1)

| Offset | Type | Meaning |
| --- | --- | --- |
| 2 | `u32` | Device session ID |
| 6 | `u8` | Device name byte length, N |
| 7 | `u8[N]` | Device name |

A device generates a new session ID on each boot. It reuses that ID when it
repeats its description, so the host can distinguish rediscovery from a restart.
An ID change starts a new acquisition session: clear prior channel sequence
expectations and channel descriptions. Random 32-bit IDs are sufficient for this
first version but are not globally unique device identifiers.

Example: session `0x12345678`, name `S3!`:

```text
01 01 78 56 34 12 03 53 33 21
```

## Channel (kind 2)

| Offset | Type | Meaning |
| --- | --- | --- |
| 2 | `u16` | Channel ID |
| 4 | `u8` | Sample type, exactly `1` for IEEE-754 `f32` |
| 5 | `u8` | Channel name byte length, N |
| 6 | `u8` | Unit byte length, U |
| 7 | `u8[N]` | Channel name |
| 7 + N | `u8[U]` | Unit, such as `V`, `m/s²`, or empty for dimensionless data |

Channel IDs are unique within a device session. Announce a channel before sending
its samples. Repeated descriptions with the same ID describe the same channel.
Only finite `f32` samples are supported in v1. Future numeric formats require a
protocol extension with an explicit compatibility strategy.

## Samples (kind 3)

| Offset | Type | Meaning |
| --- | --- | --- |
| 2 | `u32` | Batch sequence number for this channel |
| 6 | `u16` | Channel ID |
| 8 | `u64` | First sample's device timestamp in microseconds |
| 16 | `u32` | Interval between adjacent samples in microseconds |
| 20 | `u16` | Sample count, C, in `1..=1024` after dense transfer negotiation |
| 22 | `f32[C]` | Little-endian IEEE-754 samples |

Sample i has device timestamp `start_us + i * interval_us`. The final timestamp
must fit in `u64`. NaN and infinities are rejected. Single-sample batches may use
an interval of zero. Batches containing more than one sample must have a positive
interval. Hosts must not divide by a single-sample batch's interval without
checking it.

Timestamps describe acquisition on the device, not arrival on the PC. They are
monotonic microseconds since device boot; they are not wall-clock timestamps or
evidence of synchronization between devices. Shared timestamps across channels
can represent measurements acquired together. For irregular sampling, send
single-sample batches or split samples into groups with a common interval.

The first batch for a channel uses sequence 0. Increment once for each transmitted
batch for that channel, wrapping from `0xffffffff` to 0. Continue the sequence
across channel disable/enable and explicit firmware pause/resume. Disabled channels
do not advance their sequence. A sequence gap indicates missing **batches**, not
a known number of samples. This version does not retransmit lost batches.

The host orders each channel by **device timestamp**, regardless of packet arrival
order. A rolling 256-batch sequence window rejects duplicates and accepts delayed
batches; late arrivals fill pending gaps. Batches outside that window are rejected
with a diagnostic. The history retains the newest timestamps when full. Within
retained history, repeated identical timestamp/value pairs are ignored; conflicting
values at the same channel/timestamp reject the whole batch. Sequence numbers are
loss/duplicate diagnostics, not the plot's horizontal coordinate.

Example: sequence 7, channel `0x1234`, first timestamp 1000 us, interval 10 us,
values `[1.0, -2.5]`:

```text
01 03 07 00 00 00 34 12 e8 03 00 00 00 00 00 00
0a 00 00 00 02 00 00 00 80 3f 00 00 20 c0
```

The largest raw Samples payload is 4,118 bytes. The host uses an 8,192-byte
Packet Device parser capacity to accommodate dense frames and their metadata.
The MCU's receive parser remains 2,048 bytes because incoming controls are small;
its transmit payload buffer is 4,118 bytes.

Until the host sends `SRC=0` or `SRC=1`, companion firmware preserves the previous
256-sample raw wire limit. A larger `samples()` call is split into at most four
legacy batches with exact timestamp offsets and a separate sequence per batch.
The decoder accepts both small legacy and negotiated dense batches. The
256-**batch** reorder window is independent of the samples-per-batch limit.

## Subscription (kind 4)

| Offset | Type | Meaning |
| --- | --- | --- |
| 2 | `u16` | Channel ID |
| 4 | `u8` | Enabled: exactly `0` or `1` |

The device sends this five-byte message after each channel description and after
an enable/disable command. It acknowledges the current channel state, independently
of the global legacy streaming switch. An acknowledgment received before channel
metadata is retained without creating a misleading channel label.

## Compressed Samples (kind 5)

| Offset | Type | Meaning |
| --- | --- | --- |
| 2–21 | Same as kind 3 | Batch sequence, channel ID, first timestamp, interval, sample count |
| 22 | `u8` | Codec, exactly `1`: previous-word XOR followed by unsigned LEB128 |
| 23 | `u32` | First sample's IEEE-754 binary32 bits, little endian |
| 27 | Variable | One XOR varint for each remaining sample |

For each sample after the first, XOR its 32-bit float representation with the
previous sample's representation. Encode that unsigned XOR value in canonical
ULEB128: seven low-order bits per byte, least-significant group first, with bit
7 set when another byte follows. Zero is one byte `00`. A u32 needs at most five
bytes; the fifth byte must be at most `0f`. Redundant zero extension, overflow,
truncation, unknown codecs, extra trailing bytes, and nonfinite decoded floats
are errors. There must be exactly `C - 1` varints after the first literal word.

Each batch restarts with a literal word. Missing a batch does not change how the
next one decodes. The timestamp rules are identical to kind 3; compression does
not alter timestamp precision, sampling intervals, sequence counters, or any
finite float bit, including signed zero and subnormals. The sample count is
validated before bounded expansion into at most 1,024 float values.

Companion firmware uses kind 5 only when `SRC=1` has been negotiated and
`raw_payload_length - compressed_payload_length >= max(8, ceil(raw_payload_length / 20))`.
The codec byte and literal are included in the comparison. If this minimum
eight-byte/five-percent saving is unavailable, it sends kind 3. A size saving
does not alone establish a speed improvement on every transport; measure codec
cost and link throughput for the intended workload. See [dense transfer](high-density.md).

Example: the existing sequence 7/channel `0x1234`/1000 us/10 us metadata, with
four float words `3f800000`, `3f800001`, `3f800003`, `3f800000`:

```text
01 05 07 00 00 00 34 12 e8 03 00 00 00 00 00 00
0a 00 00 00 04 00 01 00 00 80 3f 01 02 03
```

This payload is 30 bytes instead of 38 raw bytes. Both kinds decode to the same
`Message::Samples` representation. JSONL recordings contain the decoded sample
values in the existing `Samples` event; they do not introduce a compressed-sample
recording variant or retain codec state. Transfer metadata may also be recorded.

## Transfer (kind 6)

| Offset | Type | Meaning |
| --- | --- | --- |
| 2 | `u16` | Maximum supported samples per dense batch, `1..=1024` |
| 4 | `u8` | Compression supported: exactly `0` or `1` |
| 5 | `u8` | Adaptive compression enabled: exactly `0` or `1` |

This fixed six-byte message advertises the device capability and acknowledges
the selected compression setting. Enabled requires supported. The companion
library advertises a maximum of 1,024 and support for codec 1. Its maximum is a
capability: the firmware still applies the legacy 256 limit until a valid `SRC`
command identifies a modern host. `SRC=0` and `SRC=1` both unlock dense batches.
The library emits Transfer metadata during announce and after a valid `SRC`.
Malformed commands are ignored without changing settings.

## Host commands and session lifecycle

Commands use Packet Device's existing command mechanism. The host may send CRLF
terminated text commands (`SRH\r\n`) or equivalent framed binary command packets.
Plain command text has no CRC. Telemetry remains binary and CRC protected.

| Command | Device behavior |
| --- | --- |
| `SRH` | Reset transfer negotiation to legacy raw/256, then announce Hello, Channels, Subscriptions, and Transfer; preserve session and sequences |
| `SRE=12` / `SRD=12` | Enable / disable channel 12 and acknowledge its state |
| `SRE=*` / `SRD=*` | Enable / disable every channel and acknowledge each state |
| `SRS` | Start/resume sample streaming; repeated starts are idempotent |
| `SRP` | Pause future sample streaming; keep session and channel definitions |
| `SRC=0` | Negotiate dense raw batches and acknowledge Transfer state |
| `SRC=1` | Negotiate dense adaptive lossless compression and acknowledge Transfer state |

The companion library starts streaming when `begin()` succeeds, with all channels
enabled. The desktop connects, requests `SRH`, and synchronizes its channel choices.
The serial worker requests its selected transfer mode after each native Hello;
adaptive compression is the default, and an explicit raw choice is preserved
across rediscovery. Old firmware ignores unsupported `SRC` and continues raw.
Discovery may be retried after a timeout; `SRH` does not change streaming state,
but resets transfer negotiation so a reconnecting old host does not inherit
compressed or oversized sample batches. Frames already in flight may arrive first.
Firmware announces metadata before its first samples. Old firmware that waits
for `SRS` can be started explicitly from the device command console.

Desktop **Pause** is local: keep draining the serial port, process metadata and
command replies, and discard sample values. Resume accepts new samples at their
actual device timestamps. Pause, Resume, and disconnect send no `SRP`; `SRS` and
`SRP` remain available only for explicit firmware control and CLI legacy startup.
Channel checkboxes send subscription commands independently of Pause. The board
can use `channelEnabled(id)` to skip preparing disabled measurements; `samples()`
also prevents their transmission.

Recording format v2 can include `SkippedNative` events containing channel ID,
batch sequence, and sample count, without values or sample timestamps. These
markers preserve intentional-drop and sequence diagnostics through replay. Older
readers that do not recognize this event will reject such captures explicitly.

There is no completion marker for the channel list, general command correlation
ID, clock synchronization, or guaranteed delivery in v1. Subscription messages
acknowledge channel state; custom commands define their own responses.
Hosts must tolerate delayed discovery, repeated metadata, disconnection, and
unknown channel IDs. A transport reconnect resets the Packet Device parser's
incomplete receive state; it does not by itself imply a new device session.

## Validation

Run `cargo test -p serialrender-protocol` for independent fixed payload fixtures,
all truncated prefixes, trailing bytes, unsupported fields, UTF-8 validation,
sample count limits, nonfinite samples, timestamp overflow, compressed bitwise
round trips, canonical varint bounds, and strict transfer settings. Passing these
host tests does not establish physical serial communication; hardware validation
must separately exercise the Arduino implementation through Packet Device.
