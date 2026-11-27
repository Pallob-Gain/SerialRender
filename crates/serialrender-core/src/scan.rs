//! Fixed-timestamp scan mapping. Raster coordinates are configured indices, not
//! device position measurements. Missing samples remain missing across packets.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_SCAN_SAMPLES: usize = 1_048_576;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateMetric {
    PeakAbs,
    Rms,
    MeanAbs,
    /// Time of the first largest absolute value, relative to trace start.
    PeakTimeUs,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanConfig {
    pub channel_id: u16,
    pub origin_us: u64,
    pub sample_interval_us: u32,
    pub samples_per_trace: usize,
    pub trace_period_us: u64,
    pub columns: usize,
    pub rows: usize,
    pub serpentine: bool,
    pub gate_start: usize,
    /// Exclusive upper sample index.
    pub gate_end: usize,
    pub metric: GateMetric,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            channel_id: 0,
            origin_us: 0,
            sample_interval_us: 10_000,
            samples_per_trace: 32,
            trace_period_us: 320_000,
            columns: 8,
            rows: 8,
            serpentine: false,
            gate_start: 0,
            gate_end: 32,
            metric: GateMetric::PeakAbs,
        }
    }
}

impl ScanConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(2..=4096).contains(&self.samples_per_trace) {
            return Err("A scan needs 2..=4096 samples per trace.".into());
        }
        if self.sample_interval_us == 0 {
            return Err("Scan sample interval must be at least one microsecond.".into());
        }
        let duration = self.samples_per_trace as u64 * u64::from(self.sample_interval_us);
        if self.trace_period_us < duration {
            return Err(format!(
                "Trace period must be at least {duration} microseconds for this sample count and interval."
            ));
        }
        if !(1..=256).contains(&self.columns) || !(1..=256).contains(&self.rows) {
            return Err("Scan raster dimensions must each be within 1..=256.".into());
        }
        let count = self
            .samples_per_trace
            .checked_mul(self.columns)
            .and_then(|count| count.checked_mul(self.rows));
        if count.is_none_or(|count| count > MAX_SCAN_SAMPLES) {
            return Err(format!(
                "Scan raster exceeds the {MAX_SCAN_SAMPLES}-sample memory limit."
            ));
        }
        if self.gate_start >= self.gate_end || self.gate_end > self.samples_per_trace {
            return Err("Gate indices must satisfy 0 <= start < end <= samples per trace.".into());
        }
        Ok(())
    }

    /// Convert an acquisition-order trace index into a configured raster cell.
    /// Use a validated configuration and an index below columns * rows.
    pub fn position(&self, local_trace: usize) -> (usize, usize) {
        let columns = self.columns.max(1);
        let row = local_trace / columns;
        let column = local_trace % columns;
        (
            if self.serpentine && row % 2 == 1 {
                columns - 1 - column
            } else {
                column
            },
            row,
        )
    }

    fn same_mapping(&self, other: &Self) -> bool {
        self.channel_id == other.channel_id
            && self.origin_us == other.origin_us
            && self.sample_interval_us == other.sample_interval_us
            && self.samples_per_trace == other.samples_per_trace
            && self.trace_period_us == other.trace_period_us
            && self.columns == other.columns
            && self.rows == other.rows
            && self.serpentine == other.serpentine
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanIgnored {
    pub before_origin: u64,
    pub off_grid: u64,
    pub idle: u64,
    pub older_frame: u64,
    pub duplicates: u64,
}

enum Slot {
    BeforeOrigin,
    OffGrid,
    Idle,
    Sample {
        frame: u64,
        trace: usize,
        index: usize,
    },
}

#[derive(Clone, Debug)]
pub struct ScanBuffer {
    pub config: ScanConfig,
    pub frame_index: Option<u64>,
    /// Only the latest frame is retained. Missing cells are explicitly None.
    pub traces: BTreeMap<usize, Vec<Option<f64>>>,
    pub ignored: ScanIgnored,
    mapping: ScanConfig,
}

impl ScanBuffer {
    pub fn new(config: ScanConfig) -> Result<Self, String> {
        config.validate()?;
        Ok(Self {
            mapping: config.clone(),
            config,
            frame_index: None,
            traces: BTreeMap::new(),
            ignored: ScanIgnored::default(),
        })
    }

    pub fn clear(&mut self) {
        self.traces.clear();
        self.frame_index = None;
        self.ignored = ScanIgnored::default();
        self.mapping = self.config.clone();
    }

    fn slot(&self, time_us: u64) -> Slot {
        let Some(delta) = time_us.checked_sub(self.config.origin_us) else {
            return Slot::BeforeOrigin;
        };
        let trace = delta / self.config.trace_period_us;
        let within = delta % self.config.trace_period_us;
        let interval = u64::from(self.config.sample_interval_us);
        if within >= self.config.samples_per_trace as u64 * interval {
            return Slot::Idle;
        }
        if within % interval != 0 {
            return Slot::OffGrid;
        }
        let count = (self.config.columns * self.config.rows) as u64;
        Slot::Sample {
            frame: trace / count,
            trace: (trace % count) as usize,
            index: (within / interval) as usize,
        }
    }

    /// Map samples by device timestamp, independently of transport segmentation.
    /// A failed batch never changes stored cells, current frame, or counters.
    /// Changing mapping fields requires clear(); changing only the gate is safe.
    pub fn ingest(
        &mut self,
        start_us: u64,
        interval_us: u32,
        values: &[f32],
    ) -> Result<(), String> {
        self.config.validate()?;
        if !self.config.same_mapping(&self.mapping) {
            return Err("Clear the scan before changing its timestamp or raster mapping.".into());
        }
        if values.is_empty() {
            return Err("A scan batch must contain at least one sample.".into());
        }
        if values.len() > 1 && interval_us != self.config.sample_interval_us {
            return Err(format!(
                "Incoming sample interval {interval_us} us differs from configured scan interval {} us.",
                self.config.sample_interval_us
            ));
        }
        let last = u64::try_from(values.len() - 1)
            .ok()
            .and_then(|count| count.checked_mul(u64::from(interval_us)))
            .and_then(|span| start_us.checked_add(span));
        if last.is_none() {
            return Err("Scan sample timestamps overflow u64 microseconds.".into());
        }
        for (index, value) in values.iter().enumerate() {
            if !value.is_finite() {
                return Err("Scan samples must be finite.".into());
            }
            let time = start_us + index as u64 * u64::from(interval_us);
            if let Slot::Sample {
                frame,
                trace,
                index,
            } = self.slot(time)
            {
                if self.frame_index == Some(frame) {
                    if let Some(Some(previous)) =
                        self.traces.get(&trace).and_then(|row| row.get(index))
                    {
                        if *previous != f64::from(*value) {
                            return Err(format!(
                                "Conflicting scan value in frame {frame}, trace {trace}, sample {index}."
                            ));
                        }
                    }
                }
            }
        }
        for (index, value) in values.iter().enumerate() {
            let time = start_us + index as u64 * u64::from(interval_us);
            match self.slot(time) {
                Slot::BeforeOrigin => {
                    self.ignored.before_origin = self.ignored.before_origin.saturating_add(1);
                }
                Slot::OffGrid => {
                    self.ignored.off_grid = self.ignored.off_grid.saturating_add(1);
                }
                Slot::Idle => self.ignored.idle = self.ignored.idle.saturating_add(1),
                Slot::Sample {
                    frame,
                    trace,
                    index,
                } => {
                    if self.frame_index.is_some_and(|current| frame < current) {
                        self.ignored.older_frame = self.ignored.older_frame.saturating_add(1);
                        continue;
                    }
                    if self.frame_index != Some(frame) {
                        self.traces.clear();
                        self.frame_index = Some(frame);
                    }
                    let row = self
                        .traces
                        .entry(trace)
                        .or_insert_with(|| vec![None; self.config.samples_per_trace]);
                    if row[index].is_some() {
                        self.ignored.duplicates = self.ignored.duplicates.saturating_add(1);
                    } else {
                        row[index] = Some(f64::from(*value));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn sample_count(&self) -> usize {
        self.traces
            .values()
            .flat_map(|trace| trace.iter())
            .filter(|value| value.is_some())
            .count()
    }

    pub fn latest_trace(&self) -> Option<(usize, &[Option<f64>])> {
        self.traces
            .last_key_value()
            .map(|(&index, trace)| (index, trace.as_slice()))
    }

    /// An incomplete gate has no value; missing samples never become zero.
    pub fn gate_value(&self, local_trace: usize) -> Option<f64> {
        self.config.validate().ok()?;
        let gate = self
            .traces
            .get(&local_trace)?
            .get(self.config.gate_start..self.config.gate_end)?;
        let mut peak = 0.0_f64;
        let mut peak_index = self.config.gate_start;
        for (index, value) in gate.iter().enumerate() {
            let value = (*value)?;
            if !value.is_finite() {
                return None;
            }
            if value.abs() > peak {
                peak = value.abs();
                peak_index = self.config.gate_start + index;
            }
        }
        match self.config.metric {
            GateMetric::PeakAbs => Some(peak),
            GateMetric::PeakTimeUs => {
                Some(peak_index as f64 * f64::from(self.config.sample_interval_us))
            }
            GateMetric::Rms | GateMetric::MeanAbs if peak == 0.0 => Some(0.0),
            metric => {
                let normalized: f64 = gate
                    .iter()
                    .map(|value| {
                        let value = value.expect("complete gate checked above").abs() / peak;
                        if metric == GateMetric::Rms {
                            value * value
                        } else {
                            value
                        }
                    })
                    .sum::<f64>()
                    / gate.len() as f64;
                let normalized = normalized.clamp(0.0, 1.0);
                Some(if metric == GateMetric::Rms {
                    normalized.sqrt() * peak
                } else {
                    normalized * peak
                })
            }
        }
    }
}
