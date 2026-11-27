//! SerialRender's application messages, carried inside Packet Device byte arrays.
//!
//! This crate defines payloads only. The transport layer supplies Packet Device
//! framing and CRC protection. All multibyte payload fields use little endian.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::fmt;

pub const VERSION: u8 = 1;
pub const PROPERTY: &str = "sr";
pub const MAX_SAMPLES: usize = 1024;
pub const MAX_STRING_BYTES: usize = 63;
pub const CMD_HELLO: &str = "SRH";
pub const CMD_START: &str = "SRS";
pub const CMD_PAUSE: &str = "SRP";
pub const CMD_ENABLE: &str = "SRE";
pub const CMD_DISABLE: &str = "SRD";
pub const CMD_COMPRESSION: &str = "SRC";
/// Lossless XOR of consecutive IEEE-754 words, encoded as canonical ULEB128.
pub const CODEC_XOR_VARINT: u8 = 1;
pub const MAX_RAW_PAYLOAD_BYTES: usize = 22 + 4 * MAX_SAMPLES;
pub const COMPRESSED_SAMPLES_KIND: u8 = 5;

const HELLO: u8 = 1;
const CHANNEL: u8 = 2;
const SAMPLES: u8 = 3;
const SUBSCRIPTION: u8 = 4;
const COMPRESSED_SAMPLES: u8 = COMPRESSED_SAMPLES_KIND;
const TRANSFER: u8 = 6;
const SAMPLE_F32: u8 = 1;

/// A device announces its identity and channels before transmitting samples.
/// Sample sequences count batches independently for each channel and wrap at u32::MAX.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Message {
    Hello {
        session_id: u32,
        name: String,
    },
    Channel {
        id: u16,
        name: String,
        unit: String,
    },
    Samples {
        sequence: u32,
        channel_id: u16,
        start_us: u64,
        interval_us: u32,
        values: Vec<f32>,
    },
    /// The device's acknowledged sending state for a channel.
    Subscription {
        channel_id: u16,
        enabled: bool,
    },
    /// Device transfer limits and the acknowledged adaptive compression setting.
    Transfer {
        max_samples: u16,
        compression_supported: bool,
        compression_enabled: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    Truncated,
    UnsupportedVersion(u8),
    UnknownKind(u8),
    UnsupportedSampleType(u8),
    StringTooLong(usize),
    InvalidUtf8,
    InvalidSampleCount(usize),
    InvalidSampleInterval,
    NonFiniteSample,
    TimestampOverflow,
    InvalidSubscriptionState(u8),
    InvalidTransferState,
    UnsupportedCodec(u8),
    InvalidVarint,
    TrailingBytes(usize),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated SerialRender message"),
            Self::UnsupportedVersion(value) => write!(f, "unsupported protocol version {value}"),
            Self::UnknownKind(value) => write!(f, "unknown message kind {value}"),
            Self::UnsupportedSampleType(value) => write!(f, "unsupported sample type {value}"),
            Self::StringTooLong(len) => {
                write!(f, "string has {len} bytes; maximum is {MAX_STRING_BYTES}")
            }
            Self::InvalidUtf8 => f.write_str("invalid UTF-8 string"),
            Self::InvalidSampleCount(count) => {
                write!(f, "sample count {count} is outside 1..={MAX_SAMPLES}")
            }
            Self::InvalidSampleInterval => {
                f.write_str("multi-sample batches need a positive interval")
            }
            Self::NonFiniteSample => f.write_str("sample must be finite"),
            Self::TimestampOverflow => f.write_str("sample timestamps exceed u64 microseconds"),
            Self::InvalidSubscriptionState(value) => {
                write!(f, "subscription state must be 0 or 1, got {value}")
            }
            Self::InvalidTransferState => f.write_str("invalid transfer capabilities or state"),
            Self::UnsupportedCodec(value) => write!(f, "unsupported sample codec {value}"),
            Self::InvalidVarint => f.write_str("invalid or noncanonical 32-bit varint"),
            Self::TrailingBytes(count) => write!(f, "message has {count} trailing bytes"),
        }
    }
}

impl std::error::Error for ProtocolError {}

fn check_string_len(len: usize) -> Result<(), ProtocolError> {
    if len > MAX_STRING_BYTES {
        Err(ProtocolError::StringTooLong(len))
    } else {
        Ok(())
    }
}

fn check_samples(count: usize, start_us: u64, interval_us: u32) -> Result<(), ProtocolError> {
    if !(1..=MAX_SAMPLES).contains(&count) {
        return Err(ProtocolError::InvalidSampleCount(count));
    }
    if count > 1 && interval_us == 0 {
        return Err(ProtocolError::InvalidSampleInterval);
    }
    let span = (count - 1) as u64 * u64::from(interval_us);
    start_us
        .checked_add(span)
        .ok_or(ProtocolError::TimestampOverflow)?;
    Ok(())
}

/// Validate an already-decoded message without allocating or serializing it.
pub fn validate(message: &Message) -> Result<(), ProtocolError> {
    match message {
        Message::Hello { name, .. } => check_string_len(name.len()),
        Message::Channel { name, unit, .. } => {
            check_string_len(name.len())?;
            check_string_len(unit.len())
        }
        Message::Samples {
            start_us,
            interval_us,
            values,
            ..
        } => {
            check_samples(values.len(), *start_us, *interval_us)?;
            if values.iter().any(|value| !value.is_finite()) {
                return Err(ProtocolError::NonFiniteSample);
            }
            Ok(())
        }
        Message::Subscription { .. } => Ok(()),
        Message::Transfer {
            max_samples,
            compression_supported,
            compression_enabled,
        } => {
            if !(1..=MAX_SAMPLES).contains(&usize::from(*max_samples)) {
                return Err(ProtocolError::InvalidSampleCount(usize::from(*max_samples)));
            }
            if *compression_enabled && !*compression_supported {
                return Err(ProtocolError::InvalidTransferState);
            }
            Ok(())
        }
    }
}

/// Encode a payload to be sent as Packet Device's `uint8_t` array property `sr`.
pub fn encode(message: &Message) -> Result<Vec<u8>, ProtocolError> {
    validate(message)?;
    Ok(encode_validated(message))
}

fn encode_validated(message: &Message) -> Vec<u8> {
    let length = match message {
        Message::Samples { values, .. } => 22 + 4 * values.len(),
        Message::Hello { name, .. } => 7 + name.len(),
        Message::Channel { name, unit, .. } => 7 + name.len() + unit.len(),
        Message::Subscription { .. } => 5,
        Message::Transfer { .. } => 6,
    };
    let mut bytes = Vec::with_capacity(length);
    write_validated(message, &mut bytes);
    bytes
}

fn write_validated(message: &Message, bytes: &mut Vec<u8>) {
    bytes.push(VERSION);
    match message {
        Message::Hello { session_id, name } => {
            bytes.push(HELLO);
            bytes.extend_from_slice(&session_id.to_le_bytes());
            bytes.push(name.len() as u8);
            bytes.extend_from_slice(name.as_bytes());
        }
        Message::Channel { id, name, unit } => {
            bytes.push(CHANNEL);
            bytes.extend_from_slice(&id.to_le_bytes());
            bytes.push(SAMPLE_F32);
            bytes.push(name.len() as u8);
            bytes.push(unit.len() as u8);
            bytes.extend_from_slice(name.as_bytes());
            bytes.extend_from_slice(unit.as_bytes());
        }
        Message::Samples {
            sequence,
            channel_id,
            start_us,
            interval_us,
            values,
        } => {
            bytes.push(SAMPLES);
            bytes.extend_from_slice(&sequence.to_le_bytes());
            bytes.extend_from_slice(&channel_id.to_le_bytes());
            bytes.extend_from_slice(&start_us.to_le_bytes());
            bytes.extend_from_slice(&interval_us.to_le_bytes());
            bytes.extend_from_slice(&(values.len() as u16).to_le_bytes());
            for value in values {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        Message::Subscription {
            channel_id,
            enabled,
        } => {
            bytes.push(SUBSCRIPTION);
            bytes.extend_from_slice(&channel_id.to_le_bytes());
            bytes.push(u8::from(*enabled));
        }
        Message::Transfer {
            max_samples,
            compression_supported,
            compression_enabled,
        } => {
            bytes.push(TRANSFER);
            bytes.extend_from_slice(&max_samples.to_le_bytes());
            bytes.push(u8::from(*compression_supported));
            bytes.push(u8::from(*compression_enabled));
        }
    }
}

/// Encode samples adaptively, using lossless compression only when it saves at
/// least eight bytes and five percent of the complete raw application payload.
/// Other messages always retain their normal encoding. No compression state is
/// shared across batches, so packet loss cannot corrupt later decompression.
pub fn encode_with_compression(message: &Message, enabled: bool) -> Result<Vec<u8>, ProtocolError> {
    validate(message)?;
    if let Message::Samples {
        sequence,
        channel_id,
        start_us,
        interval_us,
        values,
    } = message
    {
        if enabled {
            let raw_len = 22 + values.len() * 4;
            let limit = raw_len - 8.max(raw_len.div_ceil(20));
            // Even all-zero XORs cannot meet the threshold for tiny batches.
            if values.len() + 26 > limit {
                return Ok(encode_validated(message));
            }
            let mut bytes = Vec::with_capacity(raw_len);
            bytes.extend_from_slice(&[VERSION, COMPRESSED_SAMPLES]);
            bytes.extend_from_slice(&sequence.to_le_bytes());
            bytes.extend_from_slice(&channel_id.to_le_bytes());
            bytes.extend_from_slice(&start_us.to_le_bytes());
            bytes.extend_from_slice(&interval_us.to_le_bytes());
            bytes.extend_from_slice(&(values.len() as u16).to_le_bytes());
            bytes.push(CODEC_XOR_VARINT);
            let mut previous = values[0].to_bits();
            bytes.extend_from_slice(&previous.to_le_bytes());
            for value in &values[1..] {
                let bits = value.to_bits();
                write_varint(bits ^ previous, &mut bytes);
                previous = bits;
                if bytes.len() > limit {
                    // Reuse the allocation when unpredictable data falls back.
                    bytes.clear();
                    write_validated(message, &mut bytes);
                    return Ok(bytes);
                }
            }
            if bytes.len() <= limit {
                return Ok(bytes);
            }
        }
    }
    Ok(encode_validated(message))
}

fn write_varint(mut value: u32, output: &mut Vec<u8>) {
    while value >= 0x80 {
        output.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

/// Decode and validate one complete payload. Trailing bytes are an error.
pub fn decode(bytes: &[u8]) -> Result<Message, ProtocolError> {
    let mut reader = Reader { bytes, offset: 0 };
    let version = reader.byte()?;
    if version != VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    let message = match reader.byte()? {
        HELLO => {
            let session_id = u32::from_le_bytes(reader.array()?);
            let len = usize::from(reader.byte()?);
            let name = reader.string(len)?;
            Message::Hello { session_id, name }
        }
        CHANNEL => {
            let id = u16::from_le_bytes(reader.array()?);
            let sample_type = reader.byte()?;
            if sample_type != SAMPLE_F32 {
                return Err(ProtocolError::UnsupportedSampleType(sample_type));
            }
            let name_len = usize::from(reader.byte()?);
            let unit_len = usize::from(reader.byte()?);
            let name = reader.string(name_len)?;
            let unit = reader.string(unit_len)?;
            Message::Channel { id, name, unit }
        }
        kind @ (SAMPLES | COMPRESSED_SAMPLES) => {
            let sequence = u32::from_le_bytes(reader.array()?);
            let channel_id = u16::from_le_bytes(reader.array()?);
            let start_us = u64::from_le_bytes(reader.array()?);
            let interval_us = u32::from_le_bytes(reader.array()?);
            let count = usize::from(u16::from_le_bytes(reader.array()?));
            check_samples(count, start_us, interval_us)?;
            let mut values = Vec::with_capacity(count);
            if kind == SAMPLES {
                let value_bytes = reader.take(count * 4)?;
                for chunk in value_bytes.chunks_exact(4) {
                    let value = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    if !value.is_finite() {
                        return Err(ProtocolError::NonFiniteSample);
                    }
                    values.push(value);
                }
            } else {
                let codec = reader.byte()?;
                if codec != CODEC_XOR_VARINT {
                    return Err(ProtocolError::UnsupportedCodec(codec));
                }
                let mut bits = u32::from_le_bytes(reader.array()?);
                for index in 0..count {
                    if index > 0 {
                        bits ^= reader.varint()?;
                    }
                    let value = f32::from_bits(bits);
                    if !value.is_finite() {
                        return Err(ProtocolError::NonFiniteSample);
                    }
                    values.push(value);
                }
            }
            Message::Samples {
                sequence,
                channel_id,
                start_us,
                interval_us,
                values,
            }
        }
        SUBSCRIPTION => {
            let channel_id = u16::from_le_bytes(reader.array()?);
            let enabled = match reader.byte()? {
                0 => false,
                1 => true,
                value => return Err(ProtocolError::InvalidSubscriptionState(value)),
            };
            Message::Subscription {
                channel_id,
                enabled,
            }
        }
        TRANSFER => {
            let max_samples = u16::from_le_bytes(reader.array()?);
            let compression_supported = reader.transfer_bool()?;
            let compression_enabled = reader.transfer_bool()?;
            let message = Message::Transfer {
                max_samples,
                compression_supported,
                compression_enabled,
            };
            validate(&message)?;
            message
        }
        kind => return Err(ProtocolError::UnknownKind(kind)),
    };
    let remaining = bytes.len() - reader.offset;
    if remaining != 0 {
        return Err(ProtocolError::TrailingBytes(remaining));
    }
    Ok(message)
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn transfer_bool(&mut self) -> Result<bool, ProtocolError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtocolError::InvalidTransferState),
        }
    }

    fn varint(&mut self) -> Result<u32, ProtocolError> {
        let mut value = 0_u32;
        for group in 0..5 {
            let byte = self.byte()?;
            if group == 4 && byte > 0x0f {
                return Err(ProtocolError::InvalidVarint);
            }
            value |= u32::from(byte & 0x7f) << (group * 7);
            if byte & 0x80 == 0 {
                if group > 0 && byte == 0 {
                    return Err(ProtocolError::InvalidVarint);
                }
                return Ok(value);
            }
        }
        Err(ProtocolError::InvalidVarint)
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], ProtocolError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(ProtocolError::Truncated)?;
        let result = self
            .bytes
            .get(self.offset..end)
            .ok_or(ProtocolError::Truncated)?;
        self.offset = end;
        Ok(result)
    }

    fn byte(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        let mut result = [0; N];
        result.copy_from_slice(self.take(N)?);
        Ok(result)
    }

    fn string(&mut self, len: usize) -> Result<String, ProtocolError> {
        check_string_len(len)?;
        std::str::from_utf8(self.take(len)?)
            .map(str::to_owned)
            .map_err(|_| ProtocolError::InvalidUtf8)
    }
}
