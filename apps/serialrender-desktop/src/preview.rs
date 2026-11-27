use std::io::Write;

use gtk::prelude::*;

/// Save a rendered application widget without capturing the desktop or other windows.
///
/// Call on the GTK main thread after the widget has been mapped and drawn. Passing
/// the application window includes its GTK title bar and content; passing a child
/// captures only that child's hierarchy. Existing files are never overwritten.
pub fn save_widget(widget: &impl IsA<gtk::Widget>, path: &str) -> Result<(), String> {
    let widget = widget.as_ref();
    if !widget.is_realized() || !widget.is_mapped() {
        return Err("The preview widget must be visible and realized.".into());
    }
    let (width, height) = (widget.width(), widget.height());
    if width <= 0 || height <= 0 {
        return Err("The preview widget has no allocated size.".into());
    }
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot
        .to_node()
        .ok_or("The preview widget has not produced a rendered frame yet.")?;
    let viewport = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);

    // A separate CPU renderer avoids graphics-driver readback stalls on Windows.
    // Realizing without a surface is supported for offscreen texture rendering.
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer
        .realize(None)
        .map_err(|error| format!("Cannot initialize preview renderer: {error}"))?;
    let texture = renderer.render_texture(&node, Some(&viewport));
    renderer.unrealize();
    let png = texture.save_to_png_bytes();

    let mut output = crate::state::create_file(path)
        .map_err(|error| format!("Cannot create preview PNG: {error}"))?;
    output
        .write_all(png.as_ref())
        .and_then(|()| output.flush())
        .map_err(|error| format!("Cannot write preview PNG: {error}"))
}
