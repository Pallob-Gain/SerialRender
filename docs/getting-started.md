# Getting started

## Rust and CLI

Use stable Rust with rustfmt and Clippy (`rust-toolchain.toml` selects them).
The checked-in Cargo.lock pins desktop dependencies. Default builds omit GTK.

```sh
cargo build --locked
cargo run -p serialrender-cli -- --help
```

Windows builds use the MSVC toolchain and Visual Studio C++ build tools.
On Ubuntu/Debian, install `build-essential pkg-config libudev-dev` for the CLI.
On macOS, install Xcode command-line tools. Those platforms have CI configuration,
but the initial local device validation was on Windows; see validation.md.

## GTK4 desktop

GTK4 is optional at build time. It needs GTK 4.12 or newer, its development files,
and pkg-config. Rust's gtk4 crate does not bundle those native libraries.

On Windows, use an MSVC-compatible GTK installation with `bin`, `lib`, and
`lib/pkgconfig` directories. For this machine it is `C:\gtk`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Build -GtkRoot C:\gtk
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action SmokeTest -GtkRoot C:\gtk
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -GtkRoot C:\gtk
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -GtkRoot C:\gtk -Port COM36
```

On Linux with GTK >=4.12 development files, or macOS with GTK4/pkg-config:

```sh
cargo run -p serialrender-desktop --features gtk-ui -- --demo
cargo run -p serialrender-desktop --features gtk-ui -- --port /dev/ttyUSB0
```

Choose the real serial device path on your machine, or use the desktop's port
picker and its refresh icon. Open **Settings** on the connection bar to enter a
port address manually and choose the baud rate, parity, stop bits, and
flow control before connecting. The supplied firmware uses 115200 baud, eight
data bits, no parity, one stop bit (8N1), and no flow control. The desktop applies
changes when opening a connection; disconnect before changing an active port.
Packet Device binary frames require eight data bits and cannot use software
XON/XOFF flow control. Hardware RTS/CTS requires matching firmware and wiring.

The same settings are available when launching:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -Port COM36 -Baud 115200 -Parity None -StopBits 1 -FlowControl None
```

With Cargo, use `--baud`, `--parity none|odd|even`, `--stop-bits 1|2`, and
`--flow-control none|hardware` after the application's `--` separator.

Native SerialRender firmware streams continuously; generic Packet Device streams
are plotted as numeric values arrive. Demo mode begins immediately when no port
or channel profile is supplied. The desktop supports data logging, opening captures, CSV/PNG export,
channel visibility, inspection cursors, zoom/pan, statistics, and FFT.
Use **Waveforms**, **Spectrum**, **A / B / C scans**, **Channels**, **Data logging**,
and **Commands** to move between tools. **Settings** also contains the Demo
control and automatic compression option. The Waveforms header selects shared
or separate plots; its tool row provides Live follow, Fit, zoom, and Pan/Cursor
controls. Open **Plot settings** for vertical limits, Auto Y, and clear actions.
Selected-channel metric cards appear above Waveforms and Spectrum. Footer
**Diagnostics** shows receive rates, gaps, drops, and reordered samples; hover
over the header's source badge to inspect the connection and timestamp clock.
See the [desktop guide](../apps/serialrender-desktop/README.md) for controls.

In **Data logging**, choose a new output filename and select **Session log**
for a replayable JSONL capture or **CSV** for spreadsheet rows. Start logging
after connecting or starting Demo; Stop logging flushes and closes the file.
The status reports elapsed time and saved sample values. Logging covers new
accepted samples, including values that later fall out of plot history.
Acquisition Pause and disabled channels omit new values from both plot and log;
freezing the viewport continues logging. CSV keeps event arrival order and
explicit timestamps. **Open session log** accepts session logs, not CSV files.

The Windows examples bypass script execution policy for that one PowerShell
process; they do not change the machine's policy. `-Action SmokeTest -Port COM36`
tests actual firmware acquisition, pause/drop/resume, and data logging before
exiting; without `-Port`, it exercises generated demo data and FFT.
`-Action Clippy` checks GTK code.

## ESP32-S3

Install an Espressif Arduino core through Arduino IDE/CLI. The local build was
validated with core 3.3.10. Run `scripts/fetch-packet-device.ps1`, then
`scripts/build-firmware.ps1`; see [firmware](../firmware/README.md) for upload.

For builds from **Arduino IDE**, run this additional installation step from the
repository root:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-arduino-libraries.ps1
```

The installer links SerialRender and its pinned Packet_Device dependency into
the configured sketchbook's `libraries` directory. It preserves pre-existing
library directories outside the active library search path before replacing
them. Pass `-Sketchbook "D:\My Arduino"` if the IDE uses a different sketchbook
location. Keep this repository in place because the installed libraries link to it.

Restart Arduino IDE and select **File > Examples > SerialRender > ESP32S3Telemetry**.
Opening the example directly from this repository does not install its parent
library. `build-firmware.ps1` works without IDE installation because it passes
both library directories explicitly to the compiler.

COM36 on the development machine is a CH343 UART bridge. Use UART0/default Serial,
with USB CDC On Boot disabled for this connector. If using the native ESP32-S3 USB
connector instead, enable CDC and select its enumerated port. These are different
connections even on the same board.

Close serial monitors before running SerialRender. Begin with `ports` and `probe`.
The probe supports the existing Packet Device demonstration's `VNR` response as
well as SerialRender's `SRH`. Numeric properties and array elements are also
plotted automatically without `SRH`; see [channel discovery](channel-discovery.md).

## Troubleshooting

- `SerialRender.h: No such file or directory`: run the IDE library installer
  above, check that its sketchbook matches Arduino IDE's preferences, and restart
  the IDE. Do not replace the include with a relative path; Arduino also needs to
  discover and compile the library's `.cpp` source and its dependency.
- Port in use: close the IDE serial monitor and other serial tools.
- Probe works but no channels: ensure the firmware sends typed numeric values or
  arrays. Strings and opaque binary structs do not describe numeric fields.
- No response: check the connector, port, baud, parity, stop bits, flow control,
  and firmware. Both ends must use matching serial settings.
- GTK package missing: check GTK >=4.12 and pkg-config; use desktop.ps1 on Windows.
- GTK DLL missing: the GTK `bin` directory must be in the launched process's PATH.
- Log already exists: select a new output path; the desktop and CLI preserve
  existing files.
- Queue saturation: acquisition stopped because its consumer was too slow. Reduce
  acquisition load or improve the recording/UI consumer before trying again.
