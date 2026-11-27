# serialrender-core

UI-independent state, automatic discovery of up to 64 channels, bounded history,
native batch gap detection, statistics/FFT, and JSONL recording/replay.
Samples use f64; `ClockKind` distinguishes device measurement time from PC arrival
time. Native float32 wire payloads remain compatible with the Arduino library.
Unknown native channel IDs get provisional labels until their descriptions arrive.

Manual configuration uses `ChannelProfile`, `ChannelDefinition`, and
`ChannelSource`. A source is a native device channel ID or the exact Packet Device
property/index name (for example `temperature` or `accel[0]`). Display names and
units are separate from this incoming identity, so renaming a channel does not
change its routing. `Session::configure()` creates empty channels before data,
preserves histories for unchanged bindings, and validates the complete profile
before changing state. Up to 64 unique bindings may be configured; one profile
uses either native IDs or generic properties because their clocks differ.

With `auto_discover: false`, unconfigured data and metadata are ignored. With it
enabled, incoming unconfigured sources still appear automatically. Device boot
changes clear histories but retain the configured bindings and labels. Removing
a definition in automatic mode restores original metadata for an observed channel
and removes a placeholder that never received anything. Manual-only mode removes
unconfigured channels. Changing the profile's input kind starts a fresh session.
The `enabled` preference belongs to the desktop acquisition/subscription policy;
core replay applies the events that were actually recorded.

`ChannelState::source` and `Session::source()` expose the original binding.
`Session::channel_id(property)` resolves the original property in generic mode,
including after a custom display rename. Native wire metadata is retained
separately, so a repeated device announcement cannot overwrite custom labels or
mistakenly fail identity validation.

Native histories are ordered by device timestamp. A bounded 256-sequence window
detects duplicates and repairs gap counts when delayed batches arrive; the newest
timestamps survive history limits. Conflicting values at a retained timestamp
reject the whole batch. Subscription acknowledgments are tracked separately from
sample history. `skip_native` / `skip_batch` track intentional drops without
retaining values or reporting those drops as packet loss.

`Recorder::record_event` preserves native messages or named f64 observations in
recording format v2, including sequence-only `SkippedNative` markers for local
pause/filtering. `replay_events` reads both v1 and v2 recordings. Snapshots seed
new recordings with known native metadata; existing history is exported separately.
Nondefault profiles are stored as `RecordEvent::ChannelProfile` before metadata,
including for generic sessions. Replay and CSV preserve custom labels and units;
old readers that do not understand profile events reject those files explicitly.
`export_csv` exports the retained buffer, while `csv_event` supports full streaming
recording export. `clear_history` retains channel identity and sequence/time checks.

See [signal analysis](../../docs/signal-analysis.md) and
[discovery](../../docs/channel-discovery.md) for assumptions and limits.

The `scan` module adds a bounded `ScanBuffer` configured by `ScanConfig`.
It derives trace/sample/raster indices from device timestamps, preserves missing
cells, fills late values within the latest frame, and rejects conflicting batches
atomically. Complete gates provide peak absolute amplitude, RMS, mean absolute
amplitude, or peak delay. Mapping is independent of transport packet boundaries
and requires the caller to select the configured channel. See
[scan views](../../docs/scan-views.md) for limits and geometry assumptions.

Run `cargo test -p serialrender-core` from the repository root.
