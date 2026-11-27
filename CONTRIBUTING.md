# Development

Keep protocol, transport, session state, and rendering independent. Firmware and
Rust must agree with `docs/protocol.md`. Update wire fixtures when deliberately
versioning the protocol, and preserve explicit encoding and bounded buffers.

Run the default checks from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

For desktop changes, also build with `--features gtk-ui` and run its smoke test.
Windows helpers are `scripts/desktop.ps1 -Action Build`, `-Action Test`, and
`-Action SmokeTest`. The smoke test exercises discovery, recording/replay, FFT,
cursor/viewport tools, and CSV/PNG export in addition to GTK initialization.
It also pauses acquisition locally and verifies continued input is discarded,
then checks recording replay preserves intentional drops without false gaps.
For firmware/protocol changes, run `scripts/test-interop.ps1` and
`scripts/build-firmware.ps1`, then validate with a real board when available.
The [CLI hardware test](apps/serialrender-cli/README.md) exercises channel
subscriptions, local pause, custom commands, and continuous streaming across
disconnect; it is ignored unless explicitly invoked with a selected test port.
For dense transfer changes, run the release transport `throughput` example and
the CLI `benchmark` command with `ESP32S3HighDensity` firmware. Compare real sample
wire bytes and MCU encoding time, include incompressible input, and report missed
generation windows separately from missing transport batches.

Do not commit `.tools`, `.artifacts`, `target`, recordings, or flash backups.
Use recordings/demo input to work on the desktop without a physical device.
State separately which tests ran on a host, compiled for a board, or exercised
the physical serial connection. See `docs/validation.md` for the initial record.
