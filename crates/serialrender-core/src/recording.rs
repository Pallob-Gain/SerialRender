use crate::{session::validate_observed, ChannelProfile, ChannelSource, ClockKind, Session};
use serde::{Deserialize, Serialize};
use serialrender_protocol::Message;
use std::io::{self, BufRead, Read, Write};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RecordEvent {
    /// Local source bindings and presentation, independent of device metadata.
    ChannelProfile(ChannelProfile),
    Device(Message),
    Observed {
        time_us: u64,
        values: Vec<(String, f64)>,
    },
    /// Only sequence bookkeeping is retained when live acquisition drops a batch.
    SkippedNative {
        channel_id: u16,
        sequence: u32,
        count: u16,
    },
}
impl RecordEvent {
    fn validate(&self) -> io::Result<()> {
        match self {
            Self::ChannelProfile(profile) => profile.validate().map_err(io::Error::other)?,
            Self::Device(message) => {
                serialrender_protocol::validate(message).map_err(io::Error::other)?;
            }
            Self::Observed { values, .. } => validate_observed(values).map_err(io::Error::other)?,
            Self::SkippedNative { count, .. } => {
                if !(1..=serialrender_protocol::MAX_SAMPLES as u16).contains(count) {
                    return Err(io::Error::other("invalid skipped sample count"));
                }
            }
        }
        Ok(())
    }
}
pub struct Recorder<W: Write> {
    writer: W,
}
impl<W: Write> Recorder<W> {
    pub fn new(mut writer: W) -> io::Result<Self> {
        writeln!(writer, "{{\"format\":\"serialrender\",\"version\":2}}")?;
        Ok(Self { writer })
    }
    pub fn record(&mut self, message: &Message) -> io::Result<()> {
        self.record_event(&RecordEvent::Device(message.clone()))
    }
    pub fn record_event(&mut self, event: &RecordEvent) -> io::Result<()> {
        event.validate()?;
        serde_json::to_writer(&mut self.writer, event)?;
        writeln!(self.writer)
    }
    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}
fn read_line<R: BufRead>(reader: &mut R, line: &mut String, number: usize) -> io::Result<usize> {
    line.clear();
    let count = reader.by_ref().take(65_537).read_line(line)?;
    if count > 65_536 || (count > 0 && !line.ends_with('\n')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("oversized or incomplete recording line {number}"),
        ));
    }
    Ok(count)
}
/// Streaming reader accepts existing v1 files and v2 events with f64 observations.
pub fn replay_events<R: BufRead>(
    mut reader: R,
    mut consume: impl FnMut(RecordEvent) -> Result<(), String>,
) -> io::Result<()> {
    let mut line = String::new();
    read_line(&mut reader, &mut line, 1)?;
    let header: serde_json::Value = serde_json::from_str(&line)?;
    let version = header.get("version").and_then(|v| v.as_u64());
    if header.get("format").and_then(|v| v.as_str()) != Some("serialrender")
        || !matches!(version, Some(1 | 2))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported recording header",
        ));
    }
    let mut number = 2;
    while read_line(&mut reader, &mut line, number)? > 0 {
        let event = if version == Some(1) {
            serde_json::from_str::<Message>(&line).map(RecordEvent::Device)
        } else {
            serde_json::from_str::<RecordEvent>(&line)
        }
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("line {number}: {e}")))?;
        event.validate()?;
        consume(event).map_err(io::Error::other)?;
        number += 1;
    }
    Ok(())
}
pub fn replay<R: BufRead>(
    reader: R,
    mut consume: impl FnMut(Message) -> Result<(), String>,
) -> io::Result<()> {
    replay_events(reader, |event| match event {
        RecordEvent::ChannelProfile(_) => Err("channel profiles require replay_events".into()),
        RecordEvent::Device(message) => consume(message),
        RecordEvent::Observed { .. } => Err("generic observations require replay_events".into()),
        RecordEvent::SkippedNative { .. } => {
            Err("intentional drop markers require replay_events".into())
        }
    })
}
pub fn csv_header(mut writer: impl Write) -> io::Result<()> {
    writeln!(
        writer,
        "clock,session_id,channel_id,name,unit,time_us,value"
    )
}
fn csv_row(
    writer: &mut impl Write,
    session: &Session,
    id: u16,
    time_us: u64,
    value: f64,
) -> io::Result<()> {
    let c = session
        .channels
        .get(&id)
        .ok_or_else(|| io::Error::other("CSV channel missing"))?;
    let clock = match session.clock_kind {
        ClockKind::Device => "device",
        ClockKind::HostArrival => "host_arrival",
    };
    writeln!(
        writer,
        "{},{},{},\"{}\",\"{}\",{},{}",
        clock,
        session
            .session_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        id,
        c.name.replace('"', "\"\""),
        c.unit.replace('"', "\"\""),
        time_us,
        value
    )
}
/// Export all retained samples; full recordings use replay_events and csv_event.
pub fn export_csv(session: &Session, mut writer: impl Write) -> io::Result<()> {
    csv_header(&mut writer)?;
    for (&id, c) in &session.channels {
        for s in &c.samples {
            csv_row(&mut writer, session, id, s.time_us, s.value)?;
        }
    }
    writer.flush()
}
pub fn csv_event(session: &Session, event: &RecordEvent, mut writer: impl Write) -> io::Result<()> {
    match event {
        RecordEvent::Device(Message::Samples {
            channel_id,
            start_us,
            interval_us,
            values,
            ..
        }) => {
            if !session.profile().accepts(&ChannelSource::Native {
                channel_id: *channel_id,
            }) {
                return Ok(());
            }
            for (index, value) in values.iter().enumerate() {
                csv_row(
                    &mut writer,
                    session,
                    *channel_id,
                    start_us + index as u64 * u64::from(*interval_us),
                    f64::from(*value),
                )?;
            }
        }
        RecordEvent::Observed { time_us, values } => {
            for (name, value) in values {
                if !session.profile().accepts(&ChannelSource::Property {
                    property: name.clone(),
                }) {
                    continue;
                }
                let id = session
                    .channel_id(name)
                    .ok_or_else(|| io::Error::other("CSV channel missing"))?;
                csv_row(&mut writer, session, id, *time_us, *value)?;
            }
        }
        _ => {}
    }
    Ok(())
}
