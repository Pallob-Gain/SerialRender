# C++ / Rust interoperability check

This optional host check compiles the actual SerialRender Arduino wrapper with
the actual upstream C++ `DevicePacketParser`. A small in-memory `Stream` sends
commands one byte at a time and forces partial writes. The resulting binary
Packet Device frames are decoded one byte at a time by the published Rust
`packet-device` crate, then compared with independently specified Rust messages.

It checks automatic streaming without a host start command, discovery, individual
and wildcard channel subscriptions, strict subscription values, custom command
callbacks and framed console replies, explicit legacy start/stop, session identity,
per-channel batch sequences, 64-bit timestamps, raw and compressed 1024-sample batches,
application validation, and CRC rejection. Disabled channels emit no bytes and
do not advance their sequence; other channels continue sending. Wildcard state
also applies to channels registered later.
It also calls `end()` then `begin()` on the same wrapper object and verifies that
the new session advertises its new identity, retains declared channels, and
restarts sample sequence numbering at zero and re-enables streaming and channels.
The large batches exercise Packet Device's array count above 255 and the complete
4118-byte raw payload. Tests compare float bits (including negative zero), check
the hand-specified XOR/ULEB128 threshold fixture, and verify incompressible data
falls back to raw. A controlled host clock verifies the 100 ms per-channel compression probe
cooldown and explicit mode-reset behavior. Legacy negotiation splits large calls
into 256-sample frames, including timestamp intervals that require 64-bit offset
arithmetic. The optional
buffered channel is checked for capacity and latency flush, irregular timestamp
splitting, and pending-value removal across disable/enable. Wire byte counters are
compared with the actual partial-write Stream output.

Requirements: GNU C++17 (`g++`), Cargo, and a current Packet Device checkout. The
Arduino dependency setup places the latter at `.tools/Packet_Device`; a different
checkout can be passed explicitly:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/test-interop.ps1
powershell -ExecutionPolicy Bypass -File scripts/test-interop.ps1 -PacketDevicePath C:/src/packet_device
powershell -ExecutionPolicy Bypass -File scripts/test-interop.ps1 -Offline
```

`-Offline` uses already cached Cargo dependencies without accessing the registry.

Generated executable and binary fixtures go to `.artifacts/interop`. Rust build
output goes to `target/interop`. No serial port is opened and no device is flashed.
The standalone Rust manifest is verification tooling, not a shipped application.

The minimal Arduino String shim follows the approach of the
[upstream host reference harness](https://github.com/Pallob-Gain/packet_device/tree/main/rust-lib/tools/cpp).
ESP random and timer functions are deterministic stubs. This does **not** validate
ESP32 execution, Arduino String edge cases, FreeRTOS behavior, actual timing,
UART/USB drivers, or physical serial communication. Those require separate
hardware tests.
