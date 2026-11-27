# SerialRender desktop

A native GTK4 plotting and signal-inspection application. Serial acquisition runs
on a separate worker; rendering and analysis consume bounded channel history.

The dark instrument workspace uses a persistent channel sidebar and six views:
**Waveforms**, **Spectrum**, **A / B / C scans**, **Channels**, **Data logging**,
and **Commands**. Connection controls stay above the workspace. Selected-channel
metric cards appear above Waveforms and Spectrum, while detailed transport
counters are available from **Diagnostics** in the footer.

![SerialRender desktop workspace](../../docs/images/desktop-workspace.png)

The embedded theme lives in `assets/theme.css`; `src/theme.rs` installs it and
draws the application mark. Plot styling stays in the Cairo renderers. No web
runtime or downloaded visual assets are needed.

## Run

GTK 4.12 or newer, development metadata, and pkg-config are required. On Windows,
use an MSVC-compatible GTK installation and the supplied helper:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -Port COM36 -Baud 115200
```

The helper defaults to `C:\gtk`; pass `-GtkRoot` to select another installation.
It supplies DLL paths and relocates copies of pkg-config metadata inside this
checkout, without changing the installed GTK bundle or persistent environment.

With GTK configured directly:

```sh
cargo run -p serialrender-desktop --features gtk-ui -- --demo
cargo run -p serialrender-desktop --features gtk-ui -- --port COM36
```

Without a port, the application starts with three demo signals at 100 samples/s.
The connection bar automatically lists available COM / serial ports. Select a
port from the dropdown, configure the serial settings, and **Connect**. The refresh
icon beside the picker rescans after plugging in hardware and preserves a typed
selection. To enter a port manually, open **Settings** and edit **Port address**.

The connection bar's **Settings** popover exposes baud rate, parity (None / Odd /
Even), stop bits (1 / 2), and flow control (None / RTS / CTS). Type the exact baud rate used
by the firmware; the driver must support that rate. Packet Device transports
binary bytes, so data bits are fixed at 8 and software XON/XOFF is unavailable.
RTS/CTS requires matching firmware configuration and connected handshake lines.
The defaults are **115200 baud, 8N1, no flow control**. Hover over the source
badge in the header for the full connection settings and clock type. Disconnect
to edit settings, then Connect to apply them; changing PC settings does not
reconfigure the MCU. The same popover contains the **Demo** control.

Startup options initialize the same controls:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -Port COM36 -Baud 115200 -Parity None -StopBits 1 -FlowControl None
```

Direct executable options are `--baud`, `--parity none|odd|even`,
`--stop-bits 1|2`, and `--flow-control none|hardware`.

To open a saved manual channel setup before connecting:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -ChannelProfile profiles/channels.json
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -Port COM36 -ChannelProfile profiles/channels.json
```

The executable accepts the same file through `--channel-profile`. With a profile
and no port, the application shows the configured channels waiting for input.
A profile that cannot be loaded is reported before acquisition starts.

**Auto compression** in **Settings** requests adaptive lossless transfer from
supported firmware. Uncheck it to compare raw transfer; older firmware continues
using its existing format. Footer **Diagnostics** reports live received kB/s and
samples/s, compressed packet counts, cumulative sample wire-byte savings, and
the acknowledged device mode.
These receive counters include data discarded while paused. Larger batches and
compression are decoded before plotting, analysis, or recording; sample precision
is unchanged. See [high-density transfer](../../docs/high-density.md) for supported
batch sizes, latency tradeoffs, and hardware measurements.

## Manual and automatic channels

Click **Add** beside CHANNELS, or **Add channel** in the **Channels** view.
Choose the source, display name, optional unit, and enabled state. The channel
appears immediately with **Waiting for source data**; incoming packets populate
that same channel when their source matches.

| Source type | Mapping example | Meaning |
| --- | --- | --- |
| Native device channel ID | ID `0`, display name `Voltage`, unit `V` | Samples carrying native channel ID 0 |
| Packet Device property | `temperature`, display name `Ambient`, unit `°C` | The exact scalar property name |
| Packet Device array element | `acceleration[0]`, display name `Accel X`, unit `m/s²` | Element 0 from the `acceleration` vector |

Property names are case-sensitive. A profile uses one source type because native
timestamps and PC-arrival timestamps are separate clocks. Creating a desktop
channel defines a mapping; firmware must still produce the selected ID/property.
The desktop cannot create a new MCU sensor or infer a GPIO connection from a name.
Units are labels and do not scale the incoming numbers.

**Edit** on a channel lets you override its display name/unit and enabled state.
Editing a discovered channel creates a manual definition. Later device metadata
does not replace your display labels, and matching retained samples remain.
The source mapping is fixed during editing; add another channel to use another
source. **Remove setup** removes the manual definition. With automatic discovery
enabled, the source can remain or reappear under its device-provided label; with
discovery disabled, it is removed from the configured acquisition.

**Auto-discover channels** is enabled by default, allowing manual definitions and
newly discovered channels together. Turn it off to acquire only the sources you
configured. Native subscriptions then request only enabled configured channel IDs.
Ordinary Packet Device property filtering remains local to the PC.

The **Channels** view lists manual definitions and saves/loads versioned JSON
profiles containing their mappings, names, units, enabled states, and discovery
preference. Save creates a new file and never overwrites an existing one. Only
explicit manual definitions are saved; use Edit to keep a discovered channel's
setup. In-memory definitions survive reconnects and device restarts. Editing or
loading a setup while viewing Demo or a recording returns to the live setup with
configured channels waiting for input; the saved capture itself is unchanged.

Numeric Packet Device properties immediately become named channels. Numeric array
elements become snapshot channels such as `env[0]`, `env[1]`, and `env[2]`; the
application does not assume that array positions are consecutive time samples.
Changing or newly appearing properties update the sidebar when automatic discovery
is enabled. With a manual mapping, the property remains the identity even if its
display name differs.

Generic packets use monotonic **PC arrival time**, because their payloads do not
describe measurement time or sample rate. The UI labels this timing explicitly.
Raw structures and strings remain diagnostics; a raw structure needs a schema
before its fields can be interpreted safely. SerialRender's own device-timestamped
messages remain supported and take precedence when detected unless a manual
profile has already selected generic property input.

The core supports up to 64 configured/discovered channels, with 20,000 retained samples each.
Checkboxes enable and disable channels. With SerialRender firmware, a change
sends a subscription command so the microcontroller only transmits enabled
channels. Each row shows the MCU's acknowledged state separately from the desired
checkbox state. All / None reconciles the requested selection using a wildcard
and any per-channel exceptions. With discovery disabled, only configured IDs are
enabled. Generic Packet Device values and arrays lack this subscription
protocol, so their checkboxes discard data locally. Previously retained history
is preserved. The analysis selector independently chooses the statistics/FFT channel.

Native samples are stored in device timestamp order, including delayed batches.
Sequence numbers detect missing batches; they do not determine plot order.

## Plot inspection

- The arrangement selector in the **Waveforms** header selects **Separate plots** (one plot
  per enabled channel, aligned in time, with independent automatic Y scales) or
  **Shared plot** (all enabled channels overlaid on one Y axis). Separate plots
  scroll vertically when many channels are selected. Use comparable units in a
  shared plot because it uses one numeric scale. Manual Y limits apply to every
  plot in either mode. Switching layout preserves data, logging, and channel
  subscriptions; PNG export uses the selected layout.
- **Live follow:** follows the latest received time. Turning it off freezes the
  viewport while acquisition and recording continue.
- **Zoom:** wheel at the pointer, or **+ / −** at the center of the view.
- **Pan:** select Pan and drag horizontally. Zooming/panning stops live follow.
- **Fit:** displays all retained history. **Plot settings → Auto Y** uses visible samples.
- **Y limits:** open **Plot settings**, enter finite minimum/maximum values, and
  choose **Set Y range** to use a fixed vertical range.
- **Cursors A/B:** choose the cursor tool and click the plot. Readouts include
  time, nearest sample value for the analysis channel, delta time, and reciprocal
  delta time. The reciprocal is a cursor measurement, not automatic frequency
  identification.
- **Plot settings → Clear cursors:** removes both measurement cursors.
- **Plot settings → Clear history:** discards the live history; an active
  recording continues.

Dense traces retain first/last samples and extrema per horizontal pixel when
rendering. This preserves narrow peaks without changing acquired or recorded
samples. The renderer currently uses Cairo, not a dedicated GPU plot engine.

**Pause** discards arriving sample values locally while the serial
reader, MCU transmission, metadata, and command console remain active. **Resume**
accepts new samples at their original timestamps; it does not replay
the discarded interval. Footer **Diagnostics** counts dropped samples, sequence
gaps, and reordered samples. Use **Live follow**
to freeze just the viewport while continuing acquisition and recording.

## A-, B-, and C-scan views

The **A / B / C scans** view renders one native channel as an A-scan waveform,
B-scan intensity image, or C-scan gated raster. Expand the setup to specify the
channel, timestamp origin, sample interval, trace length/repetition, raster size,
and gate. Gate metrics include peak absolute amplitude, RMS, mean absolute
amplitude, and peak delay. The panel supports automatic/manual display scales,
setup save/load, clear, and PNG export.

These are explicit software mappings: B-scan positions are trace indices and
C-scan coordinates are configured raster indices. Missing data remains blank.
No calibrated depth or measured X/Y position is inferred. The latest frame has
at most 1,048,576 sample slots; generic PC-arrival-timed channels are not eligible.
Load a saved setup before opening a session log to rebuild from its full stream.
See [scan-view setup and limitations](../../docs/scan-views.md).

## Statistics and FFT

The selected channel's visible samples produce minimum, maximum, mean, RMS, and
peak-to-peak metric cards above **Waveforms** and **Spectrum**. The **Spectrum**
view displays a single-sided amplitude spectrum,
sample rate, bin spacing, and an estimated dominant frequency. Analysis refreshes
at most four times per second.

Native device timestamps can supply the sample rate when they are sufficiently
uniform. For generic PC-arrival-timed channels, enter the **known device sample
rate** in Hz. USB buffering and scheduling do not establish measurement spacing.
Leave the input empty to use validated device timestamps. A supplied rate is an
explicit interpretation of the samples, not a measurement of the serial link.

The transform uses the latest power-of-two window of 32–4096 visible samples,
removes DC, and applies a Hann window with amplitude correction. Constant signals
have no dominant frequency. Read [signal-analysis limitations](../../docs/signal-analysis.md)
before interpreting frequencies or amplitudes from irregular, undersampled, or
mixed-rate input.

## Data logging, replay, and export

Use **Data logging** to select a log format and destination.
Type a local path or use **Browse**, then **Start logging**. The status shows
the active format, path, elapsed time, and number of sample values written.
**Stop logging** flushes and closes the file; disconnecting also closes it.
Path and format controls are locked while logging. Start is available when a
device or Demo is active. Output files must be new; choosing an existing file
in a dialog does not authorize overwriting it.

| Log format | Contents | Open later |
| --- | --- | --- |
| Session log (`.sr.jsonl`) | Acquired values, source/profile metadata, device timestamps, subscription acknowledgments, and pause/drop markers | SerialRender or its CLI |
| CSV data log (`.csv`) | Streaming rows with clock kind, session/channel IDs, display name, unit, timestamp in microseconds, and value | Spreadsheet or analysis software |

Both formats write newly acquired values from enabled channels independently
of the viewport and the 20,000-sample live history limit. Preexisting history is
not copied when logging starts. Files flush periodically and on stop. Errors stop
logging and are displayed; a failed or interrupted file may be incomplete.

Pause still discards incoming values. Session logs retain native sequence/count
markers so replay can distinguish intentional drops from missing packets. CSV
logs omit dropped values and metadata-only events. CSV rows follow packet arrival
order and retain their original timestamps; display labels reflect the setup at
the time each row was written. CSV files cannot be opened as session logs here.

- **Open session log:** disconnects live input and loads a recording in a background
  worker. The plot retains the most recent 20,000 samples per channel. Loading is
  for inspection, not timed playback. Existing v1 and current v2 files are accepted.
- **Export CSV:** export all retained samples, including hidden channels.
- **Export PNG:** render the current time-plot viewport, visible channels, and
  cursors to an image.

For complete CSV export from a long recording, use the CLI's streaming replay/export.
The bounded plot history is not a complete long-session archive.

## Device commands

The **Commands** view retains the latest 200 diagnostic messages. Send or Enter
submits one Packet Device text command; framing is added automatically. Commands
remain usable while acquisition is paused. The transport validates command length
and rejects embedded line/control characters. Firmware decides which commands it
implements; submitting a command does not imply it was acknowledged.

The supplied firmware supports `SRH` (metadata), `SRE=0` / `SRD=0` (enable/disable
channel 0), and `SRE=*` / `SRD=*` (all channels). The example implements `ECH=hello`
to demonstrate an application command. Channel subscription acknowledgements
appear in the sidebar; arbitrary command responses appear in the log.

**Save console log** writes the currently retained messages to a new text file,
with a path field and Browse control. This is a snapshot of at most 200 messages;
continuous numeric data belongs in **Data logging**.

## Checks

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Test
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Clippy
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action SmokeTest
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action SmokeTest -Port COM36
```

Smoke checks the serial settings controls against startup options, submits the
actual Add channel form, and checks a waiting channel before any device samples
arrive. It exercises CSV Start/Stop controls with known input and with the active
Demo or device stream; the resulting `ui-data-log.csv` and `live-data-log.csv`
files are kept beside its other artifacts. Demo smoke exercises acquisition, pause/drop/resume while input continues,
automatic generic channel discovery, the
host-timing FFT guard, recording/replay, CSV/PNG export, viewport/cursor functions,
and FFT. With a port, it verifies actual receipt, a measured pause of at least
500 ms with incoming samples dropped, and three seconds of resumed acquisition.
Artifacts are written under `.artifacts/desktop/tools-<timestamp>/`.

Current limits include one connection, no automatic reconnection, no timed replay,
no triggers or filters, no editable channel schema for raw structs, and no saved
workspace layouts beyond channel profiles. Every exposed control is implemented; these future features
are not represented by placeholder buttons.
