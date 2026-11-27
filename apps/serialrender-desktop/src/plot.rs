use crate::state::{State, COLORS};
use gtk::cairo;
use serialrender_core::Sample;
use std::io::Write;

pub const LEFT: f64 = 88.0;
pub const RIGHT: f64 = 22.0;

fn label(context: &cairo::Context, x: f64, y: f64, value: &str, size: f64) {
    context.select_font_face(
        "Segoe UI",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Normal,
    );
    context.set_font_size(size);
    context.move_to(x, y);
    let _ = context.show_text(value);
}

fn x_tick(context: &cairo::Context, center: f64, y: f64, value: &str, size: f64, plot_width: f64) {
    context.select_font_face(
        "Segoe UI",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Normal,
    );
    context.set_font_size(size);
    let (bearing, width) = context
        .text_extents(value)
        .map(|extents| (extents.x_bearing(), extents.width()))
        .unwrap_or((0.0, 0.0));
    let x = (center - width / 2.0)
        .max(LEFT)
        .min((LEFT + plot_width - width).max(LEFT));
    label(context, x - bearing, y, value, size);
}

fn grid(context: &cairo::Context, top: f64, width: f64, height: f64, low: f64, high: f64) {
    context.set_source_rgb(0.051, 0.075, 0.114);
    context.rectangle(LEFT, top, width, height);
    let _ = context.fill();
    context.set_line_width(1.0);
    for tick in 0..=8 {
        context.set_source_rgba(0.153, 0.204, 0.275, if tick % 2 == 0 { 0.8 } else { 0.35 });
        let y = top + height * f64::from(tick) / 8.0;
        context.move_to(LEFT, y);
        context.line_to(LEFT + width, y);
        let _ = context.stroke();
    }
    for tick in 0..=10 {
        context.set_source_rgba(0.153, 0.204, 0.275, if tick % 2 == 0 { 0.8 } else { 0.35 });
        let x = LEFT + width * f64::from(tick) / 10.0;
        context.move_to(x, top);
        context.line_to(x, top + height);
        let _ = context.stroke();
    }
    if low < 0.0 && high > 0.0 {
        let zero = top + (1.0 - normalized_y(0.0, low, high)) * height;
        context.set_source_rgba(0.56, 0.64, 0.75, 0.35);
        context.move_to(LEFT, zero);
        context.line_to(LEFT + width, zero);
        let _ = context.stroke();
    }
    context.set_source_rgb(0.557, 0.616, 0.698);
    label(context, 8.0, top + 5.0, &axis_label(high), 11.0);
    label(context, 8.0, top + height, &axis_label(low), 11.0);
}

fn axis_label(value: f64) -> String {
    if value.abs() >= 1e6 || (value != 0.0 && value.abs() < 0.001) {
        format!("{value:.2e}")
    } else {
        format!("{value:.4}")
    }
}

fn normalized_y(value: f64, low: f64, high: f64) -> f64 {
    let scale = low.abs().max(high.abs());
    if scale == 0.0 {
        return 0.5;
    }
    let denominator = high / scale - low / scale;
    if denominator <= 0.0 {
        return 0.5;
    }
    ((value / scale - low / scale) / denominator).clamp(-1e6, 1e6)
}

fn limits(points: impl Iterator<Item = f64>) -> (f64, f64) {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for value in points {
        low = low.min(value);
        high = high.max(value);
    }
    if !low.is_finite() || !high.is_finite() {
        return (-1.0, 1.0);
    }
    let scale = low.abs().max(high.abs());
    if scale == 0.0 {
        return (-1.0, 1.0);
    }
    let margin = ((high / scale - low / scale) * 0.08).max(1e-6);
    let bound = f64::MAX / scale;
    (
        ((low / scale - margin).max(-bound) * scale).max(-f64::MAX),
        ((high / scale + margin).min(bound) * scale).min(f64::MAX),
    )
}

/// Retain first/last and both extrema per horizontal pixel. Acquisition and
/// recording retain the original samples; only drawn geometry is reduced.
fn reduced_indices(points: &[&Sample], start: f64, span: f64, width: f64) -> Vec<usize> {
    if points.len() <= width as usize * 4 {
        return (0..points.len()).collect();
    }
    let mut output = Vec::with_capacity(width as usize * 4 + 4);
    let mut begin = 0;
    while begin < points.len() {
        let column = (((points[begin].time_us as f64 / 1e6 - start) / span) * width).floor();
        let (mut end, mut min, mut max) = (begin + 1, begin, begin);
        while end < points.len()
            && (((points[end].time_us as f64 / 1e6 - start) / span) * width).floor() == column
        {
            if points[end].value < points[min].value {
                min = end;
            }
            if points[end].value > points[max].value {
                max = end;
            }
            end += 1;
        }
        let mut retained = [begin, min, max, end - 1];
        retained.sort_unstable();
        for index in retained {
            if output.last() != Some(&index) {
                output.push(index);
            }
        }
        begin = end;
    }
    output
}

pub fn draw_time(context: &cairo::Context, width: f64, height: f64, state: &State) {
    context.set_source_rgb(0.043, 0.063, 0.098);
    let _ = context.paint();
    let channels: Vec<_> = state
        .session
        .channels
        .iter()
        .filter(|(id, _)| state.visibility.get(id).copied().unwrap_or(true))
        .collect();
    if channels.is_empty() {
        context.set_source_rgb(0.906, 0.933, 0.973);
        label(context, 30.0, 90.0, "No channels are visible", 18.0);
        context.set_source_rgb(0.557, 0.616, 0.698);
        label(
            context,
            30.0,
            120.0,
            "Connect a serial port, run the demo, or enable a channel in the sidebar.",
            13.0,
        );
        return;
    }
    let (start, end) = state.bounds();
    let plot_width = (width - LEFT - RIGHT).max(1.0);
    if !state.stacked {
        let mut x = LEFT;
        for (index, (id, channel)) in channels.iter().enumerate() {
            let name: String = channel.name.chars().take(22).collect();
            let name = if channel.name.chars().count() > 22 {
                format!("{name}…")
            } else {
                name
            };
            context.select_font_face(
                "Segoe UI",
                cairo::FontSlant::Normal,
                cairo::FontWeight::Normal,
            );
            context.set_font_size(11.0);
            let item_width = context
                .text_extents(&name)
                .map_or(120.0, |text| text.x_advance())
                + 32.0;
            let overflow_width = if index + 1 < channels.len() {
                68.0
            } else {
                0.0
            };
            if x + item_width > width - RIGHT - overflow_width {
                context.set_source_rgb(0.557, 0.616, 0.698);
                label(
                    context,
                    x,
                    17.0,
                    &format!("+{} channels", channels.len() - index),
                    10.0,
                );
                break;
            }
            let color = COLORS[usize::from(**id) % COLORS.len()];
            context.set_source_rgb(color.0, color.1, color.2);
            context.arc(x + 3.0, 13.0, 3.0, 0.0, std::f64::consts::TAU);
            let _ = context.fill();
            context.set_source_rgb(0.906, 0.933, 0.973);
            label(context, x + 13.0, 17.0, &name, 11.0);
            x += item_width;
        }
    }
    let lane_count = if state.stacked { channels.len() } else { 1 };
    let lane_height = ((height - 20.0) / lane_count as f64).max(80.0);
    let overlay_limits = state.manual_y.unwrap_or_else(|| {
        limits(
            channels
                .iter()
                .flat_map(|(_, channel)| channel.samples.iter())
                .filter(|sample| {
                    let t = sample.time_us as f64 / 1e6;
                    t >= start && t <= end
                })
                .map(|sample| sample.value),
        )
    });
    for (index, (id, channel)) in channels.iter().enumerate() {
        let top = if state.stacked {
            index as f64 * lane_height + 28.0
        } else {
            28.0
        };
        let plot_height = (lane_height - 60.0).max(20.0);
        let points: Vec<_> = channel
            .samples
            .iter()
            .filter(|sample| {
                let t = sample.time_us as f64 / 1e6;
                t >= start && t <= end
            })
            .collect();
        let (low, high) = if state.stacked {
            state
                .manual_y
                .unwrap_or_else(|| limits(points.iter().map(|sample| sample.value)))
        } else {
            overlay_limits
        };
        if state.stacked || index == 0 {
            grid(context, top, plot_width, plot_height, low, high);
        }
        let color = COLORS[usize::from(**id) % COLORS.len()];
        context.set_source_rgb(color.0, color.1, color.2);
        if state.stacked {
            label(
                context,
                LEFT,
                top - 10.0,
                &format!("{} [{}]", channel.name, channel.unit),
                12.0,
            );
        }
        let _ = context.save();
        context.rectangle(LEFT, top, plot_width, plot_height);
        context.clip();
        context.set_line_width(if state.selected == Some(**id) {
            2.0
        } else {
            1.4
        });
        context.set_line_join(cairo::LineJoin::Round);
        let indices = reduced_indices(&points, start, state.span_s, plot_width);
        for (position, point_index) in indices.iter().enumerate() {
            let point = points[*point_index];
            let x = LEFT + (point.time_us as f64 / 1e6 - start) / state.span_s * plot_width;
            let y = top + (1.0 - normalized_y(point.value, low, high)) * plot_height;
            if position == 0 {
                context.move_to(x, y);
            } else {
                context.line_to(x, y);
            }
        }
        let _ = context.stroke();
        if points.len() == 1 {
            let point = points[0];
            let x = LEFT + (point.time_us as f64 / 1e6 - start) / state.span_s * plot_width;
            let y = top + (1.0 - normalized_y(point.value, low, high)) * plot_height;
            context.arc(x, y, 2.5, 0.0, std::f64::consts::TAU);
            let _ = context.fill();
        }
        let _ = context.restore();
        if state.stacked || index == channels.len() - 1 {
            for (cursor_index, seconds) in state.cursors.iter().enumerate() {
                if let Some(seconds) =
                    seconds.filter(|seconds| *seconds >= start && *seconds <= end)
                {
                    let x = LEFT + (seconds - start) / state.span_s * plot_width;
                    context.set_source_rgb(0.616, 0.549, 1.0);
                    context.set_line_width(1.0);
                    context.set_dash(&[4.0, 3.0], 0.0);
                    context.move_to(x, top);
                    context.line_to(x, top + plot_height);
                    let _ = context.stroke();
                    context.set_dash(&[], 0.0);
                    label(
                        context,
                        x + 3.0,
                        top + 13.0,
                        if cursor_index == 0 { "A" } else { "B" },
                        11.0,
                    );
                }
            }
            context.set_source_rgb(0.557, 0.616, 0.698);
            for tick in 0..=5 {
                let seconds = start + state.span_s * f64::from(tick) / 5.0;
                x_tick(
                    context,
                    LEFT + plot_width * f64::from(tick) / 5.0,
                    top + plot_height + 20.0,
                    &format!("{seconds:.3}s"),
                    10.0,
                    plot_width,
                );
            }
        }
    }
}

pub fn draw_spectrum(context: &cairo::Context, width: f64, height: f64, state: &State) {
    context.set_source_rgb(0.043, 0.063, 0.098);
    let _ = context.paint();
    let Some(spectrum) = &state.spectrum else {
        context.set_source_rgb(0.906, 0.933, 0.973);
        label(
            context,
            28.0,
            70.0,
            "FFT is not available for the current selection.",
            16.0,
        );
        context.set_source_rgb(0.557, 0.616, 0.698);
        label(
            context,
            28.0,
            98.0,
            "See the analysis message and sample-rate control above.",
            13.0,
        );
        return;
    };
    let top = 35.0;
    let plot_width = (width - LEFT - RIGHT).max(1.0);
    let plot_height = (height - 85.0).max(1.0);
    let peak = spectrum.amplitudes.iter().copied().fold(0.0, f64::max);
    let high = if peak > 0.0 {
        (peak * 1.1).min(f64::MAX)
    } else {
        1.0
    };
    let max_frequency = spectrum
        .frequencies
        .last()
        .copied()
        .unwrap_or(1.0)
        .max(1e-9);
    grid(context, top, plot_width, plot_height, 0.0, high);
    context.set_source_rgb(0.271, 0.863, 0.769);
    context.set_line_width(1.8);
    context.set_line_join(cairo::LineJoin::Round);
    for (index, (frequency, amplitude)) in spectrum
        .frequencies
        .iter()
        .zip(&spectrum.amplitudes)
        .enumerate()
    {
        let x = LEFT + frequency / max_frequency * plot_width;
        let y = top + (1.0 - amplitude / high) * plot_height;
        if index == 0 {
            context.move_to(x, y);
        } else {
            context.line_to(x, y);
        }
    }
    let _ = context.stroke();
    context.set_source_rgb(0.557, 0.616, 0.698);
    for tick in 0..=5 {
        x_tick(
            context,
            LEFT + plot_width * f64::from(tick) / 5.0,
            top + plot_height + 24.0,
            &format!("{:.2} Hz", max_frequency * (f64::from(tick) / 5.0)),
            11.0,
            plot_width,
        );
    }
    context.set_source_rgb(0.906, 0.933, 0.973);
    label(context, LEFT, 20.0, "Single-sided amplitude spectrum", 12.0);
}

pub fn export_png(state: &State, path: &str) -> Result<(), String> {
    let count = state
        .visibility
        .values()
        .filter(|visible| **visible)
        .count();
    let height = if state.stacked {
        (count as i32 * 180).clamp(600, 12000)
    } else {
        800
    };
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1400, height)
        .map_err(|e| e.to_string())?;
    let context = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
    draw_time(&context, 1400.0, f64::from(height), state);
    surface.flush();
    let mut writer = crate::state::create_file(path).map_err(|e| e.to_string())?;
    surface
        .write_to_png(&mut writer)
        .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_finite_values_keep_axis_math_finite() {
        let (low, high) = limits([-f64::MAX, f64::MAX].into_iter());
        assert!(low.is_finite() && high.is_finite() && low < high);
        assert_eq!(normalized_y(0.0, low, high), 0.5);
        assert!(normalized_y(f64::MAX, -1.0, 1.0).is_finite());
        let (low, high) = limits([f64::MAX].into_iter());
        assert!(low.is_finite() && high.is_finite() && low < high);
    }

    #[test]
    fn display_reduction_keeps_narrow_peaks_and_time_order() {
        let mut samples: Vec<_> = (0..10_000)
            .map(|i| Sample {
                time_us: i * 100,
                value: 0.0,
            })
            .collect();
        samples[1234].value = 100.0;
        samples[1235].value = -90.0;
        let refs: Vec<_> = samples.iter().collect();
        let kept = reduced_indices(&refs, 0.0, 1.0, 100.0);
        assert!(kept.contains(&1234));
        assert!(kept.contains(&1235));
        assert!(kept.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(kept.len() <= 404);
    }
}
