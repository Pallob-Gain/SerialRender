use crate::{
    logging::LogFormat,
    plot,
    state::{PointerTool, State, COLORS},
    Args,
};
use gtk::{glib, prelude::*};
use serialrender_core::{replay_events, ChannelDefinition, ChannelSource, Session};
use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::BufReader,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Shared = Rc<RefCell<State>>;

fn row() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, 8)
}
fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 9)
}
fn label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}
fn section_title(text: &str) -> gtk::Label {
    let title = label(text);
    title.add_css_class("section-title");
    title
}
fn metric(title: &str) -> (gtk::Box, gtk::Label) {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 5);
    card.add_css_class("metric-card");
    card.set_hexpand(true);
    let heading = label(title);
    heading.set_wrap(false);
    heading.add_css_class("metric-label");
    let value = label("—");
    value.set_wrap(false);
    value.add_css_class("metric-value");
    card.append(&heading);
    card.append(&value);
    (card, value)
}
fn entry(text: &str, placeholder: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_text(text);
    entry.set_placeholder_text(Some(placeholder));
    entry.set_hexpand(true);
    entry
}
fn button(text: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.set_tooltip_text(Some(tooltip));
    button
}
fn on_click(button: &gtk::Button, state: &Shared, action: impl Fn(&mut State) + 'static) {
    let state = state.clone();
    button.connect_clicked(move |_| action(&mut state.borrow_mut()));
}
fn margins(widget: &impl IsA<gtk::Widget>, size: i32) {
    widget.set_margin_start(size);
    widget.set_margin_end(size);
    widget.set_margin_top(size);
    widget.set_margin_bottom(size);
}

fn serial_config(
    port: &str,
    baud: &gtk::SpinButton,
    parity: &gtk::DropDown,
    stop_bits: &gtk::DropDown,
    flow: &gtk::DropDown,
) -> serialrender_transport::Config {
    baud.update();
    let mut config = serialrender_transport::Config::new(port, baud.value() as u32);
    config.parity = match parity.selected() {
        1 => serialrender_transport::Parity::Odd,
        2 => serialrender_transport::Parity::Even,
        _ => serialrender_transport::Parity::None,
    };
    config.stop_bits = if stop_bits.selected() == 1 {
        serialrender_transport::StopBits::Two
    } else {
        serialrender_transport::StopBits::One
    };
    config.flow_control = if flow.selected() == 1 {
        serialrender_transport::FlowControl::Hardware
    } else {
        serialrender_transport::FlowControl::None
    };
    config
}

struct ChannelRow {
    id: u16,
    checkbox: gtk::CheckButton,
    value: gtk::Label,
    meta: gtk::Label,
}

fn binding_label(source: &ChannelSource) -> String {
    match source {
        ChannelSource::Native { channel_id } => format!("Device channel {channel_id}"),
        ChannelSource::Property { property } => format!("Property: {property}"),
    }
}

fn channel_editor(
    parent: &gtk::ApplicationWindow,
    state: &Shared,
    editing: Option<ChannelDefinition>,
) -> gtk::Window {
    let is_edit = editing.is_some();
    let initial = editing.unwrap_or_else(|| {
        let state = state.borrow();
        let property_mode = matches!(
            state
                .channel_profile()
                .channels
                .first()
                .map(|channel| &channel.source),
            Some(ChannelSource::Property { .. })
        ) || (state.channel_profile().channels.is_empty()
            && state.session.clock_kind == serialrender_core::ClockKind::HostArrival);
        let source = if property_mode {
            ChannelSource::Property {
                property: String::new(),
            }
        } else {
            let channel_id = (0..=u16::MAX)
                .find(|id| !state.session.channels.contains_key(id))
                .unwrap_or(0);
            ChannelSource::Native { channel_id }
        };
        ChannelDefinition {
            source,
            name: String::new(),
            unit: String::new(),
            enabled: true,
        }
    });
    let editor = gtk::Window::builder()
        .title(if is_edit {
            "Edit channel"
        } else {
            "Add channel"
        })
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(500)
        .resizable(false)
        .build();
    if let Some(application) = parent.application() {
        editor.set_application(Some(&application));
    }
    let form = column();
    margins(&form, 18);
    form.append(&label("Map incoming data to a channel name and unit. The firmware must send the selected device ID or Packet Device property."));
    form.append(&label("Data source"));
    let source_kind = gtk::DropDown::from_strings(&[
        "Native device channel ID",
        "Packet Device property / array element",
    ]);
    let native_row = row();
    native_row.append(&label("Channel ID"));
    let native_id = gtk::SpinButton::with_range(0.0, f64::from(u16::MAX), 1.0);
    native_id.set_widget_name("channel-source-id");
    native_id.set_digits(0);
    native_row.append(&native_id);
    let property_row = column();
    property_row.append(&label("Exact property or array element"));
    let property = entry("", "temperature or acceleration[0]");
    property.set_tooltip_text(Some("Use the exact, case-sensitive Packet Device property name. Array elements use property[index]."));
    property_row.append(&property);
    match &initial.source {
        ChannelSource::Native { channel_id } => {
            source_kind.set_selected(0);
            native_id.set_value(f64::from(*channel_id));
        }
        ChannelSource::Property { property: name } => {
            source_kind.set_selected(1);
            property.set_text(name);
        }
    }
    native_row.set_visible(source_kind.selected() == 0);
    property_row.set_visible(source_kind.selected() == 1);
    source_kind.set_sensitive(!is_edit);
    native_id.set_sensitive(!is_edit);
    property.set_sensitive(!is_edit);
    {
        let native_row = native_row.clone();
        let property_row = property_row.clone();
        source_kind.connect_selected_notify(move |picker| {
            native_row.set_visible(picker.selected() == 0);
            property_row.set_visible(picker.selected() == 1);
        });
    }
    form.append(&source_kind);
    form.append(&native_row);
    form.append(&property_row);
    if is_edit {
        form.append(&label("The source mapping stays fixed while editing. Add another channel to use a different source."));
    }
    form.append(&label("Display name"));
    let name = entry(&initial.name, "Voltage");
    name.set_widget_name("channel-display-name");
    form.append(&name);
    form.append(&label("Unit (optional)"));
    let unit = entry(&initial.unit, "V");
    unit.set_widget_name("channel-unit");
    form.append(&unit);
    let enabled = gtk::CheckButton::with_label("Enable this channel");
    enabled.set_active(initial.enabled);
    form.append(&enabled);
    let error = label("");
    error.add_css_class("error");
    error.set_visible(false);
    form.append(&error);
    let actions = row();
    let remove = button(
        "Remove setup",
        "Remove this manual definition; automatic discovery may retain or rediscover its source",
    );
    let manual = state
        .borrow()
        .channel_profile()
        .channels
        .iter()
        .any(|channel| channel.source == initial.source);
    remove.set_visible(is_edit && manual);
    actions.append(&remove);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    actions.append(&spacer);
    let cancel = button("Cancel", "Leave the channel unchanged");
    let save = button("Save channel", "Create or update this source mapping");
    save.set_widget_name("channel-save");
    save.add_css_class("suggested-action");
    actions.append(&cancel);
    actions.append(&save);
    form.append(&actions);
    editor.set_child(Some(&form));
    {
        let weak_editor = editor.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(editor) = weak_editor.upgrade() {
                editor.close();
            }
        });
    }
    {
        let state = state.clone();
        let weak_editor = editor.downgrade();
        let error = error.clone();
        remove.connect_clicked(move |_| {
            let result = state.borrow_mut().remove_manual_channel(&initial.source);
            match result {
                Ok(()) => {
                    if let Some(editor) = weak_editor.upgrade() {
                        editor.close();
                    }
                }
                Err(message) => {
                    error.set_text(&message);
                    error.set_visible(true);
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak_editor = editor.downgrade();
        save.connect_clicked(move |_| {
            native_id.update();
            let source = if source_kind.selected() == 0 {
                ChannelSource::Native {
                    channel_id: native_id.value_as_int() as u16,
                }
            } else {
                ChannelSource::Property {
                    property: property.text().to_string(),
                }
            };
            if !is_edit
                && state
                    .borrow()
                    .channel_profile()
                    .channels
                    .iter()
                    .any(|channel| channel.source == source)
            {
                error.set_text(
                    "This source already has a manual setup. Use its Edit button to change it.",
                );
                error.set_visible(true);
                return;
            }
            let definition = ChannelDefinition {
                source,
                name: name.text().trim().to_owned(),
                unit: unit.text().trim().to_owned(),
                enabled: enabled.is_active(),
            };
            let result = state.borrow_mut().add_or_update_channel(definition);
            match result {
                Ok(()) => {
                    if let Some(editor) = weak_editor.upgrade() {
                        editor.close();
                    }
                }
                Err(message) => {
                    error.set_text(&message);
                    error.set_visible(true);
                }
            }
        });
    }
    editor.present();
    editor
}

fn channel_setup_tab(parent: &gtk::ApplicationWindow, state: &Shared) -> (gtk::Box, gtk::Box) {
    let setup = column();
    margins(&setup, 16);
    setup.set_spacing(14);
    let eyebrow = label("CONFIGURATION");
    eyebrow.add_css_class("eyebrow");
    setup.append(&eyebrow);
    let heading = label("Channels & profiles");
    heading.add_css_class("title");
    setup.append(&heading);
    let intro =
        label("Map your signals, name their units, and reuse the same setup across sessions.");
    intro.add_css_class("helper");
    setup.append(&intro);
    let configuration = row();
    configuration.set_spacing(14);
    let mapping = column();
    mapping.set_hexpand(true);
    mapping.add_css_class("panel");
    let mapping_title = label("Define your signals");
    mapping_title.add_css_class("section-title");
    mapping.append(&mapping_title);
    let mapping_help = label("Create channels before connecting, or rename discovered signals. Disable Auto-discover to accept only configured sources.");
    mapping_help.add_css_class("helper");
    mapping.append(&mapping_help);
    let source_help = label("Each profile uses native device IDs or Packet Device properties. Mappings must match sources implemented by your firmware.");
    source_help.add_css_class("helper");
    mapping.append(&source_help);
    let actions = row();
    let add = button(
        "Add channel",
        "Create a channel mapping without waiting for incoming data",
    );
    add.add_css_class("suggested-action");
    actions.append(&add);
    mapping.append(&actions);
    configuration.append(&mapping);
    {
        let state = state.clone();
        let parent = parent.downgrade();
        add.connect_clicked(move |_| {
            if let Some(parent) = parent.upgrade() {
                channel_editor(&parent, &state, None);
            }
        });
    }
    let profiles = column();
    profiles.set_hexpand(true);
    profiles.add_css_class("panel");
    let profile_title = label("Saved profiles");
    profile_title.add_css_class("section-title");
    profiles.append(&profile_title);
    let path = entry(
        "profiles/channels.json",
        "Path to a channel profile JSON file",
    );
    profiles.append(&path);
    let file_actions = row();
    let save = button(
        "Save profile",
        "Save manual definitions, enabled states, and discovery preference to a new JSON file",
    );
    let load = button(
        "Load profile",
        "Validate and apply an existing channel profile",
    );
    file_actions.append(&save);
    file_actions.append(&load);
    profiles.append(&file_actions);
    let result =
        label("Save creates a new file. Use a different filename to keep profile revisions.");
    result.set_selectable(true);
    result.add_css_class("helper");
    profiles.append(&result);
    configuration.append(&profiles);
    setup.append(&configuration);
    {
        let state = state.clone();
        let path = path.clone();
        let result = result.clone();
        save.connect_clicked(move |_| {
            let path = path.text().to_string();
            let saved = state.borrow_mut().save_channel_profile(&path);
            result.set_text(&match saved {
                Ok(()) => format!("Saved profile: {path}"),
                Err(error) => error,
            });
        });
    }
    {
        let state = state.clone();
        load.connect_clicked(move |_| {
            let path = path.text().to_string();
            let loaded = state.borrow_mut().load_channel_profile(&path);
            result.set_text(&match loaded {
                Ok(()) => format!("Loaded profile: {path}"),
                Err(error) => error,
            });
        });
    }
    let definitions_panel = column();
    definitions_panel.add_css_class("panel");
    definitions_panel.set_vexpand(true);
    let definitions_title = label("Manual definitions");
    definitions_title.add_css_class("section-title");
    definitions_panel.append(&definitions_title);
    let definitions = column();
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_child(Some(&definitions));
    definitions_panel.append(&scroll);
    setup.append(&definitions_panel);
    (setup, definitions)
}

fn refresh_ports(
    ports: &gtk::StringList,
    picker: &gtk::DropDown,
    entry: &gtk::Entry,
    updating: &Cell<bool>,
    state: &Shared,
) {
    match serialrender_transport::ports() {
        Ok(mut found) => {
            found.sort_by(|a, b| a.port_name.cmp(&b.port_name));
            let selected = entry.text().to_string();
            // Keep a manually entered address visible even if enumeration omits it.
            let custom =
                !selected.is_empty() && !found.iter().any(|port| port.port_name == selected);
            updating.set(true);
            ports.splice(
                0,
                ports.n_items(),
                &found
                    .iter()
                    .map(|port| port.port_name.as_str())
                    .collect::<Vec<_>>(),
            );
            if custom {
                ports.append(&selected);
            }
            let index = found.iter().position(|port| port.port_name == selected);
            picker.set_selected(index.map(|index| index as u32).unwrap_or(if custom {
                ports.n_items() - 1
            } else {
                gtk::INVALID_LIST_POSITION
            }));
            if selected.is_empty() {
                if let Some(first) = found.first() {
                    picker.set_selected(0);
                    entry.set_text(&first.port_name);
                }
            }
            updating.set(false);
        }
        Err(error) => state
            .borrow_mut()
            .log(format!("Port discovery failed: {error}")),
    }
}

pub fn build(application: &gtk::Application, args: &Args) {
    if args.smoke_test && args.channel_profile.is_some() && args.port.is_none() {
        eprintln!("A channel-profile smoke test requires --port. Without a port, configured channels intentionally wait for source data.");
        std::process::exit(2);
    }
    let state = Rc::new(RefCell::new(State::new()));
    let profile_ready = if let Some(path) = &args.channel_profile {
        let result = state.borrow_mut().load_channel_profile(path);
        if let Err(error) = result {
            state
                .borrow_mut()
                .log(format!("Channel profile could not be loaded: {error}"));
            false
        } else {
            true
        }
    } else {
        true
    };
    if profile_ready {
        if let Some(port) = &args.port {
            state.borrow_mut().connect(args.serial_config(port));
        } else if args.channel_profile.is_none() {
            state.borrow_mut().demo();
        }
    }

    crate::theme::install();
    let window = gtk::ApplicationWindow::builder()
        .application(application)
        .title("SerialRender")
        .default_width(1360)
        .default_height(900)
        .build();
    let layout = column();
    layout.add_css_class("app-shell");
    margins(&layout, 16);
    let header = row();
    header.set_spacing(12);
    header.append(&crate::theme::brand_mark());
    let brand = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = label("SerialRender");
    title.set_wrap(false);
    title.add_css_class("brand-title");
    brand.append(&title);
    let subtitle = label("SIGNAL WORKSPACE");
    subtitle.set_wrap(false);
    subtitle.add_css_class("brand-subtitle");
    brand.append(&subtitle);
    header.append(&brand);
    let titlebar = gtk::HeaderBar::new();
    titlebar.add_css_class("app-header");
    titlebar.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    titlebar.pack_start(&header);
    let source = label("");
    source.set_wrap(false);
    source.set_ellipsize(gtk::pango::EllipsizeMode::End);
    source.set_max_width_chars(32);
    source.add_css_class("status-chip");
    titlebar.pack_end(&source);
    window.set_titlebar(Some(&titlebar));

    let connect_bar = row();
    connect_bar.add_css_class("toolbar");
    let port_entry = entry(
        args.port.as_deref().unwrap_or(""),
        "Serial port, e.g. COM36",
    );
    port_entry.set_width_chars(12);
    let port_list = gtk::StringList::new(&[]);
    let port_picker = gtk::DropDown::new(Some(port_list.clone()), None::<gtk::Expression>);
    port_picker.set_hexpand(false);
    port_picker.set_size_request(140, -1);
    port_picker.set_tooltip_text(Some("Available serial ports"));
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Refresh available serial ports"));
    let baud = gtk::SpinButton::with_range(1.0, f64::from(u32::MAX), 1.0);
    baud.set_value(f64::from(args.baud));
    baud.set_digits(0);
    baud.set_numeric(true);
    baud.set_width_chars(10);
    baud.set_tooltip_text(Some("Type the baud rate used by the firmware, for example 9600, 115200, 921600, or 2000000. The serial driver must support it."));
    let parity = gtk::DropDown::from_strings(&["None", "Odd", "Even"]);
    parity.set_selected(match args.parity.as_str() {
        "odd" => 1,
        "even" => 2,
        _ => 0,
    });
    let stop_bits = gtk::DropDown::from_strings(&["1", "2"]);
    stop_bits.set_selected(u32::from(args.stop_bits - 1));
    let flow = gtk::DropDown::from_strings(&["None", "RTS / CTS"]);
    flow.set_selected(u32::from(args.flow_control == "hardware"));
    flow.set_tooltip_text(Some("RTS / CTS needs matching firmware configuration and connected handshake lines. Software XON/XOFF is incompatible with Packet Device binary frames."));
    let connect = button(
        "Connect",
        "Connect using the selected serial settings and channel setup",
    );
    connect.add_css_class("suggested-action");
    let disconnect = button(
        "Disconnect",
        "Close the port and retain the received history",
    );
    let demo = button("Demo", "Generate three signals without hardware");
    let compression = gtk::CheckButton::with_label("Auto compression");
    compression.set_active(true);
    compression.set_tooltip_text(Some("Negotiate lossless compression when it saves at least 5% and 8 payload bytes; noisy data stays raw. Uncheck to compare raw transfer."));
    {
        let state = state.clone();
        compression
            .connect_toggled(move |button| state.borrow_mut().set_compression(button.is_active()));
    }
    let port_label = label("DEVICE");
    port_label.set_wrap(false);
    port_label.add_css_class("eyebrow");
    connect_bar.append(&port_label);
    let custom_port = label("");
    custom_port.set_wrap(false);
    custom_port.set_ellipsize(gtk::pango::EllipsizeMode::End);
    custom_port.set_max_width_chars(14);
    custom_port.set_visible(false);
    for widget in [
        port_picker.upcast_ref::<gtk::Widget>(),
        custom_port.upcast_ref(),
        refresh.upcast_ref(),
        connect.upcast_ref(),
        disconnect.upcast_ref(),
    ] {
        connect_bar.append(widget);
    }
    let serial_settings = column();
    margins(&serial_settings, 12);
    serial_settings.set_width_request(320);
    serial_settings.append(&section_title("Connection settings"));
    serial_settings.append(&label("Port address"));
    serial_settings.append(&port_entry);
    serial_settings.append(&label("Baud"));
    serial_settings.append(&baud);
    let data_bits = label("8 data bits");
    data_bits.set_tooltip_text(Some(
        "Packet Device transports binary bytes and requires 8 data bits.",
    ));
    serial_settings.append(&data_bits);
    serial_settings.append(&label("Parity"));
    serial_settings.append(&parity);
    serial_settings.append(&label("Stop bits"));
    serial_settings.append(&stop_bits);
    serial_settings.append(&label("Flow control"));
    serial_settings.append(&flow);
    serial_settings.append(&compression);
    serial_settings.append(&demo);
    let serial_hint = label("Applied on Connect; match the firmware.");
    serial_hint.add_css_class("muted");
    serial_settings.append(&serial_hint);
    let serial_popover = gtk::Popover::new();
    serial_popover.set_child(Some(&serial_settings));
    let settings_button = gtk::MenuButton::builder()
        .label("Settings")
        .popover(&serial_popover)
        .build();
    settings_button.set_tooltip_text(Some(
        "Port address, baud rate, framing, compression and demo signals",
    ));
    connect_bar.append(&settings_button);
    let connection_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    connection_spacer.set_hexpand(true);
    connect_bar.append(&connection_spacer);
    let acquisition_chip = label("LIVE");
    acquisition_chip.set_wrap(false);
    acquisition_chip.add_css_class("status-chip");
    connect_bar.append(&acquisition_chip);
    let recording_chip = label("● REC");
    recording_chip.set_wrap(false);
    recording_chip.add_css_class("recording-chip");
    recording_chip.add_css_class("status-chip");
    recording_chip.set_visible(false);
    connect_bar.append(&recording_chip);
    layout.append(&connect_bar);
    let updating_ports = Rc::new(Cell::new(false));
    {
        let ports = port_list.clone();
        let picker = port_picker.clone();
        let entry = port_entry.clone();
        let updating = updating_ports.clone();
        let state = state.clone();
        refresh.connect_clicked(move |_| refresh_ports(&ports, &picker, &entry, &updating, &state));
    }
    {
        let entry = port_entry.clone();
        let updating = updating_ports.clone();
        let custom_port = custom_port.clone();
        port_picker.connect_selected_notify(move |picker| {
            custom_port.set_visible(
                picker.selected() == gtk::INVALID_LIST_POSITION && !entry.text().is_empty(),
            );
            if updating.get() {
                return;
            }
            if let Some(item) = picker.selected_item().and_downcast::<gtk::StringObject>() {
                entry.set_text(&item.string());
            }
        });
    }
    refresh_ports(
        &port_list,
        &port_picker,
        &port_entry,
        &updating_ports,
        &state,
    );
    {
        let ports = port_list.clone();
        let picker = port_picker.clone();
        let updating = updating_ports.clone();
        port_entry.connect_changed(move |entry| {
            if updating.get() {
                return;
            }
            updating.set(true);
            let text = entry.text();
            let selected = (0..ports.n_items())
                .find(|index| ports.string(*index).as_deref() == Some(text.as_str()));
            custom_port.set_text(&text);
            custom_port.set_tooltip_text(Some(&format!("Manual port address: {text}")));
            custom_port.set_visible(selected.is_none() && !text.is_empty());
            picker.set_selected(selected.unwrap_or(gtk::INVALID_LIST_POSITION));
            updating.set(false);
        });
    }
    {
        let entry = port_entry.clone();
        let baud = baud.clone();
        let parity = parity.clone();
        let stop_bits = stop_bits.clone();
        let flow = flow.clone();
        let state = state.clone();
        connect.connect_clicked(move |_| {
            let config = serial_config(&entry.text(), &baud, &parity, &stop_bits, &flow);
            state.borrow_mut().connect(config);
        });
    }
    on_click(&disconnect, &state, |state| {
        state.shutdown();
        state.source = "Disconnected / retained history".into();
        state.log("Disconnected. Retained samples are available for inspection.");
    });
    on_click(&demo, &state, State::demo);

    let toolbar = row();
    toolbar.add_css_class("toolbar");
    let start = button(
        "Resume",
        "Keep new samples again; the device continues sending throughout a pause",
    );
    let pause = button(
        "Pause",
        "Discard incoming sample values locally while keeping the device and command connection active",
    );
    let follow = gtk::ToggleButton::with_label("Live follow");
    follow.set_active(true);
    follow.set_tooltip_text(Some(
        "Disable to freeze the time window while acquisition and recording continue",
    ));
    let fit = button("Fit", "Fit all currently retained samples");
    let zoom_in = button("+", "Zoom in around the middle of the view");
    let zoom_out = button("−", "Zoom out around the middle of the view");
    let clear = button(
        "Clear history",
        "Discard retained samples; current recording continues",
    );
    let arrangement = gtk::DropDown::from_strings(&["Separate plots", "Shared plot"]);
    arrangement.set_selected(u32::from(!state.borrow().stacked));
    arrangement.set_widget_name("plot-layout");
    arrangement.set_tooltip_text(Some("Separate plots give each channel its own automatic Y scale. Shared plot draws all enabled channels together on one Y axis. Both use the same time window."));
    let pointer = gtk::DropDown::from_strings(&["Pan", "Cursor A", "Cursor B"]);
    connect_bar.append(&start);
    connect_bar.append(&pause);
    for widget in [
        follow.upcast_ref::<gtk::Widget>(),
        fit.upcast_ref(),
        zoom_in.upcast_ref(),
        zoom_out.upcast_ref(),
        pointer.upcast_ref(),
    ] {
        toolbar.append(widget);
    }
    on_click(&start, &state, |state| state.set_running(true));
    on_click(&pause, &state, |state| state.set_running(false));
    on_click(&fit, &state, State::fit);
    on_click(&zoom_in, &state, |state| state.zoom(0.5, 0.5));
    on_click(&zoom_out, &state, |state| state.zoom(2.0, 0.5));
    on_click(&clear, &state, |state| {
        state.session.clear_history();
        state.cursors = [None, None];
        state.log("Retained history cleared.");
    });
    {
        let state = state.clone();
        follow.connect_toggled(move |button| {
            let mut state = state.borrow_mut();
            if button.is_active() {
                state.follow = true;
            } else {
                state.freeze();
            }
        });
    }
    {
        let state = state.clone();
        pointer.connect_selected_notify(move |dropdown| {
            state.borrow_mut().pointer_tool = match dropdown.selected() {
                1 => PointerTool::CursorA,
                2 => PointerTool::CursorB,
                _ => PointerTool::Pan,
            }
        });
    }

    let body = gtk::Paned::new(gtk::Orientation::Horizontal);
    body.set_vexpand(true);
    body.set_position(250);
    let sidebar = column();
    sidebar.add_css_class("channels");
    sidebar.set_width_request(230);
    let channels_title = label("CHANNELS");
    channels_title.add_css_class("eyebrow");
    let channel_heading = row();
    channels_title.set_hexpand(true);
    channel_heading.append(&channels_title);
    let add_channel = button(
        "Add",
        "Create a channel by device ID or Packet Device property",
    );
    channel_heading.append(&add_channel);
    sidebar.append(&channel_heading);
    {
        let state = state.clone();
        let parent = window.downgrade();
        add_channel.connect_clicked(move |_| {
            if let Some(parent) = parent.upgrade() {
                channel_editor(&parent, &state, None);
            }
        });
    }
    let channel_buttons = row();
    channel_buttons.set_homogeneous(true);
    let all = button(
        "All",
        "Enable every channel; ask SerialRender firmware to send all channels",
    );
    let none = button(
        "None",
        "Disable every channel; ask SerialRender firmware to stop those channel transmissions",
    );
    channel_buttons.append(&all);
    channel_buttons.append(&none);
    sidebar.append(&channel_buttons);
    on_click(&all, &state, |state| state.set_all_channels(true));
    on_click(&none, &state, |state| state.set_all_channels(false));
    let auto_discover = gtk::CheckButton::with_label("Auto-discover channels");
    auto_discover.set_active(state.borrow().channel_profile().auto_discover);
    auto_discover.set_tooltip_text(Some("When disabled, only manually configured sources are acquired. Native firmware is asked to send only enabled configured IDs."));
    let updating_discovery = Rc::new(Cell::new(false));
    {
        let state = state.clone();
        let updating = updating_discovery.clone();
        auto_discover.connect_toggled(move |button| {
            if updating.get() {
                return;
            }
            let mut state = state.borrow_mut();
            if let Err(error) = state.set_auto_discovery(button.is_active()) {
                state.log(error);
            }
        });
    }
    sidebar.append(&auto_discover);
    let channel_box = column();
    let channel_scroll = gtk::ScrolledWindow::new();
    channel_scroll.set_vexpand(true);
    channel_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    channel_scroll.set_child(Some(&channel_box));
    sidebar.append(&channel_scroll);
    let channel_hint = label("Native channel switches also control device transmission.");
    channel_hint.add_css_class("helper");
    channel_hint.set_tooltip_text(Some(
        "Packet Device properties are filtered locally. Save manual definitions in Channels.",
    ));
    sidebar.append(&channel_hint);
    body.set_start_child(Some(&sidebar));
    body.set_resize_start_child(false);
    body.set_shrink_start_child(false);

    let workspace = column();
    workspace.set_margin_start(16);
    workspace.set_hexpand(true);
    let analysis_row = row();
    let analyze_label = label("ANALYZE");
    analyze_label.add_css_class("eyebrow");
    analysis_row.append(&analyze_label);
    let analysis_names = gtk::StringList::new(&[]);
    let analysis_picker = gtk::DropDown::new(Some(analysis_names.clone()), None::<gtk::Expression>);
    analysis_picker.set_hexpand(false);
    analysis_row.append(&analysis_picker);
    let sample_rate = entry("", "Auto: device timestamps");
    sample_rate.set_width_chars(12);
    sample_rate.set_hexpand(false);
    {
        let state = state.clone();
        analysis_picker.connect_selected_notify(move |picker| {
            let mut state = state.borrow_mut();
            state.selected = state
                .session
                .channels
                .keys()
                .nth(picker.selected() as usize)
                .copied();
            state.analyze();
        });
    }
    {
        let state = state.clone();
        sample_rate.connect_changed(move |entry| {
            let mut state = state.borrow_mut();
            state.fs_text = entry.text().into();
            state.analyze();
        });
    }
    let metrics = row();
    metrics.set_homogeneous(true);
    let mut metric_values = Vec::new();
    for name in ["MINIMUM", "MAXIMUM", "MEAN", "RMS", "PEAK TO PEAK"] {
        let (card, value) = metric(name);
        metrics.append(&card);
        metric_values.push(value);
    }
    let cursor = label("");
    cursor.add_css_class("helper");
    let notebook = gtk::Stack::new();
    notebook.set_vexpand(true);
    notebook.set_hhomogeneous(false);
    notebook.set_vhomogeneous(false);
    let navigation = gtk::StackSwitcher::new();
    navigation.set_stack(Some(&notebook));
    navigation.add_css_class("nav-switcher");
    workspace.append(&navigation);
    workspace.append(&analysis_row);
    workspace.append(&metrics);
    workspace.append(&notebook);

    let time_tab = column();
    time_tab.add_css_class("panel");
    let plot_layout = row();
    let plot_title = section_title("Waveforms");
    plot_title.set_hexpand(true);
    plot_layout.append(&plot_title);
    plot_layout.append(&arrangement);
    let layout_help = label(if state.borrow().stacked {
        "One plot per channel, aligned in time. Auto Y scales each channel separately."
    } else {
        "All enabled channels in one plot with a shared Y axis. Use comparable units."
    });
    layout_help.set_hexpand(true);
    layout_help.add_css_class("muted");
    arrangement.set_tooltip_text(Some(&layout_help.text()));
    time_tab.append(&plot_layout);
    {
        let state = state.clone();
        let layout_help = layout_help.clone();
        arrangement.connect_selected_notify(move |dropdown| {
            let separate = dropdown.selected() == 0;
            state.borrow_mut().stacked = separate;
            layout_help.set_text(if separate {
                "One plot per channel, aligned in time. Auto Y scales each channel separately."
            } else {
                "All enabled channels in one plot with a shared Y axis. Use comparable units."
            });
        });
    }
    let y_row = row();
    y_row.add_css_class("toolbar");
    let auto_y = button("Auto Y", "Autoscale each plot from its visible samples");
    let y_min = entry("-1", "Y minimum");
    y_min.set_width_chars(8);
    let y_max = entry("1", "Y maximum");
    y_max.set_width_chars(8);
    let apply_y = button(
        "Set Y range",
        "Apply one fixed Y range to the visible plots",
    );
    let clear_cursors = button("Clear cursors", "Remove cursors A and B");
    for widget in [
        auto_y.upcast_ref::<gtk::Widget>(),
        y_min.upcast_ref(),
        y_max.upcast_ref(),
        apply_y.upcast_ref(),
        clear_cursors.upcast_ref(),
    ] {
        y_row.append(widget);
    }
    let view_options = column();
    margins(&view_options, 10);
    view_options.append(&section_title("Plot settings"));
    view_options.append(&layout_help);
    view_options.append(&label("Vertical range"));
    view_options.append(&y_row);
    view_options.append(&clear);
    let view_popover = gtk::Popover::new();
    view_popover.set_child(Some(&view_options));
    let view_button = gtk::MenuButton::builder()
        .label("Plot settings")
        .popover(&view_popover)
        .build();
    let toolbar_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    toolbar_spacer.set_hexpand(true);
    toolbar.append(&toolbar_spacer);
    toolbar.append(&view_button);
    time_tab.append(&toolbar);
    on_click(&auto_y, &state, |state| state.manual_y = None);
    on_click(&clear_cursors, &state, |state| state.cursors = [None, None]);
    {
        let state = state.clone();
        apply_y.connect_clicked(move |_| {
            let mut state = state.borrow_mut();
            match (y_min.text().parse::<f64>(), y_max.text().parse::<f64>()) {
                (Ok(min), Ok(max)) if min.is_finite() && max.is_finite() && min < max => {
                    state.manual_y = Some((min, max))
                }
                _ => state.log("Y limits must be finite numbers with minimum below maximum."),
            }
        });
    }
    let drawing = gtk::DrawingArea::new();
    drawing.set_hexpand(true);
    drawing.set_vexpand(true);
    drawing.set_content_height(500);
    {
        let state = state.clone();
        drawing.set_draw_func(move |_, context, width, height| {
            plot::draw_time(
                context,
                f64::from(width),
                f64::from(height),
                &state.borrow(),
            )
        });
    }
    let plot_scroll = gtk::ScrolledWindow::new();
    plot_scroll.set_vexpand(true);
    plot_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    plot_scroll.set_child(Some(&drawing));
    time_tab.append(&plot_scroll);
    let plot_help = label("SCROLL to zoom   ·   DRAG to pan   ·   CURSORS to measure");
    plot_help.add_css_class("helper");
    time_tab.append(&cursor);
    time_tab.append(&plot_help);
    notebook.add_titled(&time_tab, Some("waveforms"), "Waveforms");
    install_plot_gestures(&drawing, &state);

    let fft_tab = column();
    fft_tab.add_css_class("panel");
    let fft_header = row();
    let fft_title = section_title("Spectrum analysis");
    fft_title.set_hexpand(true);
    fft_header.append(&fft_title);
    fft_header.append(&label("Sample rate · Hz"));
    fft_header.append(&sample_rate);
    fft_tab.append(&fft_header);
    let fft_notice = label("");
    fft_notice.set_selectable(true);
    fft_tab.append(&fft_notice);
    let spectrum = gtk::DrawingArea::new();
    spectrum.set_hexpand(true);
    spectrum.set_vexpand(true);
    spectrum.set_content_height(240);
    {
        let state = state.clone();
        spectrum.set_draw_func(move |_, context, width, height| {
            plot::draw_spectrum(
                context,
                f64::from(width),
                f64::from(height),
                &state.borrow(),
            )
        });
    }
    fft_tab.append(&spectrum);
    let fft_help =
        label("Selected channel · visible time window · Nyquist limit = sample rate / 2");
    fft_help.add_css_class("helper");
    fft_help.set_tooltip_text(Some(
        "Peak frequency is an estimate. PC arrival timing requires a known device sample rate.",
    ));
    fft_tab.append(&fft_help);
    notebook.add_titled(&fft_tab, Some("spectrum"), "Spectrum");
    let scans = crate::scan_ui::build(&window, &state);
    notebook.add_titled(&scans, Some("scans"), "A / B / C scans");
    let (channel_setup, definitions_box) = channel_setup_tab(&window, &state);
    notebook.add_titled(&channel_setup, Some("channels"), "Channels");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let (files, logging_controls) = files_tab(&window, &state, stamp);
    let smoke_logging_controls = logging_controls.clone();
    notebook.add_titled(&files, Some("logging"), "Data logging");
    let (console, console_buffer) = console_tab(&window, &state, stamp);
    notebook.add_titled(&console, Some("commands"), "Commands");
    {
        let metrics = metrics.clone();
        let analysis_row = analysis_row.clone();
        notebook.connect_visible_child_name_notify(move |stack| {
            let analyze = matches!(
                stack.visible_child_name().as_deref(),
                Some("waveforms" | "spectrum")
            );
            metrics.set_visible(analyze);
            analysis_row.set_visible(analyze);
        });
    }
    body.set_end_child(Some(&workspace));
    layout.append(&body);
    let status = label("");
    status.add_css_class("status");
    status.add_css_class("muted");
    status.set_selectable(true);
    status.set_wrap(false);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_hexpand(true);
    let status_bar = row();
    status_bar.add_css_class("status-bar");
    status_bar.append(&status);
    let diagnostics = label("");
    diagnostics.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    diagnostics.set_selectable(true);
    diagnostics.set_max_width_chars(75);
    margins(&diagnostics, 14);
    let diagnostic_popover = gtk::Popover::new();
    diagnostic_popover.set_child(Some(&diagnostics));
    let diagnostic_button = gtk::MenuButton::builder()
        .label("Diagnostics")
        .popover(&diagnostic_popover)
        .build();
    status_bar.append(&diagnostic_button);
    layout.append(&status_bar);
    window.set_child(Some(&layout));
    let close_state = state.clone();
    window.connect_close_request(move |_| {
        close_state.borrow_mut().shutdown();
        glib::Propagation::Proceed
    });

    let channel_widgets: Rc<RefCell<Vec<ChannelRow>>> = Rc::new(RefCell::new(Vec::new()));
    let mut channel_signature = Vec::new();
    let mut profile_signature = None;
    let mut last_labels = Instant::now() - Duration::from_secs(1);
    let mut last_traffic = serialrender_transport::TrafficSnapshot::default();
    let weak_window = window.downgrade();
    let timer_state = state.clone();
    let serial_inputs: Vec<gtk::Widget> = vec![
        port_entry.clone().upcast(),
        port_picker.clone().upcast(),
        refresh.clone().upcast(),
        baud.clone().upcast(),
        parity.clone().upcast(),
        stop_bits.clone().upcast(),
        flow.clone().upcast(),
        connect.clone().upcast(),
    ];
    for input in &serial_inputs {
        input.set_sensitive(state.borrow().connection.is_none());
    }
    disconnect.set_sensitive(state.borrow().connection.is_some());
    let timer_disconnect = disconnect.clone();
    glib::timeout_add_local(Duration::from_millis(16), move || {
        if weak_window.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        timer_state.borrow_mut().tick();
        if last_labels.elapsed() >= Duration::from_millis(200) {
            let state = timer_state.borrow();
            let connected = state.connection.is_some();
            logging_controls.update(&state);
            for input in &serial_inputs {
                input.set_sensitive(!connected);
            }
            timer_disconnect.set_sensitive(connected);
            serial_hint.set_text(if connected {
                "Disconnect to change serial settings."
            } else {
                "Applied on Connect; match the firmware."
            });
            let signature: Vec<_> = state
                .session
                .channels
                .iter()
                .map(|(id, channel)| (*id, channel.name.clone(), channel.unit.clone()))
                .collect();
            let selected = state.selected;
            let selected_index = state
                .session
                .channels
                .keys()
                .position(|id| Some(*id) == selected);
            let source_text = if state.demo {
                "● Demo signals".into()
            } else if connected {
                format!("● {}", state.source)
            } else {
                "○ Offline · inspection".into()
            };
            source.set_tooltip_text(Some(&format!(
                "{} · {}",
                state.source, state.session.clock_kind
            )));
            for class in ["live-chip", "demo-chip"] {
                source.remove_css_class(class);
            }
            source.add_css_class(if state.demo { "demo-chip" } else { "live-chip" });
            acquisition_chip.set_text(if !connected && !state.demo {
                "INSPECTION"
            } else if state.running {
                "● LIVE"
            } else {
                "Ⅱ PAUSED"
            });
            acquisition_chip.remove_css_class("live-chip");
            acquisition_chip.remove_css_class("paused-chip");
            acquisition_chip.add_css_class(if state.running {
                "live-chip"
            } else {
                "paused-chip"
            });
            acquisition_chip.set_tooltip_text(Some(
                "Pausing discards incoming values locally; the device keeps sending.",
            ));
            recording_chip.set_visible(state.is_logging());
            recording_chip.set_tooltip_text(state.recording_path.as_deref());
            let restore_focus = if state.running {
                start.has_focus()
            } else {
                pause.has_focus()
            };
            start.set_visible(!state.running);
            start.set_sensitive(connected || state.demo);
            pause.set_visible(state.running);
            if restore_focus {
                if state.running {
                    pause.grab_focus();
                } else {
                    start.grab_focus();
                }
            }
            for (index, metric) in metric_values.iter().enumerate() {
                let value = state.statistics.as_ref().map(|stats| {
                    [
                        stats.min,
                        stats.max,
                        stats.mean,
                        stats.rms,
                        stats.peak_to_peak,
                    ][index]
                });
                metric.set_text(
                    &value
                        .map(|value| {
                            if value != 0.0 && !(0.001..100_000.0).contains(&value.abs()) {
                                format!("{value:.3e}")
                            } else {
                                format!("{value:.4}")
                            }
                        })
                        .unwrap_or_else(|| "—".into()),
                );
                metric.set_tooltip_text(Some(
                    &state
                        .statistics
                        .as_ref()
                        .map(|stats| format!("{} visible samples · selected channel", stats.count))
                        .unwrap_or_else(|| "Waiting for visible samples".into()),
                ));
            }
            let cursor_text = state.cursor_readout();
            let fft_text = state.analysis_notice.clone();
            let fs_text = state.fs_text.clone();
            let compression_auto = state.compression_auto;
            let profile = state.channel_profile().clone();
            let traffic = state
                .connection
                .as_ref()
                .map(|connection| connection.traffic())
                .unwrap_or_default();
            let seconds = last_labels.elapsed().as_secs_f64().max(0.001);
            let link_text = if state.connection.is_some() {
                let mode = match &state.session.transfer {
                    Some(serialrender_protocol::Message::Transfer {
                        compression_enabled: true,
                        ..
                    }) => "device auto",
                    Some(serialrender_protocol::Message::Transfer {
                        compression_enabled: false,
                        ..
                    }) => "device raw",
                    _ => "compression unconfirmed",
                };
                format!("RX {:.1} kB/s | {:.0} samples/s | {:.1}% sample wire bytes saved | {} compressed / {} packets | {mode}",
                    traffic.bytes_received.saturating_sub(last_traffic.bytes_received) as f64 / seconds / 1000.0,
                    traffic.samples_received.saturating_sub(last_traffic.samples_received) as f64 / seconds,
                    traffic.saved_percent(), traffic.compressed_packets, traffic.sample_packets)
            } else {
                String::new()
            };
            last_traffic = traffic;
            let gap_text = if state.session.clock_kind == serialrender_core::ClockKind::HostArrival
            {
                "gap detection unavailable".to_string()
            } else {
                format!("{} missing batches", state.session.gaps)
            };
            let status_text = format!(
                "{} · {} channels · {} kept samples · {} dropped · {} · {} reordered batches · {}\n{}\n{}",
                if state.connection.is_none() && !state.demo { "INSPECTION" } else if state.running { "ACQUIRING" } else { "PAUSED / incoming values discarded" },
                state.session.channels.len(),
                state.session.received_samples,
                state.session.dropped_samples + state.generic_dropped_samples,
                gap_text,
                state.session.reordered_batches,
                state
                    .recording_path
                    .as_ref()
                    .map(|path| format!("RECORDING {path}"))
                    .unwrap_or_else(|| "not recording".into()),
                link_text,
                state.notice
            );
            let logs = state.logs.iter().cloned().collect::<Vec<_>>().join("\n");
            let compact_status = format!(
                "{}   ·   {} channels   ·   {} samples   ·   {}",
                state.session.clock_kind,
                state.session.channels.len(),
                state.session.received_samples,
                state.notice
            );
            let is_follow = state.follow;
            let visible = state
                .visibility
                .values()
                .filter(|visible| **visible)
                .count();
            let content_height = if state.stacked {
                (visible as i32 * 105).max(300)
            } else {
                160
            };
            drop(state);
            if auto_discover.is_active() != profile.auto_discover {
                updating_discovery.set(true);
                auto_discover.set_active(profile.auto_discover);
                updating_discovery.set(false);
            }
            if profile_signature.as_ref() != Some(&profile) {
                while let Some(child) = definitions_box.first_child() {
                    definitions_box.remove(&child);
                }
                if profile.channels.is_empty() {
                    definitions_box.append(&label("No manual definitions yet. Add a channel or edit a discovered channel to keep its setup."));
                }
                for definition in &profile.channels {
                    let line = row();
                    let text = label(&format!(
                        "{} [{}]\n{} · {}",
                        definition.name,
                        definition.unit,
                        binding_label(&definition.source),
                        if definition.enabled {
                            "Enabled"
                        } else {
                            "Disabled"
                        }
                    ));
                    text.set_hexpand(true);
                    line.append(&text);
                    let edit = button("Edit", "Edit this saved manual channel definition");
                    line.append(&edit);
                    definitions_box.append(&line);
                    let state = timer_state.clone();
                    let parent = weak_window.clone();
                    let definition = definition.clone();
                    edit.connect_clicked(move |_| {
                        if let Some(parent) = parent.upgrade() {
                            channel_editor(&parent, &state, Some(definition.clone()));
                        }
                    });
                }
                profile_signature = Some(profile);
            }
            if channel_signature != signature {
                while let Some(child) = channel_box.first_child() {
                    channel_box.remove(&child);
                }
                channel_widgets.borrow_mut().clear();
                for (id, name, unit) in &signature {
                    let id = *id;
                    let box_ = column();
                    box_.add_css_class("channel-card");
                    box_.set_spacing(6);
                    let checkbox = gtk::CheckButton::with_label(name);
                    checkbox.set_tooltip_text(Some(name));
                    if let Some(text) = checkbox.child().and_downcast::<gtk::Label>() {
                        text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        text.set_max_width_chars(18);
                    }
                    checkbox.set_active(
                        timer_state
                            .borrow()
                            .visibility
                            .get(&id)
                            .copied()
                            .unwrap_or(true),
                    );
                    let color = COLORS[usize::from(id) % COLORS.len()];
                    let dot = label("");
                    dot.set_markup(&format!(
                        "<span foreground=\"#{:02x}{:02x}{:02x}\">●</span>",
                        (color.0 * 255.0) as u8,
                        (color.1 * 255.0) as u8,
                        (color.2 * 255.0) as u8
                    ));
                    let line = row();
                    line.append(&dot);
                    checkbox.set_hexpand(true);
                    line.append(&checkbox);
                    let edit = gtk::Button::from_icon_name("document-edit-symbolic");
                    edit.add_css_class("flat");
                    edit.set_tooltip_text(Some("Edit channel name, unit and source"));
                    line.append(&edit);
                    {
                        let shared = timer_state.clone();
                        let parent = weak_window.clone();
                        edit.connect_clicked(move |_| {
                            let definition = shared.borrow().editable_definition(id);
                            if let (Some(parent), Some(definition)) = (parent.upgrade(), definition)
                            {
                                channel_editor(&parent, &shared, Some(definition));
                            }
                        });
                    }
                    box_.append(&line);
                    let value = label(unit);
                    value.add_css_class("channel-value");
                    value.set_wrap(false);
                    value.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    value.set_max_width_chars(22);
                    box_.append(&value);
                    let meta = label("");
                    meta.add_css_class("channel-meta");
                    meta.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                    meta.set_max_width_chars(30);
                    box_.append(&meta);
                    channel_box.append(&box_);
                    let shared = timer_state.clone();
                    checkbox.connect_toggled(move |button| {
                        shared
                            .borrow_mut()
                            .set_channel_enabled(id, button.is_active());
                    });
                    channel_widgets.borrow_mut().push(ChannelRow {
                        id,
                        checkbox,
                        value,
                        meta,
                    });
                }
                analysis_names.splice(
                    0,
                    analysis_names.n_items(),
                    &signature
                        .iter()
                        .map(|(_, name, _)| name.as_str())
                        .collect::<Vec<_>>(),
                );
                if let Some(index) = selected_index {
                    analysis_picker.set_selected(index as u32);
                }
                channel_signature = signature;
            }
            for row in channel_widgets.borrow().iter() {
                let (enabled, text) = {
                    let state = timer_state.borrow();
                    let text = state
                        .session
                        .channels
                        .get(&row.id)
                        .map(|channel| {
                            let value = channel
                                .samples
                                .back()
                                .map(|sample| {
                                    let value = sample.value;
                                    if value != 0.0 && !(0.0001..1_000_000.0).contains(&value.abs())
                                    {
                                        format!("{value:.5e} {}", channel.unit)
                                    } else {
                                        format!("{value:.6} {}", channel.unit)
                                    }
                                })
                                .unwrap_or_else(|| "Waiting for source data".into());
                            let desired = state.visibility.get(&row.id).copied().unwrap_or(true);
                            let device = if state.demo {
                                "Demo".into()
                            } else if state.connection.is_none() {
                                "Retained history".into()
                            } else if state.session.clock_kind
                                == serialrender_core::ClockKind::HostArrival
                            {
                                "Local control only".into()
                            } else {
                                match channel.enabled {
                                    Some(actual) if actual == desired => format!(
                                        "Device: {}",
                                        if actual { "enabled" } else { "disabled" }
                                    ),
                                    Some(actual) => format!(
                                        "Device: {} / request pending",
                                        if actual { "enabled" } else { "disabled" }
                                    ),
                                    None => "Device: awaiting acknowledgement".into(),
                                }
                            };
                            let binding = binding_label(&channel.source);
                            let origin = if state.session.manual_definition(row.id).is_some() {
                                "Manual"
                            } else {
                                "Discovered"
                            };
                            format!("{value}\n{origin} · {binding}\n{device}")
                        })
                        .unwrap_or_default();
                    (state.visibility.get(&row.id).copied().unwrap_or(true), text)
                };
                if row.checkbox.is_active() != enabled {
                    row.checkbox.set_active(enabled);
                }
                let (value, details) = text.split_once('\n').unwrap_or((&text, ""));
                row.value.set_text(value);
                row.value.set_tooltip_text(Some(value));
                row.meta.set_text(details);
                row.value.set_opacity(if enabled { 1.0 } else { 0.45 });
            }
            source.set_text(&source_text);
            if compression.is_active() != compression_auto {
                compression.set_active(compression_auto);
            }
            if sample_rate.text().as_str() != fs_text {
                sample_rate.set_text(&fs_text);
            }
            if let Some(index) = selected_index {
                if analysis_picker.selected() != index as u32 {
                    analysis_picker.set_selected(index as u32);
                }
            }
            cursor.set_text(&cursor_text);
            fft_notice.set_text(&fft_text);
            status.set_text(&compact_status);
            diagnostics.set_text(&status_text);
            status.set_tooltip_text(Some(&status_text));
            if follow.is_active() != is_follow {
                follow.set_active(is_follow);
            }
            drawing.set_content_height(content_height);
            console_buffer.set_text(&logs);
            last_labels = Instant::now();
        }
        drawing.queue_draw();
        spectrum.queue_draw();
        glib::ControlFlow::Continue
    });

    if args.smoke_test {
        let selected = serial_config(&port_entry.text(), &baud, &parity, &stop_bits, &flow);
        let expected = args.serial_config(&port_entry.text());
        assert_eq!(selected.baud_rate, expected.baud_rate);
        assert_eq!(selected.data_bits, expected.data_bits);
        assert_eq!(selected.parity, expected.parity);
        assert_eq!(selected.stop_bits, expected.stop_bits);
        assert_eq!(selected.flow_control, expected.flow_control);
        // Exercise the real form callback without altering the acquisition under test.
        fn find_named(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
            if root.widget_name() == name {
                return Some(root.clone());
            }
            // A collapsed GTK Expander owns its child even when that child is
            // absent from the current widget-child traversal.
            if let Some(expander) = root.downcast_ref::<gtk::Expander>() {
                if let Some(child) = expander.child() {
                    if let Some(found) = find_named(&child, name) {
                        return Some(found);
                    }
                }
            }
            let mut child = root.first_child();
            while let Some(widget) = child {
                if let Some(found) = find_named(&widget, name) {
                    return Some(found);
                }
                child = widget.next_sibling();
            }
            None
        }
        let manual_state = Rc::new(RefCell::new(State::new()));
        let editor = channel_editor(&window, &manual_state, None);
        find_named(editor.upcast_ref(), "channel-display-name")
            .and_downcast::<gtk::Entry>()
            .expect("channel name entry")
            .set_text("Manual voltage");
        find_named(editor.upcast_ref(), "channel-unit")
            .and_downcast::<gtk::Entry>()
            .expect("channel unit entry")
            .set_text("V");
        find_named(editor.upcast_ref(), "channel-source-id")
            .and_downcast::<gtk::SpinButton>()
            .expect("channel ID entry")
            .set_value(17.0);
        find_named(editor.upcast_ref(), "channel-save")
            .and_downcast::<gtk::Button>()
            .expect("channel save button")
            .emit_clicked();
        assert_eq!(
            manual_state.borrow().session.channels[&17].name,
            "Manual voltage"
        );
        assert!(manual_state.borrow().session.channels[&17]
            .samples
            .is_empty());
        assert_eq!(manual_state.borrow().channel_profile().channels.len(), 1);
        let directory = format!(".artifacts/desktop/tools-{stamp}");
        std::fs::create_dir_all(&directory).expect("smoke artifact directory");
        // Configure actual scan controls and preserve deliberately missing data.
        let scan_state = Rc::new(RefCell::new(State::new()));
        for message in [
            serialrender_protocol::Message::Hello {
                session_id: 90,
                name: "Synthetic scan fixture".into(),
            },
            serialrender_protocol::Message::Channel {
                id: 0,
                name: "Synthetic echo".into(),
                unit: "V".into(),
            },
        ] {
            scan_state
                .borrow_mut()
                .accept(serialrender_core::RecordEvent::Device(message));
        }
        let scan_tab = crate::scan_ui::build(&window, &scan_state);
        find_named(scan_tab.upcast_ref(), "scan-settings")
            .and_downcast::<gtk::Expander>()
            .expect("scan settings expander")
            .set_expanded(true);
        let scan_entry = |name: &str| {
            find_named(scan_tab.upcast_ref(), name)
                .and_downcast::<gtk::Entry>()
                .unwrap_or_else(|| panic!("scan entry {name} not found"))
        };
        let scan_spin = |name: &str| {
            find_named(scan_tab.upcast_ref(), name)
                .and_downcast::<gtk::SpinButton>()
                .unwrap_or_else(|| panic!("scan spin control {name} not found"))
        };
        let scan_button = |name: &str| {
            find_named(scan_tab.upcast_ref(), name)
                .and_downcast::<gtk::Button>()
                .unwrap_or_else(|| panic!("scan action {name} not found"))
        };
        scan_entry("scan-origin").set_text("1000");
        scan_entry("scan-period").set_text("128");
        for (name, value) in [
            ("scan-channel", 0.0),
            ("scan-interval", 2.0),
            ("scan-samples", 64.0),
            ("scan-columns", 8.0),
            ("scan-rows", 8.0),
            ("scan-gate-start", 16.0),
            ("scan-gate-end", 48.0),
        ] {
            scan_spin(name).set_value(value);
        }
        scan_button("scan-apply").emit_clicked();
        assert!(
            scan_state.borrow().scan.is_some(),
            "scan form did not apply"
        );
        let mut scan_sequence = 0_u32;
        for trace in 0..64_u64 {
            if trace == 5 {
                continue;
            }
            let x = (trace % 8) as f64;
            let y = (trace / 8) as f64;
            let amplitude = 0.25 + 0.75 * (-((x - 3.5).powi(2) + (y - 3.5).powi(2)) / 8.0).exp();
            let center = 23.0 + 1.6 * x + 0.5 * y;
            let values: Vec<f32> = (0..64)
                .map(|index| {
                    let offset = f64::from(index) - center;
                    (amplitude * (-(offset / 6.0).powi(2)).exp() * (offset * 0.8).cos()) as f32
                })
                .collect();
            let spans = if trace == 10 {
                vec![(0, 28), (29, 64)]
            } else {
                vec![(0, 64)]
            };
            for (begin, end) in spans {
                scan_state
                    .borrow_mut()
                    .accept(serialrender_core::RecordEvent::Device(
                        serialrender_protocol::Message::Samples {
                            channel_id: 0,
                            sequence: scan_sequence,
                            start_us: 1000 + trace * 128 + begin as u64 * 2,
                            interval_us: 2,
                            values: values[begin..end].to_vec(),
                        },
                    ));
                scan_sequence += 1;
            }
        }
        {
            let state = scan_state.borrow();
            let scan = state.scan.as_ref().expect("configured scan");
            assert_eq!(scan.sample_count(), 63 * 64 - 1);
            assert_eq!(scan.frame_index, Some(0));
            assert_eq!(
                scan.gate_value(5),
                None,
                "absent trace became a zero-filled cell"
            );
            assert_eq!(
                scan.gate_value(10),
                None,
                "incomplete gate became a valid cell"
            );
            assert!(scan.gate_value(11).is_some());
        }
        let scan_mode = find_named(scan_tab.upcast_ref(), "scan-mode")
            .and_downcast::<gtk::DropDown>()
            .expect("scan view picker");
        for (index, suffix) in [(0, "a"), (1, "b"), (2, "c")] {
            scan_mode.set_selected(index);
            let path = format!("{directory}/scan-{suffix}.png");
            scan_entry("scan-export-path").set_text(&path);
            scan_button("scan-export").emit_clicked();
            assert!(std::fs::metadata(path).expect("scan PNG export").len() > 1000);
        }
        let scan_config_path = format!("{directory}/scan-setup.json");
        scan_entry("scan-config-path").set_text(&scan_config_path);
        scan_button("scan-save").emit_clicked();
        assert!(
            std::fs::metadata(&scan_config_path)
                .expect("saved scan setup")
                .len()
                > 0
        );
        scan_entry("scan-origin").set_text("777");
        scan_button("scan-load").emit_clicked();
        assert_eq!(scan_entry("scan-origin").text().as_str(), "1000");
        scan_state.borrow_mut().shutdown();
        // Exercise the same format/path/Start/Stop callbacks users operate.
        let csv_state = Rc::new(RefCell::new(State::new()));
        csv_state.borrow_mut().demo();
        let (_csv_tab, csv_controls) = files_tab(&window, &csv_state, stamp);
        csv_controls.format.set_selected(1);
        let csv_log = format!("{directory}/ui-data-log.csv");
        csv_controls.path.set_text(&csv_log);
        assert!(csv_controls.start.is_sensitive());
        csv_controls.start.emit_clicked();
        csv_controls.update(&csv_state.borrow());
        assert!(csv_state.borrow().is_logging());
        assert!(!csv_controls.path.is_sensitive());
        assert!(!csv_controls.start.is_sensitive());
        assert!(csv_controls.stop.is_sensitive());
        csv_state
            .borrow_mut()
            .accept(serialrender_core::RecordEvent::Device(
                serialrender_protocol::Message::Samples {
                    sequence: 0,
                    channel_id: 0,
                    start_us: 123_456,
                    interval_us: 10_000,
                    values: vec![12.5, -3.0],
                },
            ));
        csv_controls.stop.emit_clicked();
        csv_controls.update(&csv_state.borrow());
        assert!(!csv_state.borrow().is_logging());
        assert!(csv_controls.path.is_sensitive());
        assert!(!csv_controls.stop.is_sensitive());
        let logged = std::fs::read_to_string(&csv_log).expect("UI CSV data log");
        assert_eq!(logged.lines().count(), 3);
        assert!(logged.contains("\"Sine 5 Hz\",\"V\",123456,12.5"));
        assert!(logged.contains("\"Sine 5 Hz\",\"V\",133456,-3"));
        csv_state.borrow_mut().shutdown();
        let recording = format!("{directory}/capture.sr.jsonl");
        state.borrow_mut().start_recording(&recording);
        #[derive(Clone, Copy)]
        enum SmokePhase {
            Waiting,
            Paused {
                since: Instant,
                kept: u64,
                dropped: u64,
            },
            Resumed {
                since: Instant,
                kept: u64,
            },
            CsvLogging {
                since: Instant,
                kept: u64,
            },
        }
        let started = Instant::now();
        let mut phase = SmokePhase::Waiting;
        let application = application.clone();
        let demo = args.port.is_none();
        let check_manual_profile = args.channel_profile.is_some();
        let live_csv = format!("{directory}/live-data-log.csv");
        let csv_source = state.clone();
        let preview_window = window.clone();
        let preview_stack = notebook.clone();
        let preview_arrangement = arrangement.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            if let SmokePhase::CsvLogging { since, kept } = phase {
                let mut current = state.borrow_mut();
                current.tick();
                if since.elapsed() < Duration::from_millis(500)
                    || (current.session.received_samples == kept
                        && since.elapsed() < Duration::from_secs(3))
                {
                    return glib::ControlFlow::Continue;
                }
                assert!(
                    current.session.received_samples > kept,
                    "No samples arrived during live CSV logging"
                );
                drop(current);
                smoke_logging_controls.stop.emit_clicked();
                let current = state.borrow_mut();
                assert!(!current.is_logging());
                let logged = std::fs::read_to_string(&live_csv).expect("live CSV data log");
                assert!(logged.starts_with("clock,session_id,channel_id,name,unit,time_us,value\n"));
                assert!(logged.lines().count() > 1, "Live CSV has no sample rows");
                let samples: usize = current
                    .session
                    .channels
                    .values()
                    .map(|channel| channel.samples.len())
                    .sum();
                println!("GTK smoke test passed: {} channels, {samples} buffered samples; serial settings, manual channel form, A/B/C scan controls and exports, CSV logging controls and live input, local pause/drop/resume, recording/replay, CSV, PNG, viewport, cursors{}", current.session.channels.len(), if demo { ", FFT" } else { "" });
                println!("Tool artifacts: {directory}");
                drop(current);
                preview_stack.set_visible_child_name("waveforms");
                preview_arrangement.set_selected(0);
                let pages = [
                    "waveforms",
                    "spectrum",
                    "scans",
                    "channels",
                    "logging",
                    "commands",
                    "shared",
                    "compact",
                ];
                let mut index = 0;
                let mut attempts = 0;
                let window = preview_window.clone();
                let stack = preview_stack.clone();
                let arrangement = preview_arrangement.clone();
                let directory = directory.clone();
                let application = application.clone();
                let state = state.clone();
                glib::timeout_add_local(Duration::from_millis(450), move || {
                    let result = crate::preview::save_widget(
                        &window,
                        &format!("{directory}/ui-{}.png", pages[index]),
                    );
                    if let Err(error) = result {
                        attempts += 1;
                        assert!(attempts < 8, "native UI preview {}: {error}", pages[index]);
                        window.queue_draw();
                        return glib::ControlFlow::Continue;
                    }
                    attempts = 0;
                    index += 1;
                    if index == pages.len() {
                        println!("Native UI previews: {directory}/ui-*.png");
                        state.borrow_mut().shutdown();
                        application.quit();
                        return glib::ControlFlow::Break;
                    }
                    if index >= 6 {
                        stack.set_visible_child_name("waveforms");
                        arrangement.set_selected(1);
                        if index == 7 {
                            window.set_default_size(1100, 760);
                        }
                    } else {
                        stack.set_visible_child_name(pages[index]);
                    }
                    glib::ControlFlow::Continue
                });
                return glib::ControlFlow::Break;
            }
            {
                let mut state = state.borrow_mut();
                // Measure phases from actual callbacks. GTK's first draw can delay
                // several timers together; independent startup deadlines would not
                // guarantee that any acquisition tick runs during the pause.
                state.tick();
                match phase {
                    SmokePhase::Waiting if state.session.received_samples == 0 => {
                        assert!(
                            started.elapsed() < Duration::from_secs(12),
                            "Smoke acquisition did not start: {}",
                            state.notice
                        );
                        return glib::ControlFlow::Continue;
                    }
                    SmokePhase::Waiting => {
                        state.set_running(false);
                        phase = SmokePhase::Paused {
                            since: Instant::now(),
                            kept: state.session.received_samples,
                            dropped: state.session.dropped_samples + state.generic_dropped_samples,
                        };
                        return glib::ControlFlow::Continue;
                    }
                    SmokePhase::Paused { since, .. }
                        if since.elapsed() < Duration::from_millis(500) =>
                    {
                        return glib::ControlFlow::Continue;
                    }
                    SmokePhase::Paused { kept, dropped, .. } => {
                        assert_eq!(
                            state.session.received_samples, kept,
                            "Pause retained incoming values"
                        );
                        assert!(
                            state.session.dropped_samples + state.generic_dropped_samples > dropped,
                            "No ongoing incoming samples were drained during Pause: {}",
                            state.notice
                        );
                        state.set_running(true);
                        phase = SmokePhase::Resumed {
                            since: Instant::now(),
                            kept,
                        };
                        return glib::ControlFlow::Continue;
                    }
                    SmokePhase::Resumed { since, .. }
                        if since.elapsed() < Duration::from_secs(3) =>
                    {
                        return glib::ControlFlow::Continue;
                    }
                    SmokePhase::Resumed { kept, .. } => {
                        assert!(
                            state.session.received_samples > kept,
                            "Acquisition did not retain new samples after Resume: {}",
                            state.notice
                        );
                    }
                    SmokePhase::CsvLogging { .. } => unreachable!("CSV logging is handled above"),
                }
            }
            let mut discovered = State::new();
            discovered.accept(serialrender_core::RecordEvent::Observed {
                time_us: 10,
                values: vec![("env[0]".into(), 1.25), ("env[1]".into(), 1e100)],
            });
            discovered.accept(serialrender_core::RecordEvent::Observed {
                time_us: 20,
                values: vec![("env[0]".into(), 2.5), ("temperature".into(), 23.0)],
            });
            assert_eq!(discovered.session.channels.len(), 3);
            let env_id = discovered
                .session
                .channel_id("env[0]")
                .expect("discovered array channel");
            assert_eq!(discovered.session.channels[&env_id].samples.len(), 2);
            discovered.analyze();
            assert!(discovered.spectrum.is_none());
            assert!(discovered.analysis_notice.contains("PC arrival"));
            let mut state = state.borrow_mut();
            let samples: usize = state
                .session
                .channels
                .values()
                .map(|channel| channel.samples.len())
                .sum();
            assert!(
                samples > 0 && !state.session.channels.is_empty(),
                "smoke acquisition failed: {}",
                state.notice
            );
            if check_manual_profile {
                assert_eq!(state.session.profile(), state.channel_profile());
                for definition in &state.channel_profile().channels {
                    let (id, channel) = state
                        .session
                        .channels
                        .iter()
                        .find(|(_, channel)| channel.source == definition.source)
                        .expect("configured channel source retained during acquisition");
                    assert_eq!(
                        channel.name, definition.name,
                        "device metadata replaced a manual name"
                    );
                    assert_eq!(
                        channel.unit, definition.unit,
                        "device metadata replaced a manual unit"
                    );
                    assert_eq!(state.visibility.get(id), Some(&definition.enabled));
                    if matches!(definition.source, ChannelSource::Native { .. }) {
                        assert_eq!(
                            channel.enabled,
                            Some(definition.enabled),
                            "device did not acknowledge configured enabled state"
                        );
                    }
                }
                if !state.channel_profile().auto_discover {
                    assert!(
                        state.session.channels.values().all(|channel| state
                            .channel_profile()
                            .channels
                            .iter()
                            .any(|definition| definition.source == channel.source)),
                        "manual-only acquisition created an unconfigured channel"
                    );
                }
            }
            state.stop_recording();
            let mut replayed = Session::new(crate::state::HISTORY);
            replay_events(
                BufReader::new(File::open(&recording).expect("recording file")),
                |event| replayed.apply(&event),
            )
            .expect("recording replay");
            assert!(replayed.received_samples > 0);
            if check_manual_profile {
                assert_eq!(replayed.profile(), state.session.profile());
                assert_eq!(replayed.channels.len(), state.session.channels.len());
                for (id, channel) in &state.session.channels {
                    let restored = replayed
                        .channels
                        .get(id)
                        .expect("recorded channel source retained");
                    assert_eq!(restored.source, channel.source);
                    assert_eq!(restored.name, channel.name);
                    assert_eq!(restored.unit, channel.unit);
                }
            }
            if state.session.clock_kind == serialrender_core::ClockKind::Device {
                assert!(replayed.dropped_samples > 0);
                assert_eq!(replayed.gaps, state.session.gaps);
            }
            state.zoom(0.5, 0.5);
            assert!(!state.follow);
            state.fit();
            let bounds = state.bounds();
            state.cursors = [Some(bounds.0), Some(bounds.1)];
            assert!(state.cursor_readout().contains("Δt"));
            state.analyze();
            if demo {
                assert_eq!(state.session.channels.len(), 3);
                assert!(state
                    .spectrum
                    .as_ref()
                    .and_then(|spectrum| spectrum.dominant_hz)
                    .is_some());
            }
            let csv = format!("{directory}/history.csv");
            serialrender_core::export_csv(
                &state.session,
                crate::state::create_file(&csv).expect("CSV file"),
            )
            .expect("CSV export");
            plot::export_png(&state, &format!("{directory}/plot.png")).expect("PNG export");
            if state.session.clock_kind == serialrender_core::ClockKind::Device {
                let (&channel_id, channel) = state
                    .session
                    .channels
                    .iter()
                    .find(|(_, channel)| channel.samples.len() >= 2)
                    .expect("native scan input channel");
                let origin_us = channel.samples.front().expect("scan origin").time_us;
                let interval_us = channel
                    .samples
                    .iter()
                    .zip(channel.samples.iter().skip(1))
                    .filter_map(|(previous, next)| {
                        next.time_us
                            .checked_sub(previous.time_us)
                            .filter(|delta| *delta > 0)
                    })
                    .min()
                    .and_then(|interval| u32::try_from(interval).ok())
                    .expect("positive native scan sample interval");
                let name = channel.name.clone();
                let unit = channel.unit.clone();
                state
                    .configure_scan(serialrender_core::scan::ScanConfig {
                        channel_id,
                        origin_us,
                        sample_interval_us: interval_us,
                        samples_per_trace: 16,
                        trace_period_us: 16 * u64::from(interval_us),
                        columns: 8,
                        rows: 8,
                        gate_start: 0,
                        gate_end: 16,
                        ..Default::default()
                    })
                    .expect("live scan configuration");
                let scan = state.scan.as_ref().expect("live scan accumulator");
                assert!(
                    scan.sample_count() > 0,
                    "native samples did not populate scan slots"
                );
                for (mode, suffix) in [
                    (crate::scan_plot::ScanMode::B, "b"),
                    (crate::scan_plot::ScanMode::C, "c"),
                ] {
                    crate::scan_plot::export_png(
                        &format!("{directory}/live-scan-{suffix}.png"),
                        mode,
                        scan,
                        &name,
                        &unit,
                        None,
                    )
                    .expect("live scan PNG export");
                }
            }
            let kept = state.session.received_samples;
            smoke_logging_controls.update(&state);
            drop(state);
            smoke_logging_controls.format.set_selected(1);
            smoke_logging_controls.path.set_text(&live_csv);
            smoke_logging_controls.start.emit_clicked();
            assert!(csv_source.borrow().is_logging());
            smoke_logging_controls.update(&csv_source.borrow());
            phase = SmokePhase::CsvLogging {
                since: Instant::now(),
                kept,
            };
            glib::ControlFlow::Continue
        });
    }
    window.present();
}

fn install_plot_gestures(drawing: &gtk::DrawingArea, state: &Shared) {
    let motion = gtk::EventControllerMotion::new();
    {
        let state = state.clone();
        let drawing = drawing.clone();
        motion.connect_motion(move |_, x, _| {
            state.borrow_mut().pointer_fraction = ((x - plot::LEFT)
                / (f64::from(drawing.width()) - plot::LEFT - plot::RIGHT).max(1.0))
            .clamp(0.0, 1.0)
        });
    }
    drawing.add_controller(motion);
    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    {
        let state = state.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let mut state = state.borrow_mut();
            let fraction = state.pointer_fraction;
            state.zoom((dy * 0.18).exp(), fraction);
            glib::Propagation::Stop
        });
    }
    drawing.add_controller(scroll);
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    {
        let state = state.clone();
        drag.connect_drag_begin(move |_, _, _| {
            let mut state = state.borrow_mut();
            if state.pointer_tool == PointerTool::Pan {
                state.freeze();
                state.drag_start_s = state.start_s;
            }
        });
    }
    {
        let state = state.clone();
        let drawing = drawing.clone();
        drag.connect_drag_update(move |_, dx, _| {
            let mut state = state.borrow_mut();
            if state.pointer_tool == PointerTool::Pan {
                state.start_s = (state.drag_start_s
                    - dx / (f64::from(drawing.width()) - plot::LEFT - plot::RIGHT).max(1.0)
                        * state.span_s)
                    .max(0.0);
            }
        });
    }
    drawing.add_controller(drag);
    let click = gtk::GestureClick::new();
    click.set_button(1);
    {
        let state = state.clone();
        let drawing = drawing.clone();
        click.connect_pressed(move |_, _, x, _| {
            let mut state = state.borrow_mut();
            let cursor = match state.pointer_tool {
                PointerTool::CursorA => 0,
                PointerTool::CursorB => 1,
                PointerTool::Pan => return,
            };
            let fraction = ((x - plot::LEFT)
                / (f64::from(drawing.width()) - plot::LEFT - plot::RIGHT).max(1.0))
            .clamp(0.0, 1.0);
            state.cursors[cursor] = Some(state.bounds().0 + fraction * state.span_s);
        });
    }
    drawing.add_controller(click);
}

#[derive(Clone)]
struct LoggingControls {
    path: gtk::Entry,
    format: gtk::DropDown,
    start: gtk::Button,
    stop: gtk::Button,
    browse: gtk::Button,
    status: gtk::Label,
}

impl LoggingControls {
    fn update(&self, state: &State) {
        let active = state.is_logging();
        self.path.set_sensitive(!active);
        self.format.set_sensitive(!active);
        self.browse.set_sensitive(!active);
        self.start.set_sensitive(!active && state.can_log());
        self.stop.set_sensitive(active);
        self.status.set_text(&state.logging_status());
    }
}

fn browse_button(
    parent: &gtk::ApplicationWindow,
    state: &Shared,
    target: &gtk::Entry,
    title: &'static str,
    save: bool,
) -> gtk::Button {
    let browse = button("Browse…", title);
    let parent = parent.downgrade();
    let target = target.downgrade();
    let state = state.clone();
    browse.connect_clicked(move |_| {
        let (Some(parent), Some(target)) = (parent.upgrade(), target.upgrade()) else {
            return;
        };
        let dialog = gtk::FileDialog::builder().title(title).modal(true).build();
        let current = std::path::PathBuf::from(target.text().as_str());
        if save {
            dialog.set_initial_name(current.file_name().and_then(|name| name.to_str()));
        }
        if let Some(folder) = current.parent().filter(|path| path.is_dir()) {
            dialog.set_initial_folder(Some(&gtk::gio::File::for_path(folder)));
        }
        let target = target.downgrade();
        let state = state.clone();
        let selected = move |result: Result<gtk::gio::File, glib::Error>| match result {
            Ok(file) => {
                if let Some(path) = file.path() {
                    if let Some(target) = target.upgrade() {
                        // A save dialog may have remained open while another control
                        // started logging. Do not change the active log's path field.
                        if target.is_sensitive() {
                            target.set_text(&path.to_string_lossy());
                        }
                    }
                } else {
                    state.borrow_mut().log("Choose a local file path.");
                }
            }
            Err(error)
                if error.matches(gtk::DialogError::Dismissed)
                    || error.matches(gtk::DialogError::Cancelled) => {}
            Err(error) => state
                .borrow_mut()
                .log(format!("File selection failed: {error}")),
        };
        if save {
            dialog.save(Some(&parent), None::<&gtk::gio::Cancellable>, selected);
        } else {
            dialog.open(Some(&parent), None::<&gtk::gio::Cancellable>, selected);
        }
    });
    browse
}

fn files_tab(
    parent: &gtk::ApplicationWindow,
    state: &Shared,
    stamp: u128,
) -> (gtk::ScrolledWindow, LoggingControls) {
    let files = column();
    margins(&files, 16);
    files.set_spacing(14);
    let eyebrow = label("DATA WORKSPACE");
    eyebrow.add_css_class("eyebrow");
    files.append(&eyebrow);
    let heading = label("Record, replay & export");
    heading.add_css_class("title");
    files.append(&heading);
    let capture = column();
    capture.add_css_class("panel");
    let capture_title = label("Continuous logging");
    capture_title.add_css_class("section-title");
    capture.append(&capture_title);
    let capture_help = label("Log new samples from enabled channels beyond the visible window and history limit. Pause drops incoming values locally, including from the log.");
    capture_help.add_css_class("helper");
    capture.append(&capture_help);
    let format_row = row();
    format_row.append(&label("Log format"));
    let format = gtk::DropDown::from_strings(&["Session log (.sr.jsonl)", "CSV data log (.csv)"]);
    format.set_widget_name("data-log-format");
    format_row.append(&format);
    capture.append(&format_row);
    let format_help = label(
        "Session logs keep channel setup, metadata, timestamps, and pause markers for replay.",
    );
    format_help.add_css_class("helper");
    capture.append(&format_help);
    let recording_path = entry(
        &format!("recordings/capture-{stamp}.sr.jsonl"),
        "New data log file path",
    );
    recording_path.set_widget_name("data-log-path");
    let destination = label("DESTINATION");
    destination.add_css_class("eyebrow");
    capture.append(&destination);
    let path_row = row();
    let browse = browse_button(
        parent,
        state,
        &recording_path,
        "Choose a new data log file",
        true,
    );
    path_row.append(&recording_path);
    path_row.append(&browse);
    capture.append(&path_row);
    let controls = row();
    let record = button(
        "Start logging",
        "Save incoming samples from now until Stop logging or disconnect",
    );
    record.set_widget_name("data-log-start");
    record.add_css_class("suggested-action");
    let stop = button("Stop logging", "Flush and close the current data log");
    stop.set_widget_name("data-log-stop");
    controls.append(&record);
    controls.append(&stop);
    capture.append(&controls);
    let file_help = label("Every save creates a new file. Existing files are never overwritten.");
    file_help.add_css_class("helper");
    capture.append(&file_help);
    let log_status = label("");
    log_status.set_selectable(true);
    log_status.set_widget_name("data-log-status");
    log_status.add_css_class("helper");
    capture.append(&log_status);
    files.append(&capture);
    {
        let recording_path = recording_path.clone();
        format.connect_selected_notify(move |picker| {
            let csv = picker.selected() == 1;
            format_help.set_text(if csv {
                "CSV keeps every logged sample beyond plot history for spreadsheets. Use a session log for replay here."
            } else {
                "Session logs keep channel setup, metadata, timestamps, and pause markers for replay."
            });
            let path = recording_path.text();
            if let Some(base) = path.strip_suffix(".sr.jsonl").or_else(|| path.strip_suffix(".csv")) {
                recording_path.set_text(&format!("{base}{}", if csv { ".csv" } else { ".sr.jsonl" }));
            }
        });
    }
    {
        let state = state.clone();
        let recording_path = recording_path.clone();
        let format = format.clone();
        record.connect_clicked(move |_| {
            state.borrow_mut().start_logging(
                &recording_path.text(),
                if format.selected() == 1 {
                    LogFormat::Csv
                } else {
                    LogFormat::Session
                },
            )
        });
    }
    on_click(&stop, state, State::stop_recording);
    let replay = column();
    replay.add_css_class("panel");
    let replay_title = label("Replay a session");
    replay_title.add_css_class("section-title");
    replay.append(&replay_title);
    let replay_help = label("Opening a session disconnects live input and retains the latest 20,000 samples per channel. The CLI can export the full session. Open CSV logs in a spreadsheet.");
    replay_help.add_css_class("helper");
    replay.append(&replay_help);
    let open_path = entry("", "Path to an existing .sr.jsonl recording");
    let open = button("Open session log", "Load a session log in the background");
    let open_row = row();
    open_row.append(&open_path);
    open_row.append(&browse_button(
        parent,
        state,
        &open_path,
        "Open a SerialRender session log",
        false,
    ));
    open_row.append(&open);
    replay.append(&open_row);
    files.append(&replay);
    {
        let state = state.clone();
        open.connect_clicked(move |_| state.borrow_mut().open_recording(open_path.text().into()));
    }
    let exports = column();
    exports.add_css_class("panel");
    let exports_title = label("Export your work");
    exports_title.add_css_class("section-title");
    exports.append(&exports_title);
    let csv_help =
        label("History CSV includes all retained samples and channels, including hidden channels.");
    csv_help.add_css_class("helper");
    exports.append(&csv_help);
    let csv_path = entry(
        &format!("recordings/history-{stamp}.csv"),
        "New CSV file path",
    );
    let csv = button("Export CSV", "Export all currently retained samples");
    let csv_row = row();
    csv_row.append(&csv_path);
    csv_row.append(&browse_button(
        parent,
        state,
        &csv_path,
        "Choose a new history CSV file",
        true,
    ));
    csv_row.append(&csv);
    exports.append(&csv_row);
    {
        let state = state.clone();
        csv.connect_clicked(move |_| state.borrow_mut().export_csv(&csv_path.text()));
    }
    let png_help =
        label("Plot PNG captures visible channels, the current viewport, axes, and cursors.");
    png_help.add_css_class("helper");
    png_help.set_margin_top(6);
    exports.append(&png_help);
    let png_path = entry(&format!("recordings/plot-{stamp}.png"), "New PNG file path");
    let png = button("Export PNG", "Render the current plot to a PNG image");
    let png_row = row();
    png_row.append(&png_path);
    png_row.append(&browse_button(
        parent,
        state,
        &png_path,
        "Choose a new plot PNG file",
        true,
    ));
    png_row.append(&png);
    exports.append(&png_row);
    files.append(&exports);
    {
        let state = state.clone();
        png.connect_clicked(move |_| {
            let mut state = state.borrow_mut();
            match plot::export_png(&state, &png_path.text()) {
                Ok(()) => state.log(format!("Plot saved to {}", png_path.text())),
                Err(error) => state.log(format!("PNG export failed: {error}")),
            }
        });
    }
    let controls = LoggingControls {
        path: recording_path,
        format,
        start: record,
        stop,
        browse,
        status: log_status,
    };
    controls.update(&state.borrow());
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_child(Some(&files));
    (scroll, controls)
}

fn console_tab(
    parent: &gtk::ApplicationWindow,
    state: &Shared,
    stamp: u128,
) -> (gtk::Box, gtk::TextBuffer) {
    let console = column();
    margins(&console, 16);
    console.set_spacing(14);
    let eyebrow = label("DEVICE WORKSPACE");
    eyebrow.add_css_class("eyebrow");
    console.append(&eyebrow);
    let heading = label("Command console");
    heading.add_css_class("title");
    console.append(&heading);
    let commands = column();
    commands.add_css_class("panel");
    let command_title = label("Talk to your device");
    command_title.add_css_class("section-title");
    commands.append(&command_title);
    let command_help = label("Send or Enter transmits a Packet Device command. Commands remain available while acquisition is paused.");
    command_help.add_css_class("helper");
    commands.append(&command_help);
    let controls = row();
    let command = entry("SRH", "Command text, e.g. ECH=hello");
    let send = button("Send", "Send the command to the connected device");
    send.add_css_class("suggested-action");
    let clear = button("Clear log", "Clear displayed diagnostics");
    clear.add_css_class("compact");
    controls.append(&command);
    controls.append(&send);
    commands.append(&controls);
    let reference = gtk::Expander::new(Some("Command reference"));
    let reference_content = column();
    for text in [
        "SRH   Describe available channels",
        "SRE=0 / SRD=0   Enable / disable channel 0",
        "SRE=* / SRD=*   Enable / disable all channels",
        "ECH=hello   Echo text in the example firmware",
    ] {
        let item = label(text);
        item.add_css_class("stat");
        reference_content.append(&item);
    }
    let reference_help = label("Your sketch can register additional commands. Packet Device framing is added automatically.");
    reference_help.add_css_class("helper");
    reference_content.append(&reference_help);
    reference.set_child(Some(&reference_content));
    commands.append(&reference);
    console.append(&commands);
    {
        let send = send.clone();
        command.connect_activate(move |_| send.emit_clicked());
    }
    {
        let state = state.clone();
        send.connect_clicked(move |_| {
            state.borrow_mut().send_text(&command.text());
        });
    }
    on_click(&clear, state, |state| state.logs.clear());
    let activity = column();
    activity.add_css_class("panel");
    activity.set_vexpand(true);
    let activity_heading = row();
    let activity_title = label("Activity");
    activity_title.add_css_class("section-title");
    activity_title.set_hexpand(true);
    activity_heading.append(&activity_title);
    activity_heading.append(&clear);
    activity.append(&activity_heading);
    let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
    let text = gtk::TextView::with_buffer(&buffer);
    text.set_editable(false);
    text.set_monospace(true);
    text.set_wrap_mode(gtk::WrapMode::WordChar);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_child(Some(&text));
    activity.append(&scroll);
    let snapshot_help = label("Save the latest 200 console messages as text. Use Data logging for continuous sample logs.");
    snapshot_help.add_css_class("helper");
    activity.append(&snapshot_help);
    let save_row = row();
    let path = entry(
        &format!("recordings/console-{stamp}.log"),
        "New console text log path",
    );
    let save = button(
        "Save console log",
        "Save the currently retained diagnostic and command messages",
    );
    save_row.append(&path);
    save_row.append(&browse_button(
        parent,
        state,
        &path,
        "Choose a new console log file",
        true,
    ));
    save_row.append(&save);
    activity.append(&save_row);
    console.append(&activity);
    let state = state.clone();
    save.connect_clicked(move |_| state.borrow_mut().export_console_log(&path.text()));
    (console, buffer)
}
