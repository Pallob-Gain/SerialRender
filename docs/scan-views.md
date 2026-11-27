# A-, B-, and C-scan views

Open **A / B / C scans** in the desktop. The scan panel renders one native
SerialRender channel at a time; ordinary time plots and their shared/separate
layouts remain available in **Waveforms**.

| View | Display |
| --- | --- |
| A-scan | Latest trace: signed amplitude against delay from its configured start |
| B-scan | Absolute amplitude by trace acquisition index and sample delay |
| C-scan | A gated measurement at each configured raster X/Y index |

C-scan metrics are peak absolute amplitude, RMS, mean absolute amplitude, or
the delay of the first largest absolute sample. **Auto scale** derives the
display range from the current data; explicit minimum/maximum limits allow
comparison on a fixed scale. **Export scan PNG** saves the selected scan with
axes and, for B/C views, a color legend.

These presentations follow the usual waveform, cross-section, and gated planar
view concepts. See [Evident's scan-format introduction](https://ims.evidentscientific.com/en/learn/ndt-tutorials/intro/ut)
for the physical inspection context. SerialRender currently displays configured
time/index coordinates: it does not measure probe position or convert delay to
calibrated material depth.

## Configure the trace mapping

Expand **Trace, gate, and raster setup**, then enter:

1. The native channel ID whose values form a waveform.
2. The device timestamp of trace 0's first sample, in microseconds.
3. The sample interval, samples per trace, and trace repetition period.
4. The raster columns/rows and whether successive rows alternate direction.
5. The gate's included start and excluded end sample indices, and C-scan metric.

Click **Apply scan setup**. The mapping is:

```text
sample timestamp = origin + trace index × trace period + sample index × interval
frame index      = trace index / (columns × rows)
trace in frame   = trace index % (columns × rows)
```

Each trace fills one raster position. Normal ordering goes left to right, then
starts the next row; serpentine ordering reverses alternate rows. The repetition
period may include idle time and must cover all samples in a trace. Transport
packets can split or combine traces; a packet is never assumed to be one trace.

For example, 64 samples at 2 microseconds per sample, a 128-microsecond repetition
period, and an 8 × 8 raster describe 64 traces per frame. A gate of `16..48`
includes samples 16 through 47. The origin still has to match the acquisition.

**Use retained timing** can fill the interval from uniformly spaced device
timestamps and place the origin at the first retained sample. This is an explicit
convenience mapping, not detection of a physical trigger or scan position. If
samples contain gaps or inter-trace idle time, enter the known timing manually.

Native firmware can continue using `SerialRender::samples()` with actual
acquisition timestamps. Raw and compressed sample batches use the same scan path.
No additional serial commands or firmware upload are needed for software mapping.
Generic Packet Device property arrays retain their existing meaning as vectors
of channels; their PC arrival timestamps cannot establish this trace grid.

## Missing data and memory bounds

Timestamp-derived positions remain fixed when samples are missing, arrive late,
or are discarded during Pause. A-scan breaks its line at missing samples. B-scan
uses gray for missing data. A C-scan cell stays gray until every sample in its
gate exists. Missing samples are never treated as measured zeroes.

The accumulator retains only the latest raster frame. Advancing into the next
frame clears the previous frame; late data from an older frame cannot mix into
the new one. Late data in the current frame can fill its original cells.
The status shows sample/gate coverage and ignored before-origin, off-grid,
idle-period, and older-frame values to help diagnose incorrect timing.

Limits are 2–4096 samples per trace, 1–256 rows/columns, and at most 1,048,576
sample slots across a frame. B-scan drawing reduces dense cells by retaining
their largest absolute amplitude; PNG export uses the same rendering rule.
Gate metrics use the stored samples, independently of display reduction.

**Clear scan** clears scan data while keeping its mapping. **Clear history** in
**Waveforms → Plot settings** does not clear the scan accumulator. Changing only
the gate or metric reuses cached scan samples. Changing the mapping starts a new
accumulator seeded from compatible retained plot history. Device/source changes
clear scan data; check the configured origin after restarting the device.

## Recording and replay

Save the applied scan setup as its own JSON file alongside the session log.
The setup file uses format `serialrender-scan`, version 1. Loading validates
the complete file before changing the active mapping; saving requires a new
filename. The setup is not embedded in the session log.

To reconstruct a saved acquisition, load the scan setup first, then open the
session log in **Data logging**. Replay feeds the scan accumulator from
every accepted event, even when more than 20,000 samples per channel have fallen
out of the ordinary plot history. Changing the mapping after replay uses only
retained plot history until the log is reopened. A mismatched scan setup is
reported without preventing the time recording from opening.

The current wire format has integer-microsecond sample timing. Sub-microsecond
waveforms, encoder-provided X/Y positions, calibrated depth, arbitrary trigger
periods, and sectorial S-scans require additional timing/geometry metadata and
are not implemented by this fixed-timing view. The ESP32-S3 demo can exercise
the data path and renderer; it is not an ultrasonic instrument.
