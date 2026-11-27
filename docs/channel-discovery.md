# Manual channels and automatic discovery

Channels can be defined before connecting, discovered from incoming Packet Device
frames, or both. Automatic discovery is enabled by default.

## Define channels in the desktop

Use **Add channel** to choose a source binding, display name, unit, and initial
enabled state. A channel appears immediately and waits for matching data:

| Source binding | Example display name | Example unit |
| --- | --- | --- |
| Native device channel ID `0` | Supply voltage | V |
| Packet Device property `temperature` | Room temperature | C |
| Packet Device property `acceleration[0]` | Acceleration X | m/s2 |

The binding must match what the firmware sends. Creating a desktop channel does
not create a sensor on the microcontroller. Property names are case-sensitive;
an array element uses its full `name[index]` binding. Display labels and units do
not change the binding or rescale the values. Native firmware metadata cannot
overwrite a manually assigned label.

**Edit** on a discovered channel saves it as a manual definition and preserves
its history. Bindings stay fixed during editing; add another definition to map
a different source. **Remove setup** removes the manual definition: automatic
discovery can retain the channel with its firmware label, while manual-only mode
removes it from the active session.

Leave **Auto-discover** on to add incoming channels alongside the configured
ones. Turn it off to accept only your defined channels; save any discovered
channels you want to retain with **Edit** first. Native manual-only acquisition
disables all device channels, then enables the configured selections. Generic
Packet Device values have no standard subscription command and are filtered on
the PC.

A profile uses either native device IDs or generic property bindings because
their clocks differ. Disconnect before switching source kinds on an established
connection. Multiple channels of the same kind can be added or edited live.

The **Channels** view saves and loads reusable JSON profiles, including
discovery mode and each configured channel's enabled state. Profiles use format
`serialrender-channels`, version 1, with a maximum of 64 bindings and 64 KiB.
Invalid profiles leave the existing setup intact. Saving requires a new filename.
Live setup persists across reconnects; Demo and opened recordings do not replace
it. Editing setup while previewing Demo or a recording returns to the live setup
and waits for a connection.

Load a profile before connecting from the command line:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/desktop.ps1 -Action Run -ChannelProfile profiles/bench.json -Port COM36
```

Without `-Port`, a startup profile waits for a connection instead of starting
Demo. A profile load error prevents automatic acquisition.

## Discover channels automatically

| Incoming data | Result |
| --- | --- |
| Float value named `temperature` | Channel `temperature` |
| Three numeric values in array `acceleration` | `acceleration[0]`, `[1]`, `[2]` |
| A new numeric property later in the stream | A new channel appears |
| A repeated property/index | Appends to its existing channel |
| Native SerialRender samples with an unknown channel ID | Provisional `Channel N` label |
| A later native channel description | Updates the provisional name/unit, retaining data |
| A string or opaque structure | Diagnostic/console output; fields are not guessed |

Existing firmware can publish with its Packet Device parser directly:

```cpp
device_packet->restOut<float>("temperature", 25.4f);
float acceleration[3] = {0.1f, 0.2f, 9.8f};
device_packet->restArrayOut<float>("acceleration", acceleration, 3);
```

An array is treated as a vector of channels at one arrival time, not a sequence
of samples from a single channel. Use the SerialRender companion library for
explicit timestamped sample batches. Channel identity follows the full property
name/index; avoid naming a scalar `x[0]` when also sending an array named `x`.

The adapter accepts supported Packet Device integers, float32, float64, and
booleans using their declared type and little-endian width. It checks lengths,
rejects NaN/infinity, and bounds each vector and session to 64 channels. Internal
and recorded generic values use f64; integers above 2^53 may be rounded by that
representation. Generic names are bounded to 320 UTF-8 bytes with no controls.

## Timing and protocol selection

Generic Packet Device values do not include measurement timestamps, so their
time axis is labeled **PC arrival time**. USB buffering and scheduling can change
these intervals. Units, missing-packet counts, and physical sample rates cannot
be inferred from ordinary value packets. Provide a known acquisition rate for
FFT; the UI does not treat arrival intervals as a measurement clock.

Without a configured source kind, native SerialRender messages under the reserved
`sr` property take precedence once a valid native message arrives. The session switches to device time and
clears generic history instead of mixing clocks. Native messages carry names,
units, sequence numbers, and sample times. Generic numeric packets from the same
connection then remain diagnostics. A nonempty manual profile selects its own
source kind; data from the other kind cannot replace that setup.

## Recording and export

Recordings started now use JSONL format v2, storing either native messages or
named observations. Both old v1 and new v2 captures can be opened/replayed.
Nondefault channel setup and later setup changes are recorded as profile events,
so replay and CSV retain the source bindings and display labels.
CSV contains a `clock` column (`device` or `host_arrival`) and full retained
numeric precision. Desktop CSV export covers its bounded history; CLI replay to
CSV streams every sample in a saved recording. Recording starts with new events,
independently of the plotted viewport and display reduction.

**Freeze view** stops following the live edge while acquisition/recording continue.
**Pause** keeps the serial connection active but drops incoming sample values until
Resume. Metadata and command replies still work. Native recording drop markers
preserve sequence bookkeeping without storing discarded values.

Native channel checkboxes send `SRE=<id>` or `SRD=<id>` to the companion firmware.
Subscriptions are reconciled with a wildcard command and any configured channel
exceptions, using a bounded queue. The board reports its enabled state, and
disabled channels stop transmitting. Generic Packet Device values have no standard
subscription command: their checkboxes filter acquisition locally. Previously
retained history remains available when a channel is reenabled.

Device timestamps determine the order of retained samples. Late native batches
within the 256-batch reorder window are inserted chronologically; arriving late
does not move a sample to the current PC time. The desktop CSV is sorted within
each channel. JSONL and the full streaming CLI CSV preserve event arrival order,
with explicit timestamps for downstream sorting.

Native sequence gaps are reported numerically. The current time renderer connects
successive received points, including across gaps; a connecting segment is not
evidence that measurements were acquired between its endpoints. Generic data has
no packet sequence metadata, so its missing-batch count is unavailable.
