//! Incremental data logs, independent of the bounded plotting history.
use serialrender_core::{csv_event, csv_header, ChannelSource, RecordEvent, Recorder, Session};
use serialrender_protocol::Message;
use std::{
    io::{self, Write},
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Session,
    Csv,
}

impl LogFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Session => "Session JSONL",
            Self::Csv => "CSV",
        }
    }
}

enum LogWriter<W: Write> {
    Session(Recorder<W>),
    Csv(W),
}

pub struct DataLog<W: Write> {
    writer: LogWriter<W>,
    format: LogFormat,
    path: String,
    started: Instant,
    samples: u64,
}

impl<W: Write> DataLog<W> {
    pub fn new(
        mut writer: W,
        format: LogFormat,
        path: &str,
        session: &Session,
    ) -> io::Result<Self> {
        let writer = match format {
            LogFormat::Session => {
                let mut recorder = Recorder::new(writer)?;
                for event in session.snapshot_events() {
                    recorder.record_event(&event)?;
                }
                recorder.flush()?;
                LogWriter::Session(recorder)
            }
            LogFormat::Csv => {
                csv_header(&mut writer)?;
                writer.flush()?;
                LogWriter::Csv(writer)
            }
        };
        Ok(Self {
            writer,
            format,
            path: path.into(),
            started: Instant::now(),
            samples: 0,
        })
    }

    pub fn record(&mut self, session: &Session, event: &RecordEvent) -> io::Result<()> {
        match &mut self.writer {
            LogWriter::Session(writer) => writer.record_event(event)?,
            LogWriter::Csv(writer) => csv_event(session, event, writer)?,
        }
        let count = match event {
            RecordEvent::Device(Message::Samples {
                channel_id, values, ..
            }) if session.profile().accepts(&ChannelSource::Native {
                channel_id: *channel_id,
            }) =>
            {
                values.len()
            }
            RecordEvent::Observed { values, .. } => values
                .iter()
                .filter(|(property, _)| {
                    session.profile().accepts(&ChannelSource::Property {
                        property: property.clone(),
                    })
                })
                .count(),
            _ => 0,
        };
        self.samples = self.samples.saturating_add(count as u64);
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        match &mut self.writer {
            LogWriter::Session(writer) => writer.flush(),
            LogWriter::Csv(writer) => writer.flush(),
        }
    }

    pub fn summary(&self, status: &str) -> String {
        format!(
            "{status} · {} · {} sample values · {:.1} s\n{}",
            self.format.label(),
            self.samples,
            self.started.elapsed().as_secs_f64(),
            self.path
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    struct FailingWriter {
        fail_write: Rc<Cell<bool>>,
        fail_flush: Rc<Cell<bool>>,
    }
    impl Write for FailingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail_write.get() {
                Err(io::Error::other("disk write failed"))
            } else {
                Ok(bytes.len())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush.get() {
                Err(io::Error::other("disk flush failed"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn both_formats_report_write_and_flush_failures_without_counting_failed_samples() {
        for format in [LogFormat::Session, LogFormat::Csv] {
            let fail_write = Rc::new(Cell::new(false));
            let fail_flush = Rc::new(Cell::new(false));
            let writer = FailingWriter {
                fail_write: fail_write.clone(),
                fail_flush: fail_flush.clone(),
            };
            let mut session = Session::new(1);
            let event = RecordEvent::Device(Message::Samples {
                sequence: 0,
                channel_id: 0,
                start_us: 0,
                interval_us: 0,
                values: vec![1.0],
            });
            session.apply(&event).unwrap();
            let mut log = DataLog::new(writer, format, "test", &session).unwrap();
            fail_write.set(true);
            assert!(log.record(&session, &event).is_err());
            assert_eq!(log.samples, 0);
            fail_write.set(false);
            log.record(&session, &event).unwrap();
            assert_eq!(log.samples, 1);
            fail_flush.set(true);
            assert!(log.flush().is_err());
        }
    }
}
