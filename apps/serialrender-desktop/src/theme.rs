//! Shared styling and a vector brand mark for the native desktop workspace.
use gtk::{cairo, prelude::*};

pub fn install() {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }
    let provider = gtk::CssProvider::new();
    provider.connect_parsing_error(|_, _, error| {
        eprintln!("SerialRender theme CSS: {error}");
    });
    provider.load_from_string(include_str!("../assets/theme.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn rounded_tile(context: &cairo::Context, inset: f64) {
    let radius = 9.0;
    let low = inset;
    let high = 36.0 - inset;
    context.new_sub_path();
    context.arc(
        high - radius,
        low + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    context.arc(
        high - radius,
        high - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    context.arc(
        low + radius,
        high - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    context.arc(
        low + radius,
        low + radius,
        radius,
        std::f64::consts::PI,
        std::f64::consts::PI * 1.5,
    );
    context.close_path();
}

/// A resolution-independent signal glyph; no runtime asset lookup is required.
pub fn brand_mark() -> gtk::DrawingArea {
    let mark = gtk::DrawingArea::new();
    mark.set_content_width(36);
    mark.set_content_height(36);
    mark.set_valign(gtk::Align::Center);
    mark.set_tooltip_text(Some("SerialRender signal workspace"));
    mark.set_draw_func(|_, context, width, height| {
        let _ = context.save();
        let scale = f64::from(width.min(height)) / 36.0;
        context.translate(
            (f64::from(width) - 36.0 * scale) / 2.0,
            (f64::from(height) - 36.0 * scale) / 2.0,
        );
        context.scale(scale, scale);
        rounded_tile(context, 0.5);
        let gradient = cairo::LinearGradient::new(0.0, 0.0, 36.0, 36.0);
        gradient.add_color_stop_rgb(0.0, 0.16, 0.34, 0.37);
        gradient.add_color_stop_rgb(1.0, 0.09, 0.18, 0.27);
        let _ = context.set_source(&gradient);
        let _ = context.fill_preserve();
        context.set_source_rgba(0.38, 0.90, 0.80, 0.35);
        context.set_line_width(1.0);
        let _ = context.stroke();
        context.set_line_cap(cairo::LineCap::Round);
        context.set_line_join(cairo::LineJoin::Round);
        context.set_source_rgb(0.40, 0.96, 0.85);
        context.set_line_width(2.2);
        context.move_to(6.5, 19.5);
        context.line_to(11.5, 19.5);
        context.line_to(15.0, 10.5);
        context.line_to(20.0, 26.0);
        context.line_to(24.0, 15.0);
        context.line_to(29.5, 15.0);
        let _ = context.stroke();
        let _ = context.restore();
    });
    mark
}
