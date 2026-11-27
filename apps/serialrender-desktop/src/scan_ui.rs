//! Scan setup and display controls; acquisition remains in State.
use crate::{
    scan_plot::{self, ScanMode},
    state::State,
};
use gtk::{glib, prelude::*};
use serialrender_core::{
    scan::{GateMetric, ScanConfig},
    ClockKind,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Shared = Rc<RefCell<State>>;

fn label(text: &str) -> gtk::Label {
    let widget = gtk::Label::new(Some(text));
    widget.set_xalign(0.0);
    widget.set_wrap(true);
    widget
}

fn helper(text: &str) -> gtk::Label {
    let widget = label(text);
    widget.add_css_class("helper");
    widget
}

fn field_label(text: &str) -> gtk::Label {
    let widget = label(text);
    widget.add_css_class("muted");
    widget.set_valign(gtk::Align::Center);
    widget
}

fn row() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, 8)
}
fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 8)
}

fn entry(text: &str, name: &str) -> gtk::Entry {
    let widget = gtk::Entry::new();
    widget.set_text(text);
    widget.set_widget_name(name);
    widget.set_hexpand(true);
    widget.set_width_chars(10);
    widget.set_max_width_chars(24);
    widget
}

fn spin(minimum: f64, maximum: f64, name: &str) -> gtk::SpinButton {
    let widget = gtk::SpinButton::with_range(minimum, maximum, 1.0);
    widget.set_numeric(true);
    widget.set_digits(0);
    widget.set_widget_name(name);
    widget.set_hexpand(true);
    widget.set_width_chars(8);
    widget
}

fn show_error(error: &gtk::Label, result: Result<(), String>) {
    match result {
        Ok(()) => {
            error.set_text("");
            error.set_visible(false);
        }
        Err(message) => {
            error.set_text(&message);
            error.set_visible(true);
        }
    }
}

#[derive(Clone)]
struct Setup {
    channel: gtk::SpinButton,
    origin: gtk::Entry,
    interval: gtk::SpinButton,
    samples: gtk::SpinButton,
    period: gtk::Entry,
    columns: gtk::SpinButton,
    rows: gtk::SpinButton,
    serpentine: gtk::CheckButton,
    gate_start: gtk::SpinButton,
    gate_end: gtk::SpinButton,
    metric: gtk::DropDown,
}

impl Setup {
    fn new(config: &ScanConfig) -> Self {
        let form = Self {
            channel: spin(0.0, f64::from(u16::MAX), "scan-channel"),
            origin: entry("0", "scan-origin"),
            interval: spin(1.0, f64::from(u32::MAX), "scan-interval"),
            samples: spin(2.0, 4096.0, "scan-samples"),
            period: entry("320000", "scan-period"),
            columns: spin(1.0, 256.0, "scan-columns"),
            rows: spin(1.0, 256.0, "scan-rows"),
            serpentine: gtk::CheckButton::with_label("Serpentine raster (alternate row direction)"),
            gate_start: spin(0.0, 4095.0, "scan-gate-start"),
            gate_end: spin(1.0, 4096.0, "scan-gate-end"),
            metric: gtk::DropDown::from_strings(&[
                "Peak absolute amplitude",
                "RMS amplitude",
                "Mean absolute amplitude",
                "Peak delay (µs)",
            ]),
        };
        form.metric.set_widget_name("scan-metric");
        form.set(config);
        form
    }

    fn set(&self, config: &ScanConfig) {
        self.channel.set_value(f64::from(config.channel_id));
        self.origin.set_text(&config.origin_us.to_string());
        self.interval
            .set_value(f64::from(config.sample_interval_us));
        self.samples.set_value(config.samples_per_trace as f64);
        self.period.set_text(&config.trace_period_us.to_string());
        self.columns.set_value(config.columns as f64);
        self.rows.set_value(config.rows as f64);
        self.serpentine.set_active(config.serpentine);
        self.gate_start.set_value(config.gate_start as f64);
        self.gate_end.set_value(config.gate_end as f64);
        self.metric.set_selected(match config.metric {
            GateMetric::PeakAbs => 0,
            GateMetric::Rms => 1,
            GateMetric::MeanAbs => 2,
            GateMetric::PeakTimeUs => 3,
        });
    }

    fn read(&self) -> Result<ScanConfig, String> {
        for control in [
            &self.channel,
            &self.interval,
            &self.samples,
            &self.columns,
            &self.rows,
            &self.gate_start,
            &self.gate_end,
        ] {
            control.update();
        }
        let config =
            ScanConfig {
                channel_id: self.channel.value() as u16,
                origin_us: self.origin.text().trim().parse().map_err(|_| {
                    "Origin must be a whole number of device microseconds.".to_string()
                })?,
                sample_interval_us: self.interval.value() as u32,
                samples_per_trace: self.samples.value() as usize,
                trace_period_us: self.period.text().trim().parse().map_err(|_| {
                    "Trace period must be a whole number of microseconds.".to_string()
                })?,
                columns: self.columns.value() as usize,
                rows: self.rows.value() as usize,
                serpentine: self.serpentine.is_active(),
                gate_start: self.gate_start.value() as usize,
                gate_end: self.gate_end.value() as usize,
                metric: match self.metric.selected() {
                    1 => GateMetric::Rms,
                    2 => GateMetric::MeanAbs,
                    3 => GateMetric::PeakTimeUs,
                    _ => GateMetric::PeakAbs,
                },
            };
        config.validate()?;
        Ok(config)
    }

    fn widget(&self) -> gtk::Grid {
        let grid = gtk::Grid::new();
        grid.set_column_spacing(16);
        grid.set_row_spacing(10);
        grid.add_css_class("compact");
        let controls: [(&str, &gtk::Widget, &str, &gtk::Widget); 5] = [
            (
                "Native channel ID",
                self.channel.upcast_ref(),
                "Trace 0 origin (device µs)",
                self.origin.upcast_ref(),
            ),
            (
                "Sample interval (µs)",
                self.interval.upcast_ref(),
                "Samples per trace",
                self.samples.upcast_ref(),
            ),
            (
                "Trace repetition (µs)",
                self.period.upcast_ref(),
                "C-scan columns",
                self.columns.upcast_ref(),
            ),
            (
                "C-scan rows",
                self.rows.upcast_ref(),
                "Gate start sample (included)",
                self.gate_start.upcast_ref(),
            ),
            (
                "Gate end sample (excluded)",
                self.gate_end.upcast_ref(),
                "C-scan metric",
                self.metric.upcast_ref(),
            ),
        ];
        for (index, (left, left_widget, right, right_widget)) in controls.into_iter().enumerate() {
            grid.attach(&field_label(left), 0, index as i32, 1, 1);
            grid.attach(left_widget, 1, index as i32, 1, 1);
            grid.attach(&field_label(right), 2, index as i32, 1, 1);
            grid.attach(right_widget, 3, index as i32, 1, 1);
        }
        grid.attach(&self.serpentine, 0, 5, 4, 1);
        grid
    }

    fn use_retained_timing(&self, state: &State) -> Result<(), String> {
        if state.session.clock_kind != ClockKind::Device {
            return Err("Scan timing requires native device timestamps; PC arrival times cannot define trace sampling.".into());
        }
        self.channel.update();
        self.samples.update();
        let channel_id = self.channel.value() as u16;
        let channel = state
            .session
            .channels
            .get(&channel_id)
            .ok_or("The selected native channel has no retained data.")?;
        let mut samples = channel.samples.iter();
        let first = samples
            .next()
            .ok_or("Wait for samples before using retained timing.")?;
        let second = samples
            .next()
            .ok_or("At least two uniformly timed samples are required.")?;
        let interval = second.time_us.checked_sub(first.time_us).filter(|interval| *interval > 0 && *interval <= u64::from(u32::MAX)).ok_or("Retained sample spacing must be a positive interval supported by the device clock.")?;
        let mut previous = second.time_us;
        for sample in samples {
            if sample.time_us.checked_sub(previous) != Some(interval) {
                return Err("Retained timestamps are not uniformly spaced. Enter the device's known sample interval, trace period, and origin manually.".into());
            }
            previous = sample.time_us;
        }
        let period = interval
            .checked_mul(self.samples.value() as u64)
            .ok_or("Trace period exceeds the timestamp range.")?;
        self.origin.set_text(&first.time_us.to_string());
        self.interval.set_value(interval as f64);
        self.period.set_text(&period.to_string());
        Ok(())
    }
}

fn browse(
    parent: &gtk::ApplicationWindow,
    target: &gtk::Entry,
    error: &gtk::Label,
    title: &'static str,
    save: bool,
) -> gtk::Button {
    let button = gtk::Button::with_label("Browse…");
    let parent = parent.downgrade();
    let target = target.downgrade();
    let error = error.downgrade();
    button.connect_clicked(move |_| {
        let (Some(parent), Some(target)) = (parent.upgrade(), target.upgrade()) else {
            return;
        };
        let dialog = gtk::FileDialog::builder().title(title).modal(true).build();
        let path = std::path::PathBuf::from(target.text().as_str());
        if save {
            dialog.set_initial_name(path.file_name().and_then(|name| name.to_str()));
        }
        if let Some(folder) = path.parent().filter(|path| path.is_dir()) {
            dialog.set_initial_folder(Some(&gtk::gio::File::for_path(folder)));
        }
        let target = target.downgrade();
        let error = error.clone();
        let selected = move |result: Result<gtk::gio::File, glib::Error>| match result {
            Ok(file) => {
                if let Some(path) = file.path() {
                    if let Some(target) = target.upgrade() {
                        target.set_text(&path.to_string_lossy());
                    }
                } else if let Some(error) = error.upgrade() {
                    show_error(&error, Err("Choose a local file path.".into()));
                }
            }
            Err(problem)
                if problem.matches(gtk::DialogError::Dismissed)
                    || problem.matches(gtk::DialogError::Cancelled) => {}
            Err(problem) => {
                if let Some(error) = error.upgrade() {
                    show_error(&error, Err(problem.to_string()));
                }
            }
        };
        if save {
            dialog.save(Some(&parent), None::<&gtk::gio::Cancellable>, selected);
        } else {
            dialog.open(Some(&parent), None::<&gtk::gio::Cancellable>, selected);
        }
    });
    button
}

fn selected_mode(picker: &gtk::DropDown) -> ScanMode {
    match picker.selected() {
        1 => ScanMode::B,
        2 => ScanMode::C,
        _ => ScanMode::A,
    }
}

/// Native timestamp mapping is explicit; packets are never treated as traces.
pub fn build(parent: &gtk::ApplicationWindow, state: &Shared) -> gtk::ScrolledWindow {
    let tab = column();
    tab.set_spacing(12);
    tab.set_margin_start(16);
    tab.set_margin_end(16);
    tab.set_margin_top(16);
    tab.set_margin_bottom(16);
    let heading = label("Scan workspace");
    heading.add_css_class("section-title");
    tab.append(&heading);
    tab.append(&helper(
        "Explore waveforms, cross-sections, and gated raster maps from timestamped data.",
    ));
    let initial = state
        .borrow()
        .scan
        .as_ref()
        .map(|scan| scan.config.clone())
        .unwrap_or_default();
    let setup = Setup::new(&initial);
    let error = label("");
    error.add_css_class("error");
    error.set_visible(false);
    let top = row();
    top.add_css_class("toolbar");
    top.add_css_class("compact");
    top.append(&field_label("View"));
    let mode = gtk::DropDown::from_strings(&[
        "A-scan · waveform",
        "B-scan · cross-section",
        "C-scan · gated raster",
    ]);
    mode.set_widget_name("scan-mode");
    mode.add_css_class("accent");
    mode.set_hexpand(true);
    top.append(&mode);
    let apply = gtk::Button::with_label("Apply scan setup");
    apply.set_widget_name("scan-apply");
    apply.add_css_class("suggested-action");
    top.append(&apply);
    let clear = gtk::Button::with_label("Clear scan");
    clear.set_widget_name("scan-clear");
    clear.set_tooltip_text(Some(
        "Clear the scan accumulator while retaining its timestamp origin and setup.",
    ));
    top.append(&clear);
    tab.append(&top);
    let view_help = helper("A-scan shows the latest trace against sample delay. Gaps remain blank; the shaded gate selects samples for C-scan metrics.");
    tab.append(&view_help);

    let settings = column();
    settings.set_spacing(12);
    settings.set_margin_top(12);
    settings.append(&helper("Define trace timing and an assumed raster using native device timestamps. Raster indices are not measured positions; sample delay is not calibrated depth."));
    settings.append(&setup.widget());
    let infer = gtk::Button::with_label("Use retained timing");
    infer.set_halign(gtk::Align::Start);
    infer.set_tooltip_text(Some("Set origin to the first retained sample and infer interval only from uniformly spaced native timestamps. This does not detect a physical trigger."));
    settings.append(&infer);
    settings.append(&helper("Retained timing starts trace 0 at the first retained sample. Align its origin with your trigger and allow a full trace in each repetition. Apply includes compatible retained samples and follows incoming data."));
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let config_path = entry(
        &format!("recordings/scan-setup-{stamp}.json"),
        "scan-config-path",
    );
    let config_row = row();
    config_row.append(&field_label("Setup file"));
    config_row.append(&config_path);
    config_row.append(&browse(
        parent,
        &config_path,
        &error,
        "Choose a scan setup file",
        false,
    ));
    settings.append(&config_row);
    let config_actions = row();
    let save = gtk::Button::with_label("Save applied setup");
    save.set_widget_name("scan-save");
    let load = gtk::Button::with_label("Load and apply setup");
    load.set_widget_name("scan-load");
    config_actions.append(&save);
    config_actions.append(&browse(
        parent,
        &config_path,
        &error,
        "Choose a new scan setup file",
        true,
    ));
    config_actions.append(&load);
    settings.append(&config_actions);
    settings.append(&helper("Save a setup alongside its session log. Load it before opening the recording to reconstruct the scan. Each frame holds up to 1,048,576 sample slots and replaces the previous frame."));
    let settings_scroll = gtk::ScrolledWindow::new();
    settings_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    settings_scroll.set_max_content_height(300);
    settings_scroll.set_propagate_natural_height(true);
    settings_scroll.set_child(Some(&settings));
    let expander = gtk::Expander::new(Some("Trace, gate, and raster setup"));
    expander.set_widget_name("scan-settings");
    expander.add_css_class("panel");
    expander.set_child(Some(&settings_scroll));
    tab.append(&expander);

    let scale = row();
    scale.add_css_class("toolbar");
    scale.add_css_class("compact");
    let auto = gtk::CheckButton::with_label("Auto scale");
    auto.set_active(true);
    let minimum = entry("0", "scan-scale-min");
    let maximum = entry("1", "scan-scale-max");
    minimum.set_width_chars(9);
    maximum.set_width_chars(9);
    minimum.set_sensitive(false);
    maximum.set_sensitive(false);
    let apply_scale = gtk::Button::with_label("Apply scale");
    let range: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
    scale.append(&auto);
    scale.append(&field_label("Minimum"));
    scale.append(&minimum);
    scale.append(&field_label("Maximum"));
    scale.append(&maximum);
    scale.append(&apply_scale);
    tab.append(&scale);
    tab.append(&error);
    let status = label("");
    status.add_css_class("status-bar");
    status.add_css_class("helper");
    status.set_selectable(true);
    status.set_widget_name("scan-status");
    let drawing = gtk::DrawingArea::new();
    drawing.add_css_class("plot-surface");
    drawing.set_content_width(600);
    drawing.set_content_height(360);
    drawing.set_hexpand(true);
    drawing.set_vexpand(true);
    tab.append(&drawing);
    tab.append(&status);
    let export_path = entry(&format!("recordings/scan-{stamp}.png"), "scan-export-path");
    let export = gtk::Button::with_label("Export scan PNG");
    export.set_widget_name("scan-export");
    let export_row = row();
    export_row.add_css_class("toolbar");
    export_row.add_css_class("compact");
    export_row.append(&field_label("Image"));
    export_row.append(&export_path);
    export_row.append(&browse(
        parent,
        &export_path,
        &error,
        "Choose a new scan image",
        true,
    ));
    export_row.append(&export);
    tab.append(&export_row);

    {
        let state = state.clone();
        let setup = setup.clone();
        let error = error.clone();
        let drawing = drawing.clone();
        apply.connect_clicked(move |_| {
            let result = setup
                .read()
                .and_then(|config| state.borrow_mut().configure_scan(config));
            show_error(&error, result);
            drawing.queue_draw();
        });
    }
    {
        let state = state.clone();
        let drawing = drawing.clone();
        clear.connect_clicked(move |_| {
            state.borrow_mut().clear_scan();
            drawing.queue_draw();
        });
    }
    {
        let state = state.clone();
        let setup = setup.clone();
        let error = error.clone();
        infer.connect_clicked(move |_| {
            let result = setup.use_retained_timing(&state.borrow());
            show_error(&error, result);
        });
    }
    {
        let state = state.clone();
        let path = config_path.clone();
        let error = error.clone();
        save.connect_clicked(move |_| {
            let result = state.borrow_mut().save_scan_config(&path.text());
            show_error(&error, result);
        });
    }
    {
        let state = state.clone();
        let setup = setup.clone();
        let path = config_path.clone();
        let error = error.clone();
        let drawing = drawing.clone();
        load.connect_clicked(move |_| {
            let result = state.borrow_mut().load_scan_config(&path.text());
            if result.is_ok() {
                if let Some(config) = state.borrow().scan.as_ref().map(|scan| scan.config.clone()) {
                    setup.set(&config);
                }
            }
            show_error(&error, result);
            drawing.queue_draw();
        });
    }
    {
        let minimum = minimum.clone();
        let maximum = maximum.clone();
        let range = range.clone();
        let drawing = drawing.clone();
        auto.connect_toggled(move |checkbox| {
            minimum.set_sensitive(!checkbox.is_active());
            maximum.set_sensitive(!checkbox.is_active());
            if checkbox.is_active() {
                range.set(None);
                drawing.queue_draw();
            }
        });
    }
    {
        let auto = auto.clone();
        let minimum = minimum.clone();
        let maximum = maximum.clone();
        let range = range.clone();
        let error = error.clone();
        let drawing = drawing.clone();
        apply_scale.connect_clicked(move |_| {
            let result = if auto.is_active() {
                range.set(None);
                Ok(())
            } else {
                match (minimum.text().parse::<f64>(), maximum.text().parse::<f64>()) {
                    (Ok(low), Ok(high)) if low.is_finite() && high.is_finite() && low < high => {
                        range.set(Some((low, high)));
                        Ok(())
                    }
                    _ => Err(
                        "Scale limits must be finite numbers with minimum below maximum.".into(),
                    ),
                }
            };
            show_error(&error, result);
            drawing.queue_draw();
        });
    }
    {
        let drawing = drawing.downgrade();
        mode.connect_selected_notify(move |picker| {
            view_help.set_text(match selected_mode(picker) {
                ScanMode::A => "A-scan shows the latest trace against sample delay. Gaps remain blank; the shaded gate selects samples for C-scan metrics.",
                ScanMode::B => "B-scan shows absolute amplitude by trace index and sample delay for the current frame. Blank pixels indicate missing samples.",
                ScanMode::C => "C-scan maps the selected gate metric onto the configured raster. A cell stays blank until every sample in its gate is available.",
            });
            if let Some(drawing) = drawing.upgrade() { drawing.queue_draw(); }
        });
    }
    {
        let state = state.clone();
        let mode = mode.clone();
        let range = range.clone();
        drawing.set_draw_func(move |_, context, width, height| {
            let state = state.borrow();
            if let Some(scan) = &state.scan {
                let channel = state.session.channels.get(&scan.config.channel_id);
                let fallback = format!("Channel {}", scan.config.channel_id);
                scan_plot::draw(
                    context,
                    f64::from(width),
                    f64::from(height),
                    selected_mode(&mode),
                    scan,
                    channel.map_or(&fallback, |channel| &channel.name),
                    channel.map_or("", |channel| &channel.unit),
                    range.get(),
                );
            } else {
                context.set_source_rgb(0.043, 0.063, 0.098);
                let _ = context.paint();
                context.select_font_face(
                    "Segoe UI",
                    gtk::cairo::FontSlant::Normal,
                    gtk::cairo::FontWeight::Normal,
                );
                context.set_source_rgb(0.906, 0.933, 0.973);
                context.set_font_size(16.0);
                context.move_to(24.0, 50.0);
                let _ = context.show_text("Choose trace timing, then Apply scan setup.");
            }
        });
    }
    {
        let state = state.clone();
        let mode = mode.clone();
        let range = range.clone();
        let path = export_path.clone();
        let error = error.clone();
        export.connect_clicked(move |_| {
            let result = {
                let state = state.borrow();
                if let Some(scan) = &state.scan {
                    let channel = state.session.channels.get(&scan.config.channel_id);
                    let fallback = format!("Channel {}", scan.config.channel_id);
                    scan_plot::export_png(
                        &path.text(),
                        selected_mode(&mode),
                        scan,
                        channel.map_or(&fallback, |channel| &channel.name),
                        channel.map_or("", |channel| &channel.unit),
                        range.get(),
                    )
                } else {
                    Err("Apply a scan setup before exporting.".into())
                }
            };
            if result.is_ok() {
                state
                    .borrow_mut()
                    .log(format!("Scan image saved: {}", path.text()));
            }
            show_error(&error, result);
        });
    }
    let weak_tab = tab.downgrade();
    let state = state.clone();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let Some(tab) = weak_tab.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !tab.is_mapped() {
            return glib::ControlFlow::Continue;
        }
        let text = {
            let state = state.borrow();
            if let Some(scan) = &state.scan {
                let frame = scan
                    .frame_index
                    .map(|frame| frame.to_string())
                    .unwrap_or_else(|| "waiting".into());
                let ready = scan
                    .traces
                    .keys()
                    .filter(|index| scan.gate_value(**index).is_some())
                    .count();
                let scale = range
                    .get()
                    .map(|(low, high)| format!("scale {low} to {high}"))
                    .unwrap_or_else(|| "automatic scale".into());
                format!("Channel {} · frame {frame} · {} / {} sample slots · {ready} / {} gated cells · {scale}\nIgnored samples: {} before origin · {} off grid · {} in idle intervals · {} from older frames\n{}", scan.config.channel_id, scan.sample_count(), scan.config.samples_per_trace * scan.config.columns * scan.config.rows, scan.config.columns * scan.config.rows, scan.ignored.before_origin, scan.ignored.off_grid, scan.ignored.idle, scan.ignored.older_frame, state.scan_notice)
            } else {
                "No scan setup is active. Set the acquisition timing and apply it before rendering."
                    .into()
            }
        };
        status.set_text(&text);
        drawing.queue_draw();
        glib::ControlFlow::Continue
    });
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_height(false);
    scroll.set_propagate_natural_width(false);
    scroll.set_hexpand(true);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&tab));
    scroll
}
