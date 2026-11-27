# serialrender-protocol

The shared SerialRender v1 application payloads. This crate has no dependency on
serial ports, GTK, or Packet Device's parser. It encodes and validates `Hello`,
`Channel`, timestamped `Samples`, channel `Subscription` acknowledgments, and
`Transfer` capabilities/settings.
The transport carries these bytes
as the Packet Device `uint8_t` array property `sr`.

```rust
use serialrender_protocol::{decode, encode, Message};

let message = Message::Channel {
    id: 0,
    name: "Voltage".into(),
    unit: "V".into(),
};
let payload = encode(&message)?;
assert_eq!(decode(&payload)?, message);
# Ok::<(), serialrender_protocol::ProtocolError>(())
```

Read [the wire specification](../../docs/protocol.md) before implementing a new
device or host. The integration tests contain handwritten payload fixtures and
check malformed input, numeric representation, string bounds, and timestamp
overflow, including strict 0/1 subscription state validation. `CMD_ENABLE` and
`CMD_DISABLE` name the `SRE=<id|*>` and `SRD=<id|*>` text commands. Samples retain
their device microsecond timestamps; sequence numbers track transmission gaps
independently of display ordering.

## Dense sample transfer

Raw kind 3 samples retain the existing wire layout, now with a decoder limit of
1,024 samples per batch (`MAX_SAMPLES`). A raw maximum payload is 4,118 bytes;
Packet Device framing adds its own overhead. Senders must respect the receiver's
negotiated limits. Companion firmware preserves smaller legacy batches until the
host selects a transfer setting through `SRC=0` (raw) or `SRC=1` (adaptive).

`encode_with_compression(&message, true)` considers the lossless kind 5 encoding.
It uses the same 22-byte timing/channel/sequence header as kind 3, then codec ID
1, the first IEEE-754 binary32 word as four little-endian bytes, and canonical
ULEB128 representations of each subsequent word XOR its predecessor. Each batch
is independent; neither a lost packet nor a subscription change invalidates a
later batch. Negative zero and subnormal values preserve their original bits.
Finite-value validation remains mandatory; NaN and infinities are rejected.

Adaptive encoding selects kind 5 only when the complete payload saves at least
`max(8, ceil(raw_length / 20))` bytes. Otherwise it emits ordinary kind 3, reusing
the buffer allocation. This is a size threshold, not a universal speed guarantee:
benchmark the intended baud rate and sample distribution to compare processing
cost with saved transmission time. `encode()` always emits the raw canonical
representation, while `validate()` checks messages without allocating a payload.

Both wire encodings decode to `Message::Samples`, keeping plotting, timestamp
ordering, and recording independent of the transport encoding. Decoding bounds
the sample count before expansion, rejects noncanonical/overflowing varints and
unknown codec IDs, and requires the payload to end exactly after the final value.

Kind 6 is a six-byte `Transfer` message: version, kind, maximum batch count as
little-endian u16, supported flag, enabled flag. Flags are exactly 0 or 1;
enabled requires supported. `CMD_COMPRESSION` names the `SRC` text command.

The compression fixtures include handwritten cross-language bytes, every
truncated fixture prefix, malformed varints, finite random IEEE words, signed
zero/subnormals, maximum batches, and incompressible raw fallback. For framing
and timing measurements, run the transport crate's `throughput` example in release.

```powershell
cargo test -p serialrender-protocol
```
