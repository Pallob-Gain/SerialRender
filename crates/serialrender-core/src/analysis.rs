//! Statistics and a bounded, one-sided amplitude spectrum for a selected signal.
//!
//! Timestamp inference is intended for device measurement times. Callers must
//! require a known sample rate for data timestamped on arrival at the computer.

use crate::Sample;
use std::f64::consts::TAU;

const MIN_FFT_SAMPLES: usize = 32;
const MAX_FFT_SAMPLES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Statistics {
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    /// RMS of the original samples, including any DC component.
    pub rms: f64,
    pub peak_to_peak: f64,
}

/// Statistics over exactly the supplied samples. Empty input, nonfinite values,
/// or a peak-to-peak range that cannot fit in f64 return None.
pub fn statistics(samples: &[Sample]) -> Option<Statistics> {
    if samples.is_empty() || samples.iter().any(|sample| !sample.value.is_finite()) {
        return None;
    }
    let min = samples
        .iter()
        .map(|sample| sample.value)
        .fold(f64::INFINITY, f64::min);
    let max = samples
        .iter()
        .map(|sample| sample.value)
        .fold(f64::NEG_INFINITY, f64::max);
    let peak_to_peak = max - min;
    if !peak_to_peak.is_finite() {
        return None;
    }
    let scale = min.abs().max(max.abs());
    let (mean, rms) = if scale == 0.0 {
        (0.0, 0.0)
    } else {
        // Normalization avoids overflowing either a sum or an individual square.
        let mean = compensated_sum(samples.iter().map(|sample| sample.value / scale))
            / samples.len() as f64
            * scale;
        let mean_square = compensated_sum(samples.iter().map(|sample| {
            let normalized = sample.value / scale;
            normalized * normalized
        })) / samples.len() as f64;
        (mean, mean_square.min(1.0).sqrt() * scale)
    };
    Some(Statistics {
        count: samples.len(),
        min,
        max,
        mean,
        rms,
        peak_to_peak,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spectrum {
    /// Bins from DC through the Nyquist frequency, inclusive.
    pub frequencies: Vec<f64>,
    /// Linear peak amplitudes in the input channel's units; this is not a PSD.
    pub amplitudes: Vec<f64>,
    pub sample_rate_hz: f64,
    pub bin_width_hz: f64,
    /// Strongest non-DC spectral component; this is not necessarily a fundamental.
    pub dominant_hz: Option<f64>,
    pub samples_used: usize,
}

/// Analyze the newest power-of-two block (32..=4096 samples).
///
/// With no override, infer rate from strictly increasing timestamps and require
/// each interval to be within max(1 us, 1%) of the mean interval. An explicit
/// rate assumes consecutive, evenly spaced measurements; it does not resample
/// the signal or compensate for missing samples.
pub fn spectrum(samples: &[Sample], sample_rate_override: Option<f64>) -> Result<Spectrum, String> {
    if samples.len() < MIN_FFT_SAMPLES {
        return Err(format!("FFT needs at least {MIN_FFT_SAMPLES} samples"));
    }
    let available = samples.len().min(MAX_FFT_SAMPLES);
    let mut count = MIN_FFT_SAMPLES;
    while count * 2 <= available {
        count *= 2;
    }
    let samples = &samples[samples.len() - count..];
    if samples.iter().any(|sample| !sample.value.is_finite()) {
        return Err("FFT samples must be finite".into());
    }
    let sample_rate_hz = match sample_rate_override {
        Some(rate) if rate.is_finite() && rate > 0.0 => rate,
        Some(_) => return Err("Sample rate must be a finite positive number".into()),
        None => inferred_rate(samples)?,
    };
    let bin_width_hz = sample_rate_hz / count as f64;
    if !bin_width_hz.is_finite() || bin_width_hz == 0.0 {
        return Err("Sample rate is outside the supported numeric range".into());
    }

    let scale = samples
        .iter()
        .map(|sample| sample.value.abs())
        .fold(0.0, f64::max);
    let normalized_mean = if scale == 0.0 {
        0.0
    } else {
        compensated_sum(samples.iter().map(|sample| sample.value / scale)) / count as f64
    };
    let mut real = Vec::with_capacity(count);
    let mut imaginary = vec![0.0; count];
    let mut window_sum = 0.0;
    let mut ac_extent: f64 = 0.0;
    for (index, sample) in samples.iter().enumerate() {
        let centered = if scale == 0.0 {
            0.0
        } else {
            sample.value / scale - normalized_mean
        };
        ac_extent = ac_extent.max(centered.abs());
        // Periodic Hann: suitable for spectral analysis of an N-point block.
        let window = 0.5 - 0.5 * (TAU * index as f64 / count as f64).cos();
        window_sum += window;
        real.push(centered * window);
    }
    fft(&mut real, &mut imaginary);
    let mut frequencies = Vec::with_capacity(count / 2 + 1);
    let mut amplitudes = Vec::with_capacity(count / 2 + 1);
    let mut magnitudes = Vec::with_capacity(count / 2 + 1);
    for bin in 0..=count / 2 {
        let factor = if bin == 0 || bin == count / 2 {
            1.0
        } else {
            2.0
        };
        let magnitude = real[bin].hypot(imaginary[bin]);
        let amplitude = (magnitude / window_sum * factor) * scale;
        if !amplitude.is_finite() {
            return Err("FFT amplitude exceeds the supported numeric range".into());
        }
        frequencies.push(bin as f64 * bin_width_hz);
        amplitudes.push(amplitude);
        magnitudes.push(magnitude);
    }
    let dominant_hz = if ac_extent <= 32.0 * f64::EPSILON {
        None
    } else {
        // Locate the actual DFT peak before one-sided scaling. At Nyquist,
        // doubling the adjacent Hann lobe can otherwise create a false tie.
        let peak = (1..magnitudes.len())
            .max_by(|&left, &right| magnitudes[left].total_cmp(&magnitudes[right]))
            .expect("FFT always contains positive-frequency bins");
        if amplitudes[peak] == 0.0 {
            None
        } else {
            // Three-bin logarithmic interpolation improves a sinusoid estimate.
            // Edge bins cannot be interpolated without extending the spectrum.
            let offset = if peak > 1 && peak < count / 2 {
                let left = magnitudes[peak - 1];
                let center = magnitudes[peak];
                let right = magnitudes[peak + 1];
                if left > 0.0 && right > 0.0 {
                    let left = left.ln();
                    let center = center.ln();
                    let right = right.ln();
                    let denominator = left - 2.0 * center + right;
                    if denominator.abs() > f64::EPSILON {
                        (0.5 * (left - right) / denominator).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            } else {
                0.0
            };
            Some((peak as f64 + offset) * bin_width_hz)
        }
    };
    Ok(Spectrum {
        frequencies,
        amplitudes,
        sample_rate_hz,
        bin_width_hz,
        dominant_hz,
        samples_used: count,
    })
}

fn inferred_rate(samples: &[Sample]) -> Result<f64, String> {
    if samples
        .windows(2)
        .any(|pair| pair[1].time_us <= pair[0].time_us)
    {
        return Err(
            "FFT needs strictly increasing measurement timestamps or a known sample rate".into(),
        );
    }
    let span = samples.last().unwrap().time_us - samples[0].time_us;
    let interval = span as f64 / (samples.len() - 1) as f64;
    let tolerance = (interval * 0.01).max(1.0);
    if samples.windows(2).any(|pair| {
        let actual = (pair[1].time_us - pair[0].time_us) as f64;
        (actual - interval).abs() > tolerance
    }) {
        return Err(
            "FFT needs uniformly sampled measurements; timestamps contain gaps or jitter".into(),
        );
    }
    Ok(1_000_000.0 / interval)
}

fn compensated_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0;
    let mut compensation = 0.0;
    for value in values {
        let corrected = value - compensation;
        let next = sum + corrected;
        compensation = (next - sum) - corrected;
        sum = next;
    }
    sum
}

/// Iterative radix-2 forward FFT with no normalization.
fn fft(real: &mut [f64], imaginary: &mut [f64]) {
    let count = real.len();
    let mut reversed = 0;
    for index in 1..count {
        let mut bit = count >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed ^= bit;
        if index < reversed {
            real.swap(index, reversed);
            imaginary.swap(index, reversed);
        }
    }
    let mut block = 2;
    while block <= count {
        let angle = -TAU / block as f64;
        let step_real = angle.cos();
        let step_imaginary = angle.sin();
        for start in (0..count).step_by(block) {
            let mut twiddle_real = 1.0;
            let mut twiddle_imaginary = 0.0;
            for offset in 0..block / 2 {
                let even = start + offset;
                let odd = even + block / 2;
                let product_real = twiddle_real * real[odd] - twiddle_imaginary * imaginary[odd];
                let product_imaginary =
                    twiddle_real * imaginary[odd] + twiddle_imaginary * real[odd];
                real[odd] = real[even] - product_real;
                imaginary[odd] = imaginary[even] - product_imaginary;
                real[even] += product_real;
                imaginary[even] += product_imaginary;
                let next_real = twiddle_real * step_real - twiddle_imaginary * step_imaginary;
                twiddle_imaginary = twiddle_real * step_imaginary + twiddle_imaginary * step_real;
                twiddle_real = next_real;
            }
        }
        block *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(count: usize, frequency: f64, amplitude: f64, dc: f64) -> Vec<Sample> {
        (0..count)
            .map(|index| Sample {
                time_us: index as u64 * 1000,
                value: dc + amplitude * (TAU * frequency * index as f64 / 1000.0).sin(),
            })
            .collect()
    }

    #[test]
    fn coherent_tone_has_correct_amplitude_frequency_and_rms() {
        let samples = tone(1024, 125.0, 2.5, 3.0);
        let result = spectrum(&samples, None).unwrap();
        assert!((result.sample_rate_hz - 1000.0).abs() < 1e-10);
        assert!((result.amplitudes[128] - 2.5).abs() < 1e-10);
        assert!((result.dominant_hz.unwrap() - 125.0).abs() < 1e-8);
        assert!(result.amplitudes[0] < 1e-12);
        let stats = statistics(&samples).unwrap();
        assert!((stats.mean - 3.0).abs() < 1e-12);
        assert!((stats.rms - (9.0_f64 + 6.25 / 2.0).sqrt()).abs() < 1e-12);
        assert!((stats.peak_to_peak - 5.0).abs() < 1e-12);
    }

    #[test]
    fn off_bin_tone_frequency_is_estimated_without_claiming_fundamental() {
        let result = spectrum(&tone(2048, 123.4, 1.0, 0.0), None).unwrap();
        assert!((result.dominant_hz.unwrap() - 123.4).abs() < result.bin_width_hz * 0.05);
    }

    #[test]
    fn nyquist_amplitude_is_not_doubled_and_flatline_has_no_frequency() {
        let samples: Vec<_> = (0..256)
            .map(|index| Sample {
                time_us: index * 1000,
                value: if index % 2 == 0 { 3.0 } else { -3.0 },
            })
            .collect();
        let result = spectrum(&samples, None).unwrap();
        assert!((result.amplitudes[128] - 3.0).abs() < 1e-10);
        assert_eq!(result.dominant_hz, Some(500.0));
        let flat = tone(256, 0.0, 0.0, 12.0);
        let result = spectrum(&flat, None).unwrap();
        assert_eq!(result.dominant_hz, None);
        assert!(result.amplitudes.iter().all(|amplitude| *amplitude == 0.0));
        assert_eq!(statistics(&flat).unwrap().rms, 12.0);
    }

    #[test]
    fn rejects_missing_or_irregular_timing_but_accepts_explicit_rate() {
        let mut samples = tone(128, 125.0, 1.0, 0.0);
        samples[64].time_us += 100;
        assert!(spectrum(&samples, None).is_err());
        assert!(spectrum(&samples, Some(1000.0)).is_ok());
        samples[64].time_us = samples[63].time_us;
        assert!(spectrum(&samples, None).is_err());
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::from_bits(1)] {
            assert!(spectrum(&samples, Some(invalid)).is_err());
        }
    }

    #[test]
    fn uses_bounded_latest_block_and_rejects_nonfinite_input() {
        let mut samples = tone(5000, 125.0, 1.0, 0.0);
        samples[0].value = f64::NAN;
        assert_eq!(spectrum(&samples, None).unwrap().samples_used, 4096);
        samples.last_mut().unwrap().value = f64::INFINITY;
        assert!(spectrum(&samples, None).is_err());
        assert!(statistics(&samples).is_none());
        assert!(spectrum(&tone(31, 10.0, 1.0, 0.0), None).is_err());
        assert!(statistics(&[]).is_none());
    }

    #[test]
    fn statistics_avoid_square_and_sum_overflow() {
        let samples: Vec<_> = [1e200, -1e200, 1e200, -1e200]
            .into_iter()
            .enumerate()
            .map(|(index, value)| Sample {
                time_us: index as u64,
                value,
            })
            .collect();
        let result = statistics(&samples).unwrap();
        assert_eq!(result.mean, 0.0);
        assert_eq!(result.rms, 1e200);
        assert_eq!(result.peak_to_peak, 2e200);
    }
}
