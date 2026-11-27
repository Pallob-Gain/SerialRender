# Initial validation — 2026-11-27

This record distinguishes host tests, compilation, and actual device execution.
It is a small functional validation, not a throughput or long-duration benchmark.

## Environment

- Windows, Rust 1.97.1, stable x86_64 MSVC toolchain.
- GTK 4.16.7 installed at `C:\gtk`; Rust gtk4 0.10.3.
- Packet Device Rust crate 0.1.0.
- Arduino ESP32 core 3.3.10 and Packet_Device commit
  `153518bf3369dc5b91512bc7558886442d043f8f` (1.0.15).
- ESP32-S3 revision 0.2, 16 MB physical flash, CH343 USB/UART on COM36.
- Generic `esp32:esp32:esp32s3` build, UART0, 115200 baud, PSRAM disabled.
  The demo uses the generic 4 MB flash/partition layout, within the physical flash.

## Host checks

- `cargo test --workspace --locked`: 10 tests passed (6 protocol, 3 core,
  1 real Packet Device framing test).
- `cargo fmt --all -- --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- GTK build and GTK Clippy with `-D warnings`: passed.
- GTK demo smoke: three channels, 606 buffered samples, exit 0.
- CLI synthetic three-second recording/replay: 900 samples, zero missing batches;
  CSV contained 900 data rows plus its header.
- C++/Rust host interoperability: 14 frames / 1,512 bytes from the actual Arduino wrapper and upstream parser,
  fragmented input, partial output writes, maximum sample batch, pause/resume,
  new-session sequence reset, and corrupted CRC checked by the published Rust parser.

The interop harness substitutes host Arduino/ESP runtime stubs. It complements
the device test below; it does not prove FreeRTOS, USB/UART, or real-time behavior.

## Physical device test

1. The pre-existing firmware answered `VNR` with `Packet Device` and emitted
   valid `env`/`mdt` packets. This established the existing protocol connection.
2. Read all 16,777,216 flash bytes into the local backup listed below before upload.
3. Compiled the SerialRender example: 312,223 bytes reported program storage and
   25,108 bytes static RAM. Uploaded it to COM36; uploader verified written hashes.
4. Ran a ten-second Rust CLI capture: three discovered channels, **2,980 samples**,
   **zero reported missing batches**, and **zero diagnostics**. Counts were 1000,
   990, and 990; the capture deadline can end between channel batches.
5. Replayed that capture and exported CSV: all 2,980 samples retained, 2,981 CSV
   lines including the header.
6. Ran the GTK hardware smoke on the same board: **three channels and 1,500
   buffered samples**, exit 0.
7. A subsequent two-second metadata probe received descriptions and no samples,
   confirming that the GUI shutdown paused the stream.
8. Restored the complete original 16 MB flash backup. The flasher verified its
   hash successfully, and a fresh probe again received `VNR`, `env`, and `mdt`
   responses from the original firmware. The board is left running it; upload
   the example again to use SerialRender channel discovery and plotting.

GTK emitted a GIO warning about a missing manifest belonging to an existing
Windows application package. The smoke tests completed successfully. No general
GPU compatibility, performance, installer, or Linux/macOS device result is claimed.
GitHub Actions is configured; remote CI has not been run in this session.

## Local artifacts

These are ignored by Git and stay on this computer:

- `.artifacts/hardware/esp32s3-com36-original.bin` — full original flash backup.
  SHA-256: `47E2AF6FC1E561A9B1F3A3C75A933885A8A733426200C327C04139BA71789115`.
- `.artifacts/hardware/esp32s3-capture.sr.jsonl` — physical-device capture.
- `.artifacts/hardware/esp32s3-capture.csv` — its full CSV export.
- `.artifacts/hardware/restore.log` — original-firmware restoration log.
- `.artifacts/arduino/output/` — compiled demo firmware binaries.
- `.artifacts/desktop/` — latest GTK smoke output logs.
- `.artifacts/interop/` — host C++ executable and cross-language frame fixture.

The flash backup can contain device configuration. Keep it local; it is not a
source artifact or a binary intended for other boards.

## Arduino IDE library discovery fix

The initial explicit-path CLI build did not install libraries for Arduino IDE.
After a reported `SerialRender.h` lookup failure, installed sketchbook junctions
using `scripts/install-arduino-libraries.ps1` and compiled successfully using the
IDE's own configuration, without `--library` or `--libraries` overrides.
The compiler discovered SerialRender 0.1.0 and Packet_Device 1.0.15 under
`C:\Users\pallo\Documents\Arduino\libraries` with the ESP32-S3 QIO configuration.
The log is `.artifacts/arduino-ide/compile.log`.

The previous Packet_Device 1.0.14 directory was preserved intact at
`C:\Users\pallo\Documents\Arduino\SerialRender-library-backups\20261127-094327-57bbac3a\Packet_Device`.
Local installer checks verified preservation of existing content and repeat runs
without replacing correctly installed junctions. Restart Arduino IDE so its
library/example menus refresh. The installed junctions refer to this checkout.

## Automatic discovery and inspection tools — 2026-11-27

- 29 non-GTK tests pass: 13 core/analysis, 8 transport/framing/discovery,
  6 native protocol fixtures, and 2 end-to-end CLI integration tests.
- Two GTK renderer tests pass: narrow peaks survive display reduction, and
  extreme finite f64 values keep axis calculations finite.
- Workspace and GTK Clippy with warnings denied pass; formatting passes.
- Generic input is tested through actual Packet Device framing and fragmented
  reads, adapter discovery, bounded history, recording, replay, and the CLI CSV
  command. The fixture retains 13 CSV data rows even with a one-sample live buffer.
- A regression fixture identified a one-ULP JSON replay error. Enabling
  serde_json's `float_roundtrip` preserves the tested f64 values exactly.
- Old v1 physical-device capture still replays with all 2,980 samples; new v2
  files support both native messages and named generic observations.
- Known signals verify RMS, calibrated FFT amplitudes, dominant frequencies,
  Nyquist scaling, flatline handling, jitter rejection, and bounded FFT size.
- Updated demo GUI smoke passes: 516 samples, synthetic generic discovery,
  host-timing FFT guard, recording/replay, CSV/PNG export, viewport/cursors, FFT.
- COM36 currently runs the user's SerialRender demo firmware. CLI capture
  received 2,380 samples over eight seconds with zero reported gaps/diagnostics;
  its v2 replay/CSV preserved all samples. No firmware upload was needed.
- Updated GUI hardware smoke on COM36 passes: 1,350 samples, three channels,
  recording/replay, CSV/PNG export, and viewport/cursor checks.

New local artifacts:

- `.artifacts/hardware/autodiscovery.sr.jsonl` and `.csv`: native device capture.
- `.artifacts/desktop/tools-1795774212833/`: demo smoke capture, CSV, and plot PNG.
- `.artifacts/desktop/tools-1795774293518/`: updated GUI hardware smoke artifacts.

Generic Packet Device discovery was verified with framed host fixtures and
synthetic GUI observations; the current COM36 run verifies native telemetry.
The Windows GIO manifest warning noted above remains nonfatal. Trigger capture,
filtering, saved layouts, timed playback, and automatic reconnection remain
future work.

## Timestamp ordering, subscriptions, and local pause — 2026-11-27

- 43 non-GTK tests and six GTK state/renderer tests pass. Core fixtures cover
  delayed batches, timestamp sorting, bounded retention, atomic conflicts,
  sequence wrap, late gap correction, subscription discovery, and drop replay.
- Workspace and GTK Clippy with warnings denied pass; workspace formatting passes.
- The real C++ library and upstream DevicePacketParser generated 39 frames
  (2,221 bytes) decoded by the Rust interop checker. These include continuous
  startup, individual/wildcard subscriptions, defaults for future channels,
  custom commands, console replies, and 64-bit timestamps.
- Arduino ESP32-S3 compilation succeeds: 321,763 bytes of program storage and
  25,188 bytes of global data with Espressif core 3.3.10.
- Backed up the board's current 16 MiB flash before this update to
  `.artifacts/hardware/esp32s3-com36-before-subscriptions.bin`, SHA-256
  `C29D123586A4B673DA1E9052453BB7E671A95BA7A967C63FAE845AE1A323C782`.
  This is distinct from the original, earlier Packet Device firmware backup.
- Uploaded the updated example on COM36; esptool verified the written hashes.
  The board is left running this updated SerialRender example, all channels enabled.
- The opt-in physical hardware test passes. Each channel initially supplied 80
  samples in the baseline window. Disabling channel 1 resulted in 80 samples each
  from channels 0 and 2, and none from channel 1. Reenabling restored its stream.
- During an 800 ms local pause, the board supplied 240 samples which were dropped
  without changing retained history. Resume continued with zero reported gaps.
  Disabling all channels suppressed samples while metadata and `ECH` replies
  still worked. Disconnect/reconnect received samples without a Start command.
- GTK hardware smoke passes with 1,050 retained samples and actual local
  pause/drop/resume, recording/replay, CSV/PNG export, viewport, and cursor checks.
  Demo smoke passes with 1,071 retained samples and FFT. The pause check measures
  elapsed time from its actual callback, so first-window rendering delays do not
  collapse independent test timers into the same event-loop iteration.

Artifacts: `.artifacts/hardware/subscriptions-check.log`,
`subscriptions-upload.log`, and `subscriptions-backup.log`; GTK hardware output
is `.artifacts/desktop/tools-1795775199935/`, and demo output is
`.artifacts/desktop/tools-1795775219814/`. The existing Windows GIO manifest warning
remains nonfatal. Device timestamp ordering is verified with deterministic delayed
packet fixtures; the live UART run verifies the full device/desktop integration.

## High-density transfer — 2026-11-27

- 53 non-GTK tests and six GTK tests pass, including bounded dense decoding,
  malformed varints, exact finite-float bits, 1,024-sample recording/pause markers,
  and transfer-state recording seeds. Workspace and GTK Clippy with warnings
  denied and formatting checks pass.
- The new mixed-stream tests check 6,160 frames across random fragment sizes,
  interleaved console/configuration messages, command writes during partial reads,
  and independent recovery after corrupt raw or compressed frames.
- C++/Rust interoperability passes 71 frames / 19,244 bytes, including maximum
  compressed/raw batches, legacy splitting, buffering, and controlled-clock
  tests of the 100 ms unprofitable-compression cooldown.
- The release CPU benchmark validates 40 cases through actual Packet Device
  framing/CRC and parsing. `.artifacts/high-density/host-pipeline.csv` contains
  measured encoding/receiving times and wire sizes; it excludes serial, MCU,
  GTK, and recording time.
- ESP32-S3 builds pass. The high-density example uses 320,051 program bytes and
  28,548 global-data bytes; the updated normal demo uses 326,151 and 28,532.
- Backed up the current full 16 MiB flash before density testing to
  `.artifacts/high-density/esp32s3-before-density.bin`, SHA-256
  `BB3DCB32F4D71504B405D67DDA2360AFA63DD7E3D9E475B60809D84D43FA8A39`.
- Final hardware results are in `.artifacts/high-density/duplex-pattern-0.txt`
  through `duplex-pattern-3.txt`. At 921600 baud, ADC/ramp throughput increased
  from about 15,023 to 26,362 samples/s with 37.3% fewer sample wire bytes. Constant
  data reached 30,003 samples/s with 71.7% savings. Sine saved 25% of bytes without
  increasing this timed workload's received rate. Noise stayed raw.
- Two earlier benchmark attempts stopped on CRC diagnostics near mode changes.
  No codec/parser fault was reproduced by the mixed-stream tests. Serial command
  writes were separated from reading; all four final hardware comparisons then
  passed without CRC diagnostics or detected packet gaps. The original error
  cause is not established because raw RX bytes were not captured. Final command
  writes took up to 28.3 ms, justifying their separation from the receive loop.
- Final high-rate GTK smoke passes with 60,000 retained samples; artifacts are
  `.artifacts/desktop/tools-1795776812915/`. Restored the updated normal demo at
  115200 baud, verified the upload hashes, and reran the opt-in physical
  subscription/pause/command/reconnect test successfully (240 deliberate drops,
  zero gaps). Normal-rate GTK smoke passes with 1,060 samples; artifacts are
  `.artifacts/desktop/tools-1795776913257/`. The board is left in this normal demo.

See [high-density transfer](high-density.md) for the exact workload, CPU cost,
source-deadline misses, link ceilings, and limits on these measurements. All
benchmark artifacts and firmware backups remain local and ignored by Git.

## Manual channel setup and optional discovery — 2026-11-27

- 62 non-GTK tests and 16 GTK state/renderer tests pass. New coverage checks
  channels created before data arrives, labels independent of source bindings,
  manual-only filtering, late firmware registration, subscription queue ordering,
  profile validation and size bounds, reconnects, and Demo/replay isolation.
  CLI integration tests verify native and generic manual labels in CSV exports.
- Workspace and GTK Clippy with warnings denied and workspace formatting pass.
- GTK smoke submits the actual Add channel form and verifies the waiting channel.
  The demo run also checks pause/drop/resume, generic discovery, FFT, recording,
  replay, CSV/PNG export, and viewport/cursor tools; 1,137 samples were retained.
- COM36 at 115200 baud passes with a manual-only profile for native IDs 0 and 2.
  The profile filename contains a space, exercising script argument handling.
  The UI retained 780 samples across exactly two channels, kept their custom names
  and units through firmware metadata, received enabled acknowledgments, and
  restored the profile through recording/replay. CLI replay exported all 780
  samples under those custom labels with zero reported sequence gaps.
- A subsequent independent four-second CLI capture received 400 samples each
  from IDs 0 and 2 and none from ID 1, with zero gaps or diagnostics. This checks
  actual device subscriptions in addition to desktop filtering.
- A final default-profile GTK hardware run restored all three channels and
  retained 1,060 samples. The board remains on the existing normal telemetry
  example, all channels enabled. No firmware upload was needed for this feature.

Local artifacts: `.artifacts/manual-channels/bench profile.json`,
`device-subscriptions.sr.jsonl`, and `desktop-replayed.csv`; manual-profile GUI
artifacts are `.artifacts/desktop/tools-1795777953473/`, demo artifacts are
`.artifacts/desktop/tools-1795777978740/`, and the final default-profile hardware
run is `.artifacts/desktop/tools-1795777992394/`. The Windows GIO manifest warning
remains nonfatal. Generic property bindings were tested with host fixtures;
the physical board tests used native SerialRender messages.

## Data logging interface and serial settings — 2026-11-27

- 66 non-GTK tests and 23 GTK tests pass; workspace and GTK Clippy with warnings
  denied and formatting checks pass. Serial tests check defaults, CLI forwarding,
  selected driver-builder settings, and rejection of binary-incompatible formats
  before opening a port.
- Logging tests cover device and host timestamps, custom labels and CSV escaping,
  paused/disabled channel filtering, 21,000 saved rows beyond the 20,000-sample
  plot history, existing-file protection, repeated Start, final status, bounded
  console snapshots, and simulated write/flush failures in both file formats.
- Demo GTK smoke passes with serial controls initialized to 57600 baud, even
  parity, two stop bits, and RTS/CTS. It checks that the controls produce the same
  configuration as the startup arguments. The actual logging Start/Stop callbacks
  produce two deterministic CSV rows, then a separate live-demo phase produces
  189 rows. The run retains 1,386 samples and exercises the existing FFT and plot
  tools. Artifacts: `.artifacts/desktop/tools-1795778467396/`.
- Physical GTK smoke passes on COM36 at 115200 baud, 8N1, no flow control.
  Session logging replays 1,210 samples across three channels with zero reported
  gaps. After that log closes, the actual CSV Start/Stop controls save another
  190 live samples with device timestamps, channel IDs, names, and units. The
  final history contains 1,400 samples. Artifacts:
  `.artifacts/desktop/tools-1795778480351/`, including `capture.sr.jsonl`,
  `ui-data-log.csv`, and `live-data-log.csv`.
- Nondefault parity, stop bits, and RTS/CTS were checked through host configuration
  and UI tests; the connected firmware was tested only with its existing 8N1
  configuration. No firmware upload was needed. All three board channels remain
  enabled. Native file dialogs compile against GTK4; smoke supplies paths directly
  and does not automate the operating system's file picker.

The existing Windows GIO manifest warning remains nonfatal. Log writes flush
periodically and on stop/disconnect; these checks do not establish crash/power-loss
durability or benchmark disk throughput at maximum serial rates.

## A-, B-, and C-scan views — 2026-11-27

- 76 non-GTK tests and 29 GTK tests pass. New scan tests cover timestamp-derived
  placement independent of packet segmentation, missing/late samples, frame
  isolation, atomic conflicts and invalid inputs, bounded memory, serpentine
  ordering, and complete-gate amplitude/RMS/mean/peak-delay metrics.
- State tests cover pause/disabled-channel holes, late initial metadata, device
  restarts, gate-only edits, validated setup files, and 24,000 samples reconstructed
  from a full recording despite 20,000-sample plot retention. A wrong scan interval
  reports a mapping error while leaving the time recording openable.
- Renderer tests cover peak-preserving B-scan reduction, C-scan missing gates and
  serpentine placement, sparse traces, and extreme finite values in all three
  modes. Workspace/GTK Clippy with warnings denied and formatting checks pass.
- GTK smoke exercises the actual scan settings, A/B/C selector, setup save/load,
  and PNG export controls. A synthetic 64-trace × 64-sample fixture deliberately
  omits one trace and one gate sample: the accumulator contains 4,031 samples,
  and those two C-scan cells stay missing. A/B/C exports were visually inspected.
  An initial smoke lookup needed to traverse GTK's collapsed expander explicitly;
  the corrected control test passes.
- Demo smoke passes with 1,542 retained samples and existing FFT/logging/plot
  checks. Artifacts: `.artifacts/desktop/tools-1795779489821/`, including
  `scan-a.png`, `scan-b.png`, `scan-c.png`, and `scan-setup.json` from the synthetic
  fixture, plus B/C exports derived from the live demo stream.
- COM36 smoke passes at 115200 baud, 8N1, no flow control, with 1,500 retained
  samples. It maps retained native timestamps and exports `live-scan-b.png` and
  `live-scan-c.png`. Artifacts: `.artifacts/desktop/tools-1795779514039/`.
  The board remains on its normal three-channel demo; no firmware upload occurred.

The hardware check validates telemetry mapping and rendering, not an ultrasonic
instrument, calibrated material depth, or measured probe position. Current scans
use configured microsecond timing and raster indices, as described in
[scan views](scan-views.md). The existing nonfatal Windows GIO warning remains.

## Modern desktop workspace — 2026-11-27

- Reworked the native GTK shell, navigation, channel cards, metric cards,
  connection/plot settings, logging panels, command console, and plot styling.
  Settings remain functional through the same acquisition and export callbacks.
- All 29 desktop tests pass, including waveform and scan rendering tests.
  Desktop Clippy with warnings denied and workspace formatting checks pass.
- Demo smoke passes with 1,311 buffered samples before the visual capture phase.
  It exercises serial configuration, manual channel creation, pause/drop/resume,
  logging/replay, CSV/PNG exports, FFT, cursors, and A/B/C scan controls.
  Artifacts: `.artifacts/desktop/tools-1795780411430/`.
- Hardware smoke passes on COM36 at 115200 baud, 8N1, no flow control, with
  three channels and 1,300 buffered samples before the visual capture phase.
  Artifacts: `.artifacts/desktop/tools-1795780313257/`.
  No firmware upload was required; all three channels remain enabled.
- Native widget snapshots cover all six workspace pages, shared plots, and the
  1100 × 760 compact layout. The default layout was inspected at 1360 × 900.
  Axis labels were adjusted to stay inside plot bounds; shared plots resize to
  the available height. The saved documentation preview is an actual GTK frame.
- Screenshot capture uses an independent Cairo renderer to avoid Windows GPU
  readback stalls, and retries while GTK is awaiting a rendered frame. Final
  smoke runs use the normal application renderer; the preview helper captures
  only this application's widgets. Logs contain no GTK CSS or layout errors.

The existing Windows GIO application-manifest warning remains nonfatal. This
validation does not establish performance at maximum serial throughput or test
every operating-system DPI setting.
