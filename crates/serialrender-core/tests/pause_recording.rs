use serialrender_core::{csv_event, replay_events, RecordEvent, Recorder, Session};
use serialrender_protocol::Message;
use std::io::Cursor;

#[test]
fn intentional_drop_markers_replay_without_samples_or_false_packet_loss() {
    let sample = |sequence, time| {
        RecordEvent::Device(Message::Samples {
            channel_id: 4,
            sequence,
            start_us: time,
            interval_us: 1,
            values: vec![1.0, 2.0],
        })
    };
    let events = [
        sample(0, 100),
        RecordEvent::SkippedNative {
            channel_id: 4,
            sequence: 1,
            count: 100,
        },
        sample(2, 300),
    ];
    let mut bytes = Vec::new();
    let mut recorder = Recorder::new(&mut bytes).unwrap();
    for event in &events {
        recorder.record_event(event).unwrap();
    }
    recorder.flush().unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.contains("SkippedNative"));
    assert!(!text.contains("start_us\":200"));
    let mut session = Session::new(100);
    let mut csv = Vec::new();
    replay_events(Cursor::new(bytes), |event| {
        session.apply(&event)?;
        csv_event(&session, &event, &mut csv).map_err(|error| error.to_string())
    })
    .unwrap();
    assert_eq!(session.received_samples, 4);
    assert_eq!(session.dropped_samples, 100);
    assert_eq!(session.gaps, 0);
    assert_eq!(std::str::from_utf8(&csv).unwrap().lines().count(), 4);
    assert_eq!(
        session.channels[&4]
            .samples
            .iter()
            .map(|s| s.time_us)
            .collect::<Vec<_>>(),
        [100, 101, 300, 301]
    );
}

#[test]
fn invalid_drop_marker_is_rejected_before_writing() {
    let mut recorder = Recorder::new(Vec::new()).unwrap();
    for count in [0, 1025] {
        assert!(recorder
            .record_event(&RecordEvent::SkippedNative {
                channel_id: 0,
                sequence: 0,
                count
            })
            .is_err());
    }
}
