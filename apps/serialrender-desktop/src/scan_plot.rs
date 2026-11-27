//! A-, B-, and C-scan views of explicitly configured timestamped traces.
use gtk::cairo;
use serialrender_core::scan::{GateMetric, ScanBuffer};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanMode {
    A,
    B,
    C,
}

const MISSING: u32 = 0xff273446;
const LEFT: f64 = 96.0;
const TOP: f64 = 90.0;
const BOTTOM: f64 = 82.0;
const LEGEND: f64 = 112.0;

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

struct Raster {
    width: usize,
    height: usize,
    values: Vec<Option<f64>>,
}

fn text(context: &cairo::Context, x: f64, y: f64, value: &str, size: f64) {
    context.select_font_face(
        "Segoe UI",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Normal,
    );
    context.set_font_size(size);
    context.move_to(x, y);
    let _ = context.show_text(value);
}

fn x_tick(context: &cairo::Context, rect: Rect, center: f64, value: &str) {
    context.select_font_face(
        "Segoe UI",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Normal,
    );
    context.set_font_size(10.0);
    let (bearing, width) = context
        .text_extents(value)
        .map(|extents| (extents.x_bearing(), extents.width()))
        .unwrap_or((0.0, 0.0));
    let x = (center - width / 2.0)
        .max(rect.x)
        .min((rect.x + rect.width - width).max(rect.x));
    text(
        context,
        x - bearing,
        rect.y + rect.height + 20.0,
        value,
        10.0,
    );
}

fn number(value: f64) -> String {
    if value.abs() >= 1e6 || (value != 0.0 && value.abs() < 0.001) {
        format!("{value:.3e}")
    } else {
        let formatted = format!("{value:.3}");
        let compact = formatted.trim_end_matches('0').trim_end_matches('.');
        if compact == "-0" {
            "0".into()
        } else {
            compact.into()
        }
    }
}

fn normalized(value: f64, range: (f64, f64)) -> f64 {
    let scale = range.0.abs().max(range.1.abs()).max(value.abs());
    if scale == 0.0 || !scale.is_finite() {
        return 0.5;
    }
    let denominator = range.1 / scale - range.0 / scale;
    if denominator <= 0.0 {
        return 0.5;
    }
    ((value / scale - range.0 / scale) / denominator).clamp(0.0, 1.0)
}

fn chosen_range(requested: Option<(f64, f64)>, automatic: (f64, f64)) -> (f64, f64) {
    requested
        .filter(|(low, high)| low.is_finite() && high.is_finite() && low < high)
        .unwrap_or(automatic)
}

fn waveform_range(scan: &ScanBuffer) -> (f64, f64) {
    let mut low = 0.0_f64;
    let mut high = 0.0_f64;
    for value in scan.traces.values().flatten().flatten() {
        if value.is_finite() {
            low = low.min(*value);
            high = high.max(*value);
        }
    }
    if low == high {
        (-1.0, 1.0)
    } else {
        (low, high)
    }
}

fn intensity_range(values: &[Option<f64>]) -> (f64, f64) {
    let high = values
        .iter()
        .flatten()
        .filter(|value| value.is_finite())
        .copied()
        .fold(0.0_f64, f64::max);
    (0.0, if high > 0.0 { high } else { 1.0 })
}

fn palette(fraction: f64) -> u32 {
    // A monotonic-luminance approximation with a distinct missing-data color.
    let stops = [
        (0.0, [17.0, 26.0, 79.0]),
        (0.25, [31.0, 93.0, 157.0]),
        (0.50, [39.0, 160.0, 166.0]),
        (0.75, [134.0, 207.0, 100.0]),
        (1.0, [253.0, 235.0, 84.0]),
    ];
    let position = fraction.clamp(0.0, 1.0);
    let segment = ((position * 4.0).floor() as usize).min(3);
    let (begin, a) = stops[segment];
    let (end, b) = stops[segment + 1];
    let weight = (position - begin) / (end - begin);
    let color = |index: usize| (a[index] + weight * (b[index] - a[index])).round() as u32;
    0xff000000 | color(0) << 16 | color(1) << 8 | color(2)
}

fn set_pixel(data: &mut [u8], offset: usize, pixel: u32) {
    data[offset..offset + 4].copy_from_slice(&pixel.to_ne_bytes());
}

fn heat_surface(raster: &Raster, range: (f64, f64)) -> Result<cairo::ImageSurface, String> {
    let mut surface = cairo::ImageSurface::create(
        cairo::Format::ARgb32,
        raster.width as i32,
        raster.height as i32,
    )
    .map_err(|error| error.to_string())?;
    let stride = surface.stride() as usize;
    {
        let mut data = surface.data().map_err(|error| error.to_string())?;
        for y in 0..raster.height {
            for x in 0..raster.width {
                let pixel = raster.values[y * raster.width + x]
                    .filter(|value| value.is_finite())
                    .map(|value| palette(normalized(value, range)))
                    .unwrap_or(MISSING);
                set_pixel(&mut data, y * stride + x * 4, pixel);
            }
        }
    }
    surface.mark_dirty();
    Ok(surface)
}

fn b_raster(scan: &ScanBuffer) -> Raster {
    let trace_count = scan.config.columns * scan.config.rows;
    let width = trace_count.min(1024);
    let height = scan.config.samples_per_trace.min(512);
    let mut raster = Raster {
        width,
        height,
        values: vec![None; width * height],
    };
    for (&trace, samples) in &scan.traces {
        if trace >= trace_count {
            continue;
        }
        let x = trace * width / trace_count;
        for (index, value) in samples
            .iter()
            .enumerate()
            .take(scan.config.samples_per_trace)
        {
            let Some(value) = value.filter(|value| value.is_finite()) else {
                continue;
            };
            let y = index * height / scan.config.samples_per_trace;
            let cell = &mut raster.values[y * width + x];
            let amplitude = value.abs();
            *cell = Some(cell.map_or(amplitude, |previous| previous.max(amplitude)));
        }
    }
    raster
}

fn c_raster(scan: &ScanBuffer) -> Raster {
    let mut raster = Raster {
        width: scan.config.columns,
        height: scan.config.rows,
        values: vec![None; scan.config.columns * scan.config.rows],
    };
    for trace in 0..raster.values.len() {
        let (x, y) = scan.config.position(trace);
        raster.values[y * raster.width + x] = scan.gate_value(trace);
    }
    raster
}

fn image(context: &cairo::Context, rect: Rect, raster: &Raster, range: (f64, f64)) {
    match heat_surface(raster, range) {
        Ok(surface) => {
            let _ = context.save();
            context.rectangle(rect.x, rect.y, rect.width, rect.height);
            context.clip();
            context.translate(rect.x, rect.y);
            context.scale(
                rect.width / raster.width as f64,
                rect.height / raster.height as f64,
            );
            if context.set_source_surface(&surface, 0.0, 0.0).is_ok() {
                context.source().set_filter(cairo::Filter::Nearest);
                let _ = context.paint();
            }
            let _ = context.restore();
        }
        Err(error) => {
            context.set_source_rgb(0.96, 0.57, 0.48);
            text(context, rect.x + 10.0, rect.y + 30.0, &error, 12.0);
        }
    }
}

fn border(context: &cairo::Context, rect: Rect) {
    context.set_source_rgb(0.23, 0.30, 0.39);
    context.set_line_width(1.0);
    context.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = context.stroke();
}

fn legend(context: &cairo::Context, rect: Rect, range: (f64, f64), title: &str) {
    let x = rect.x + rect.width + 18.0;
    for step in 0..128 {
        let color = palette(1.0 - step as f64 / 127.0);
        context.set_source_rgb(
            ((color >> 16) & 255) as f64 / 255.0,
            ((color >> 8) & 255) as f64 / 255.0,
            (color & 255) as f64 / 255.0,
        );
        context.rectangle(
            x,
            rect.y + rect.height * step as f64 / 128.0,
            16.0,
            rect.height / 128.0 + 0.5,
        );
        let _ = context.fill();
    }
    context.set_source_rgb(0.557, 0.616, 0.698);
    text(context, x, rect.y - 10.0, title, 10.0);
    text(context, x + 21.0, rect.y + 10.0, &number(range.1), 10.0);
    text(
        context,
        x + 21.0,
        rect.y + rect.height,
        &number(range.0),
        10.0,
    );
    context.set_source_rgb(0.153, 0.204, 0.275);
    context.rectangle(x, rect.y + rect.height + 16.0, 16.0, 12.0);
    let _ = context.fill();
    context.set_source_rgb(0.557, 0.616, 0.698);
    text(
        context,
        x + 21.0,
        rect.y + rect.height + 26.0,
        "Missing",
        10.0,
    );
}

fn matrix_axes(
    context: &cairo::Context,
    rect: Rect,
    dimensions: (usize, usize),
    y_scale: f64,
    labels: (&str, &str),
) {
    border(context, rect);
    context.set_source_rgb(0.557, 0.616, 0.698);
    for tick in 0..=4 {
        let x_index = ((dimensions.0 - 1) as f64 * tick as f64 / 4.0).round();
        let y_index = ((dimensions.1 - 1) as f64 * tick as f64 / 4.0).round();
        let x = rect.x + (x_index + 0.5) / dimensions.0 as f64 * rect.width;
        let y = rect.y + (y_index + 0.5) / dimensions.1 as f64 * rect.height;
        x_tick(context, rect, x, &format!("{x_index:.0}"));
        text(context, 4.0, y + 4.0, &number(y_index * y_scale), 10.0);
    }
    text(context, rect.x, rect.y + rect.height + 42.0, labels.0, 12.0);
    text(context, 4.0, rect.y - 10.0, labels.1, 11.0);
}

fn draw_a(
    context: &cairo::Context,
    rect: Rect,
    scan: &ScanBuffer,
    range: Option<(f64, f64)>,
    unit: &str,
) {
    let range = chosen_range(range, waveform_range(scan));
    let last_index = (scan.config.samples_per_trace - 1) as f64;
    let last_delay = last_index * f64::from(scan.config.sample_interval_us);
    context.set_source_rgb(0.051, 0.075, 0.114);
    context.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = context.fill();
    context.set_line_width(1.0);
    for tick in 0..=8 {
        context.set_source_rgba(0.153, 0.204, 0.275, if tick % 2 == 0 { 0.8 } else { 0.35 });
        let fraction = tick as f64 / 8.0;
        context.move_to(rect.x, rect.y + fraction * rect.height);
        context.line_to(rect.x + rect.width, rect.y + fraction * rect.height);
        context.move_to(rect.x + fraction * rect.width, rect.y);
        context.line_to(rect.x + fraction * rect.width, rect.y + rect.height);
        let _ = context.stroke();
    }
    let gate_left = rect.x + scan.config.gate_start as f64 / last_index * rect.width;
    let gate_right = rect.x + (scan.config.gate_end - 1) as f64 / last_index * rect.width;
    context.set_source_rgba(0.616, 0.549, 1.0, 0.10);
    context.rectangle(
        gate_left,
        rect.y,
        (gate_right - gate_left).max(1.0),
        rect.height,
    );
    let _ = context.fill();
    context.set_source_rgb(0.616, 0.549, 1.0);
    context.move_to(gate_left, rect.y + 5.0);
    context.line_to(gate_right, rect.y + 5.0);
    let _ = context.stroke();
    text(context, gate_left + 3.0, rect.y + 18.0, "Gate", 10.0);
    if let Some((index, samples)) = scan.latest_trace() {
        context.set_source_rgb(0.271, 0.863, 0.769);
        context.set_line_width(1.8);
        context.set_line_join(cairo::LineJoin::Round);
        let mut previous_present = false;
        for (sample_index, value) in samples.iter().enumerate() {
            let Some(value) = value.filter(|value| value.is_finite()) else {
                previous_present = false;
                continue;
            };
            let x = rect.x + sample_index as f64 / last_index * rect.width;
            let y = rect.y + (1.0 - normalized(value, range)) * rect.height;
            if previous_present {
                context.line_to(x, y);
            } else {
                context.move_to(x, y);
            }
            previous_present = true;
        }
        let _ = context.stroke();
        for (sample_index, value) in samples.iter().enumerate() {
            if let Some(value) = value.filter(|value| value.is_finite()) {
                let isolated = (sample_index == 0 || samples[sample_index - 1].is_none())
                    && (sample_index + 1 == samples.len() || samples[sample_index + 1].is_none());
                if isolated {
                    let x = rect.x + sample_index as f64 / last_index * rect.width;
                    let y = rect.y + (1.0 - normalized(value, range)) * rect.height;
                    context.arc(x, y, 2.0, 0.0, std::f64::consts::TAU);
                    let _ = context.fill();
                }
            }
        }
        context.set_source_rgb(0.557, 0.616, 0.698);
        text(
            context,
            rect.x,
            rect.y + rect.height + 66.0,
            &format!("Latest trace {index}; missing samples break the waveform."),
            11.0,
        );
    }
    border(context, rect);
    context.set_source_rgb(0.557, 0.616, 0.698);
    for tick in 0..=4 {
        let fraction = tick as f64 / 4.0;
        let value = range.0 * (1.0 - fraction) + range.1 * fraction;
        text(
            context,
            4.0,
            rect.y + (1.0 - fraction) * rect.height + 4.0,
            &number(value),
            10.0,
        );
        x_tick(
            context,
            rect,
            rect.x + fraction * rect.width,
            &number(last_delay * fraction),
        );
    }
    text(
        context,
        rect.x,
        rect.y + rect.height + 42.0,
        "Delay from configured trace start (us)",
        12.0,
    );
    text(
        context,
        4.0,
        rect.y - 10.0,
        if unit.is_empty() { "Amplitude" } else { unit },
        11.0,
    );
}

/// Draw one configured channel. Raster axes are indices, not measured positions.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    context: &cairo::Context,
    width: f64,
    height: f64,
    mode: ScanMode,
    scan: &ScanBuffer,
    name: &str,
    unit: &str,
    range: Option<(f64, f64)>,
) {
    context.set_source_rgb(0.043, 0.063, 0.098);
    let _ = context.paint();
    if scan.config.validate().is_err()
        || !width.is_finite()
        || !height.is_finite()
        || width < 240.0
        || height < 240.0
    {
        return;
    }
    let mode_name = match mode {
        ScanMode::A => "A-scan / waveform",
        ScanMode::B => "B-scan / trace cross-section",
        ScanMode::C => "C-scan / gated raster map",
    };
    let frame = scan
        .frame_index
        .map(|value| value.to_string())
        .unwrap_or_else(|| "waiting".into());
    context.set_source_rgb(0.906, 0.933, 0.973);
    text(
        context,
        18.0,
        24.0,
        &format!("{mode_name} - {name} [{unit}]"),
        15.0,
    );
    context.set_source_rgb(0.557, 0.616, 0.698);
    text(
        context,
        18.0,
        44.0,
        &format!(
            "Frame {frame} | {} stored samples | {} samples/trace | gate {}..{} (end excluded)",
            scan.sample_count(),
            scan.config.samples_per_trace,
            scan.config.gate_start,
            scan.config.gate_end
        ),
        11.0,
    );
    let explanation = match mode {
        ScanMode::A => "Configured device-time trace; no physical depth calibration is applied.",
        ScanMode::B => "Horizontal: trace acquisition index. Color: absolute amplitude; gray: missing. Dense cells show their peak.",
        ScanMode::C => "Configured raster indices; physical X/Y positions are not measured. Incomplete gates remain gray.",
    };
    text(context, 18.0, 62.0, explanation, 10.0);
    let rect = Rect {
        x: LEFT,
        y: TOP,
        width: (width - LEFT - if mode == ScanMode::A { 28.0 } else { LEGEND }).max(1.0),
        height: (height - TOP - BOTTOM).max(1.0),
    };
    match mode {
        ScanMode::A => draw_a(context, rect, scan, range, unit),
        ScanMode::B => {
            let raster = b_raster(scan);
            let range = chosen_range(range, intensity_range(&raster.values));
            image(context, rect, &raster, range);
            matrix_axes(
                context,
                rect,
                (
                    scan.config.columns * scan.config.rows,
                    scan.config.samples_per_trace,
                ),
                f64::from(scan.config.sample_interval_us),
                ("Trace acquisition index in this frame", "Delay (us)"),
            );
            legend(
                context,
                rect,
                range,
                if unit.is_empty() {
                    "Abs. amplitude"
                } else {
                    unit
                },
            );
        }
        ScanMode::C => {
            let raster = c_raster(scan);
            let range = chosen_range(range, intensity_range(&raster.values));
            image(context, rect, &raster, range);
            matrix_axes(
                context,
                rect,
                (scan.config.columns, scan.config.rows),
                1.0,
                ("Raster X index", "Raster Y"),
            );
            let metric = match scan.config.metric {
                GateMetric::PeakAbs => "Peak |value|",
                GateMetric::Rms => "Gate RMS",
                GateMetric::MeanAbs => "Mean |value|",
                GateMetric::PeakTimeUs => "Peak delay us",
            };
            legend(context, rect, range, metric);
            context.set_source_rgb(0.557, 0.616, 0.698);
            text(
                context,
                rect.x,
                rect.y + rect.height + 66.0,
                if scan.config.serpentine {
                    "Raster ordering: alternating rows (serpentine)."
                } else {
                    "Raster ordering: left to right on every row."
                },
                11.0,
            );
        }
    }
}

pub fn export_png(
    path: &str,
    mode: ScanMode,
    scan: &ScanBuffer,
    name: &str,
    unit: &str,
    range: Option<(f64, f64)>,
) -> Result<(), String> {
    scan.config.validate()?;
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1400, 900)
        .map_err(|error| error.to_string())?;
    let context = cairo::Context::new(&surface).map_err(|error| error.to_string())?;
    draw(&context, 1400.0, 900.0, mode, scan, name, unit, range);
    surface.flush();
    let mut writer = crate::state::create_file(path).map_err(|error| error.to_string())?;
    surface
        .write_to_png(&mut writer)
        .map_err(|error| error.to_string())?;
    writer.flush().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serialrender_core::scan::ScanConfig;

    #[test]
    fn b_scan_peak_reduction_keeps_missing_cells_distinct_from_zero() {
        let config = ScanConfig {
            samples_per_trace: 4,
            columns: 256,
            rows: 8,
            gate_end: 4,
            ..ScanConfig::default()
        };
        let mut scan = ScanBuffer::new(config).unwrap();
        scan.traces
            .insert(0, vec![Some(-9.0), None, Some(0.0), None]);
        scan.traces.insert(1, vec![Some(1.0), None, None, None]);
        let raster = b_raster(&scan);
        assert_eq!((raster.width, raster.height), (1024, 4));
        assert_eq!(raster.values[0], Some(9.0));
        assert_eq!(raster.values[1024], None);
        assert_eq!(raster.values[2048], Some(0.0));
        let mut surface = heat_surface(&raster, (0.0, 9.0)).unwrap();
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        assert_eq!(&data[stride..stride + 4], &MISSING.to_ne_bytes());
        assert_ne!(&data[2 * stride..2 * stride + 4], &MISSING.to_ne_bytes());
    }

    #[test]
    fn c_scan_maps_serpentine_gate_values_and_does_not_paint_incomplete_gates() {
        let config = ScanConfig {
            samples_per_trace: 4,
            columns: 2,
            rows: 2,
            gate_start: 1,
            gate_end: 3,
            serpentine: true,
            ..ScanConfig::default()
        };
        let mut scan = ScanBuffer::new(config).unwrap();
        scan.traces
            .insert(2, vec![Some(0.0), Some(-4.0), Some(2.0), None]);
        scan.traces
            .insert(3, vec![Some(0.0), Some(8.0), None, None]);
        let raster = c_raster(&scan);
        assert_eq!(raster.values, vec![None, None, None, Some(4.0)]);
    }

    #[test]
    fn all_scan_modes_render_extreme_values_and_sparse_traces_without_cairo_errors() {
        let config = ScanConfig {
            samples_per_trace: 4,
            columns: 2,
            rows: 2,
            gate_end: 4,
            ..ScanConfig::default()
        };
        let mut scan = ScanBuffer::new(config).unwrap();
        scan.traces
            .insert(0, vec![Some(-f64::MAX), None, Some(f64::MAX), Some(0.0)]);
        scan.frame_index = Some(0);
        for mode in [ScanMode::A, ScanMode::B, ScanMode::C] {
            let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 800, 500).unwrap();
            let context = cairo::Context::new(&surface).unwrap();
            draw(
                &context,
                800.0,
                500.0,
                mode,
                &scan,
                "Sparse signal",
                "V",
                None,
            );
            context.status().unwrap();
        }
        assert_eq!(normalized(0.0, (-f64::MAX, f64::MAX)), 0.5);
        assert_eq!(normalized(f64::MAX, (0.0, f64::MAX)), 1.0);
    }
}
