# Signal inspection and FFT

Statistics describe the samples supplied by the selected view: minimum, maximum,
mean, peak-to-peak, and RMS. RMS includes the DC component. Empty/nonfinite data,
or a range too large to represent, has no reported statistic.

The FFT uses the newest power-of-two block, from 32 through 4096 samples. It
removes the block's mean, applies a periodic Hann window, and reports a one-sided
linear amplitude spectrum. Amplitudes are corrected for the window's coherent
gain and use the channel's units; this is not a power spectral density. DC and
Nyquist bins are not doubled. The Hann window reduces spectral leakage but
spreads energy into neighboring bins. Its periodic form is intended for spectral
analysis. See [SciPy's Hann window definition](https://docs.scipy.org/doc/scipy/reference/generated/scipy.signal.windows.hann.html).

The displayed dominant frequency is the strongest non-DC component, with a small
three-bin interpolation when possible. It is an estimate, not a guaranteed
fundamental frequency. A constant signal has no dominant frequency. Bin spacing
is `sample rate / FFT size`; a longer acquired block improves frequency
resolution. The transform follows the conventional negative-exponent forward
DFT described in the [NumPy FFT documentation](https://numpy.org/doc/stable/reference/routines.fft.html).

For device timestamps, automatic sample-rate inference requires increasing,
nearly uniform sample times: every interval must be within the larger of 1 us
or 1% of the mean. Missing samples or larger jitter disable automatic FFT timing.
Packet Device data without measurement timestamps uses computer arrival time;
the UI must ask for the actual acquisition rate before showing an FFT.

An explicit sample rate assumes that the supplied values are consecutive,
uniform measurements. It does not repair missing samples, resample irregular
data, or remove USB/UART scheduling jitter. Numeric array elements are separate
channels, so the appropriate rate is the number of successive arrays acquired
per second, not the number of elements in each array.

The plotted band ends at half the sample rate (Nyquist). Content above that band
can alias into the displayed spectrum; software cannot distinguish an aliased
component from a real component at that frequency from these samples alone.
Sampling and any required anti-alias filtering remain the device's responsibility.
