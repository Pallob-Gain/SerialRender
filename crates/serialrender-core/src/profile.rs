use crate::{ClockKind, MAX_CHANNELS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Stable incoming identity, independent of a user's display name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChannelSource {
    Native { channel_id: u16 },
    Property { property: String },
}

impl ChannelSource {
    pub fn clock_kind(&self) -> ClockKind {
        match self {
            Self::Native { .. } => ClockKind::Device,
            Self::Property { .. } => ClockKind::HostArrival,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelDefinition {
    pub source: ChannelSource,
    pub name: String,
    pub unit: String,
    /// Initial acquisition/subscription preference; consumers enforce it.
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelProfile {
    pub auto_discover: bool,
    pub channels: Vec<ChannelDefinition>,
}

impl Default for ChannelProfile {
    fn default() -> Self {
        Self {
            auto_discover: true,
            channels: Vec::new(),
        }
    }
}

impl ChannelProfile {
    pub fn validate(&self) -> Result<(), String> {
        if self.channels.len() > MAX_CHANNELS {
            return Err(format!(
                "maximum {MAX_CHANNELS} configured channels reached"
            ));
        }
        let mut sources = BTreeSet::new();
        let mut kind = None;
        for channel in &self.channels {
            if channel.name.trim().is_empty()
                || channel.name.len() > 63
                || channel.name.chars().any(char::is_control)
            {
                return Err(
                    "display names need 1..=63 UTF-8 bytes and no control characters".into(),
                );
            }
            if channel.unit.len() > 63 || channel.unit.chars().any(char::is_control) {
                return Err("units need at most 63 UTF-8 bytes and no control characters".into());
            }
            if let ChannelSource::Property { property } = &channel.source {
                if property.is_empty()
                    || property.len() > 320
                    || property.chars().any(char::is_control)
                {
                    return Err(
                        "properties need 1..=320 UTF-8 bytes and no control characters".into(),
                    );
                }
            }
            if !sources.insert(&channel.source) {
                return Err(
                    "each incoming channel ID or property can be configured only once".into(),
                );
            }
            let clock = channel.source.clock_kind();
            if kind.is_some_and(|previous| previous != clock) {
                return Err("one profile cannot mix native device channel IDs with Packet Device properties".into());
            }
            kind = Some(clock);
        }
        Ok(())
    }

    pub fn clock_kind(&self) -> Option<ClockKind> {
        self.channels
            .first()
            .map(|channel| channel.source.clock_kind())
    }

    pub fn definition(&self, source: &ChannelSource) -> Option<&ChannelDefinition> {
        self.channels
            .iter()
            .find(|channel| &channel.source == source)
    }

    pub fn accepts(&self, source: &ChannelSource) -> bool {
        self.clock_kind()
            .is_none_or(|kind| kind == source.clock_kind())
            && (self.auto_discover || self.definition(source).is_some())
    }
}
