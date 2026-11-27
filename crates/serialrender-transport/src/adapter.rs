//! Convert complete Packet Device packets into native telemetry or named observations.

use crate::Event;
use packet_device::{Packet, DATA_TYPE_UINT8_T};
use serialrender_protocol::PROPERTY;
use std::time::Instant;

pub const MAX_OBSERVED_CHANNELS_PER_PACKET: usize = 64;
pub const MAX_OBSERVED_NAME_BYTES: usize = 320;

/// Tracks one connection's clock and chooses its telemetry format automatically.
///
/// Ordinary named numeric values are observations. A numeric array describes a
/// vector at one instant, so its elements become `property[0]`, `property[1]`, etc.
/// The first valid SerialRender `sr` packet selects native device-timestamped
/// telemetry for the remainder of the connection, preventing mixed time axes.
pub struct PacketAdapter {
    started: Instant,
    last_observation_us: Option<u64>,
    native: bool,
}

impl Default for PacketAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl PacketAdapter {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            last_observation_us: None,
            native: false,
        }
    }

    pub fn is_native(&self) -> bool {
        self.native
    }

    pub fn adapt(&mut self, packet: Packet) -> Event {
        let time_us = self.started.elapsed().as_micros().min(u64::MAX as u128) as u64;
        self.adapt_at(packet, time_us)
    }

    /// Supply a connection-relative arrival timestamp, useful for deterministic
    /// adapters and tests. Ties are advanced by one microsecond, not interpreted
    /// as simultaneous device measurements or as evidence of a sampling rate.
    pub fn adapt_at(&mut self, packet: Packet, time_us: u64) -> Event {
        match packet {
            Packet::Array { property, type_id, element_size, count, data }
                if property == PROPERTY =>
            {
                if type_id != DATA_TYPE_UINT8_T || element_size != 1
                    || usize::from(count) != data.len()
                {
                    return Event::Diagnostic(
                        "invalid SerialRender packet envelope (expected uint8 array)".into(),
                    );
                }
                match serialrender_protocol::decode(&data) {
                    Ok(message) => {
                        self.native = true;
                        Event::Message(message)
                    }
                    Err(error) => Event::Diagnostic(format!("telemetry decode error: {error}")),
                }
            }
            Packet::Value { property, type_id, data } if !self.native => {
                if numeric_width(type_id).is_some() {
                    self.observe_scalar(property, type_id, data, time_us)
                } else {
                    describe_value(property, type_id, data)
                }
            }
            Packet::Array { property, type_id, element_size, count, data } if !self.native => {
                if numeric_width(type_id).is_some() {
                    self.observe_array(property, type_id, element_size, count, data, time_us)
                } else {
                    Event::Diagnostic(format!(
                        "unplottable Packet Device array {property:?}, type={type_id}, count={count}; a numeric element type is required"
                    ))
                }
            }
            Packet::Value { property, type_id, data } => describe_value(property, type_id, data),
            Packet::Array { property, type_id, count, .. } => Event::Diagnostic(format!(
                "Packet Device array {property:?}, type={type_id}, count={count} (native telemetry mode)"
            )),
            Packet::Text(bytes) => Event::Diagnostic(format!(
                "device text: {}", String::from_utf8_lossy(&bytes[..bytes.len().min(160)])
            )),
            Packet::Command(command) => Event::Diagnostic(format!("device command: {command}")),
        }
    }

    fn observe_scalar(&mut self, name: String, type_id: u8, data: Vec<u8>, time_us: u64) -> Event {
        if let Err(error) = validate_name(&name) {
            return Event::Diagnostic(error);
        }
        match decode_number(type_id, &data) {
            Ok(value) => self.observation(time_us, vec![(name, value)]),
            Err(error) => Event::Diagnostic(format!("invalid numeric channel {name:?}: {error}")),
        }
    }

    fn observe_array(
        &mut self,
        property: String,
        type_id: u8,
        element_size: u8,
        count: u16,
        data: Vec<u8>,
        time_us: u64,
    ) -> Event {
        let fail =
            |error: &str| Event::Diagnostic(format!("invalid numeric array {property:?}: {error}"));
        let count = usize::from(count);
        if count == 0 || count > MAX_OBSERVED_CHANNELS_PER_PACKET {
            return fail("expected 1 through 64 elements per vector");
        }
        let width = numeric_width(type_id).expect("caller checked numeric type");
        if usize::from(element_size) != width || data.len() != width * count {
            return fail("element width or payload length does not match its numeric type");
        }
        if let Err(error) = validate_name(&property) {
            return Event::Diagnostic(error);
        }
        let mut values = Vec::with_capacity(count);
        for (index, bytes) in data.chunks_exact(width).enumerate() {
            let name = format!("{property}[{index}]");
            if let Err(error) = validate_name(&name) {
                return Event::Diagnostic(error);
            }
            match decode_number(type_id, bytes) {
                Ok(value) => values.push((name, value)),
                Err(error) => return fail(error),
            }
        }
        self.observation(time_us, values)
    }

    fn observation(&mut self, time_us: u64, values: Vec<(String, f64)>) -> Event {
        let time_us = match self.last_observation_us {
            Some(last) => match last.checked_add(1) {
                Some(next) => time_us.max(next),
                None => return Event::Diagnostic("host arrival timestamp overflow".into()),
            },
            None => time_us,
        };
        self.last_observation_us = Some(time_us);
        Event::Observed { time_us, values }
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_OBSERVED_NAME_BYTES || name.chars().any(char::is_control)
    {
        Err("channel names must contain 1 through 320 UTF-8 bytes and no control characters".into())
    } else {
        Ok(())
    }
}

fn describe_value(property: String, type_id: u8, data: Vec<u8>) -> Event {
    let preview = if type_id == packet_device::DATA_TYPE_STRING {
        String::from_utf8_lossy(&data[..data.len().min(256)]).into_owned()
    } else {
        format!("{:02x?}", &data[..data.len().min(16)])
    };
    Event::Diagnostic(format!(
        "Packet Device value {property:?}, type={type_id}, bytes={}: {preview}",
        data.len()
    ))
}

fn numeric_width(type_id: u8) -> Option<usize> {
    match type_id {
        1 | 2 | 12 => Some(8),
        3 | 4 | 9 | 10 | 11 | 13 | 14 => Some(4),
        5 | 6 => Some(2),
        7 | 8 | 16 => Some(1),
        _ => None,
    }
}

fn decode_number(type_id: u8, bytes: &[u8]) -> Result<f64, &'static str> {
    if numeric_width(type_id) != Some(bytes.len()) {
        return Err("payload width does not match numeric type");
    }
    // All conversions follow Packet Device's documented little-endian ESP32
    // numeric encoding. Width validation above makes these conversions exact.
    let value = match type_id {
        1 => u64::from_le_bytes(bytes.try_into().unwrap()) as f64,
        2 => i64::from_le_bytes(bytes.try_into().unwrap()) as f64,
        3 | 10 | 14 => u32::from_le_bytes(bytes.try_into().unwrap()) as f64,
        4 | 9 | 13 => i32::from_le_bytes(bytes.try_into().unwrap()) as f64,
        5 => u16::from_le_bytes(bytes.try_into().unwrap()) as f64,
        6 => i16::from_le_bytes(bytes.try_into().unwrap()) as f64,
        7 => bytes[0] as f64,
        8 => (bytes[0] as i8) as f64,
        11 => f32::from_le_bytes(bytes.try_into().unwrap()) as f64,
        12 => f64::from_le_bytes(bytes.try_into().unwrap()),
        16 if bytes[0] <= 1 => bytes[0] as f64,
        16 => return Err("boolean payload must be 0 or 1"),
        _ => return Err("unsupported numeric type"),
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err("NaN and infinity cannot be plotted")
    }
}
