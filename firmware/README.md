# Device integrations

[`arduino/SerialRender`](arduino/SerialRender/README.md) is the first firmware
integration. It targets ESP32 boards running the Espressif Arduino core and uses
the existing [`Packet_Device`](https://github.com/Pallob-Gain/packet_device)
`DevicePacketParser`; it does not duplicate that protocol implementation.

The ESP32-S3 example publishes three synthetic channels at a target rate of
100 Hz per channel. It lets the host verify channel discovery, timestamps,
sequence tracking, live plotting, and recording without external sensors. It
streams continuously by default and sends only enabled channels. The desktop
controls subscriptions while its own Pause drops incoming data locally. The
example also responds to `ECH=hello` and `FRQ=2` from the Device commands tab.

`ESP32S3HighDensity` is a separate synthetic throughput example at 921600 baud.
It exercises negotiated batching and adaptive lossless compression and exposes
MCU encoding statistics. The optional `SerialRenderBufferedChannel` helper offers
fixed-capacity and latency-based batching for individual measurements. See
[high-density transfer](../docs/high-density.md) for benchmark instructions and limits.

See the library README for installation, board/USB configuration, and the API.
See [`../docs/protocol.md`](../docs/protocol.md) for the C++/Rust payload contract.
Firmware uploads replace the board's currently installed application.
