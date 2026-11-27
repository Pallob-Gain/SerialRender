//! Native plotting and inspection UI.
mod logging;
mod plot;
mod preview;
mod scan_plot;
mod scan_ui;
mod state;
mod theme;
mod ui;

use clap::Parser;
use gtk::{glib, prelude::*};

#[derive(Clone, Parser)]
#[command(
    version,
    about = "SerialRender: live plots, manual or automatic channels, and signal analysis"
)]
pub struct Args {
    #[arg(long, conflicts_with_all = ["port", "channel_profile"])]
    demo: bool,
    #[arg(long)]
    port: Option<String>,
    #[arg(long, default_value_t = 115_200, value_parser = clap::value_parser!(u32).range(1..))]
    baud: u32,
    #[arg(long, default_value = "none", value_parser = ["none", "odd", "even"])]
    parity: String,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=2))]
    stop_bits: u8,
    /// Hardware flow control requires RTS/CTS wiring on the device.
    #[arg(long, default_value = "none", value_parser = ["none", "hardware"])]
    flow_control: String,
    /// Load a saved channel setup before connecting; otherwise wait for a port.
    #[arg(long)]
    channel_profile: Option<String>,
    /// Exercise acquisition and desktop tools, then exit.
    #[arg(long)]
    smoke_test: bool,
}

impl Args {
    fn serial_config(&self, port: &str) -> serialrender_transport::Config {
        use serialrender_transport::{Config, FlowControl, Parity, StopBits};
        let mut config = Config::new(port, self.baud);
        config.parity = match self.parity.as_str() {
            "odd" => Parity::Odd,
            "even" => Parity::Even,
            _ => Parity::None,
        };
        config.stop_bits = if self.stop_bits == 2 {
            StopBits::Two
        } else {
            StopBits::One
        };
        config.flow_control = if self.flow_control == "hardware" {
            FlowControl::Hardware
        } else {
            FlowControl::None
        };
        config
    }
}

fn main() -> glib::ExitCode {
    let args = Args::parse();
    let application = gtk::Application::builder()
        .application_id("io.serialrender.Desktop")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    application.connect_activate(move |app| ui::build(app, &args));
    application.run_with_args::<&str>(&[])
}
