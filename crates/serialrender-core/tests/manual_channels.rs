use serialrender_core::{
    csv_event, export_csv, replay_events, ChannelDefinition, ChannelProfile, ChannelSource,
    ClockKind, RecordEvent, Recorder, Session, MAX_CHANNELS,
};
use serialrender_protocol::Message;
use std::io::Cursor;

fn native(id: u16, name: &str) -> ChannelDefinition {
    ChannelDefinition {
        source: ChannelSource::Native { channel_id: id },
        name: name.into(),
        unit: "V".into(),
        enabled: true,
    }
}
fn property(key: &str, name: &str) -> ChannelDefinition {
    ChannelDefinition {
        source: ChannelSource::Property {
            property: key.into(),
        },
        name: name.into(),
        unit: "degC".into(),
        enabled: true,
    }
}
fn profile(auto_discover: bool, channels: Vec<ChannelDefinition>) -> ChannelProfile {
    ChannelProfile {
        auto_discover,
        channels,
    }
}
fn sample(id: u16, sequence: u32, start_us: u64) -> Message {
    Message::Samples {
        sequence,
        channel_id: id,
        start_us,
        interval_us: 10,
        values: vec![1.0, 2.0],
    }
}

#[test]
fn native_manual_channel_exists_before_data_and_retains_labels_through_discovery() {
    let mut session = Session::new(10);
    session
        .configure(profile(false, vec![native(7, "Battery")]))
        .unwrap();
    assert_eq!(session.session_id, None);
    assert_eq!(session.device_name, None);
    assert_eq!(session.channels[&7].name, "Battery");
    assert!(session.channels[&7].samples.is_empty());
    session.ingest(sample(7, 0, 100)).unwrap();
    session
        .ingest(Message::Hello {
            session_id: 42,
            name: "board".into(),
        })
        .unwrap();
    session
        .ingest(Message::Channel {
            id: 7,
            name: "ADC7".into(),
            unit: "raw".into(),
        })
        .unwrap();
    assert_eq!(session.channels[&7].name, "Battery");
    assert_eq!(session.channels[&7].unit, "V");
    assert_eq!(session.channels[&7].samples.len(), 2);
    session
        .configure(profile(false, vec![native(7, "Renamed battery")]))
        .unwrap();
    assert_eq!(session.channels[&7].samples.len(), 2);
    session
        .ingest(Message::Channel {
            id: 7,
            name: "ADC7".into(),
            unit: "raw".into(),
        })
        .unwrap();
    assert!(session
        .ingest(Message::Channel {
            id: 7,
            name: "different wire identity".into(),
            unit: "raw".into()
        })
        .is_err());
    session
        .ingest(Message::Hello {
            session_id: 43,
            name: "reboot".into(),
        })
        .unwrap();
    assert_eq!(session.channels[&7].name, "Renamed battery");
    assert!(session.channels[&7].samples.is_empty());
    session
        .ingest(Message::Channel {
            id: 7,
            name: "ADC after reboot".into(),
            unit: "counts".into(),
        })
        .unwrap();
    assert_eq!(session.channels[&7].name, "Renamed battery");
}

#[test]
fn generic_property_is_bound_independently_of_display_name_and_csv_uses_override() {
    let mut session = Session::new(10);
    session
        .configure(profile(true, vec![property("env[1]", "Temperature")]))
        .unwrap();
    assert_eq!(session.clock_kind, ClockKind::HostArrival);
    assert_eq!(session.session_id, None);
    let id = session.channel_id("env[1]").unwrap();
    assert_eq!(session.channel_id("Temperature"), None);
    session
        .observe(10, vec![("env[1]".into(), 25.5), ("other".into(), 4.0)])
        .unwrap();
    session
        .configure(profile(true, vec![property("env[1]", "Outside")]))
        .unwrap();
    assert_eq!(session.channel_id("env[1]"), Some(id));
    assert_eq!(session.channels[&id].samples.len(), 1);
    let event = RecordEvent::Observed {
        time_us: 20,
        values: vec![("env[1]".into(), 26.0)],
    };
    session.apply(&event).unwrap();
    let mut csv = Vec::new();
    csv_event(&session, &event, &mut csv).unwrap();
    assert!(String::from_utf8(csv)
        .unwrap()
        .contains("\"Outside\",\"degC\",20,26"));
    assert!(session
        .ingest(Message::Hello {
            session_id: 99,
            name: "wrong format".into()
        })
        .is_err());
    assert_eq!(session.channels[&id].samples.len(), 2);
}

#[test]
fn manual_only_ignores_unknown_channels_samples_drops_and_csv_rows() {
    let mut session = Session::new(10);
    session
        .configure(profile(false, vec![native(7, "Battery")]))
        .unwrap();
    session
        .ingest(Message::Channel {
            id: 8,
            name: "ignored".into(),
            unit: String::new(),
        })
        .unwrap();
    session
        .ingest(Message::Subscription {
            channel_id: 8,
            enabled: true,
        })
        .unwrap();
    let ignored = RecordEvent::Device(sample(8, 999, 100));
    session.apply(&ignored).unwrap();
    session.skip_batch(8, 1000, 10).unwrap();
    assert_eq!(session.channels.len(), 1);
    assert_eq!(
        (
            session.received_samples,
            session.dropped_samples,
            session.gaps
        ),
        (0, 0, 0)
    );
    let mut csv = Vec::new();
    csv_event(&session, &ignored, &mut csv).unwrap();
    assert!(csv.is_empty());
    session.ingest(sample(7, 0, 100)).unwrap();
    assert_eq!(session.received_samples, 2);

    session
        .configure(profile(false, vec![property("wanted", "Wanted")]))
        .unwrap();
    let mixed = RecordEvent::Observed {
        time_us: 1,
        values: vec![("wanted".into(), 2.0), ("ignored".into(), 3.0)],
    };
    session.apply(&mixed).unwrap();
    csv_event(&session, &mixed, &mut csv).unwrap();
    assert_eq!(session.channels.len(), 1);
    assert_eq!(session.received_samples, 1);
    assert_eq!(String::from_utf8(csv).unwrap().lines().count(), 1);
}

#[test]
fn removing_manual_setup_restores_wire_metadata_or_removes_unseen_placeholders() {
    let mut session = Session::new(10);
    session
        .configure(profile(
            true,
            vec![native(7, "Battery"), native(8, "Waiting")],
        ))
        .unwrap();
    session
        .ingest(Message::Channel {
            id: 7,
            name: "ADC7".into(),
            unit: "counts".into(),
        })
        .unwrap();
    session.ingest(sample(7, 0, 10)).unwrap();
    session.configure(ChannelProfile::default()).unwrap();
    assert_eq!(session.channels.len(), 1);
    assert_eq!(session.channels[&7].name, "ADC7");
    assert_eq!(session.channels[&7].unit, "counts");
    assert_eq!(session.channels[&7].samples.len(), 2);
    session.configure(profile(false, vec![])).unwrap();
    assert!(session.channels.is_empty());
}

#[test]
fn invalid_or_overcapacity_profiles_do_not_mutate_the_existing_session() {
    let mut session = Session::new(10);
    let original = profile(false, vec![native(7, "Battery")]);
    session.configure(original.clone()).unwrap();
    session.ingest(sample(7, 0, 10)).unwrap();
    for invalid in [
        profile(false, vec![native(7, "A"), native(7, "B")]),
        profile(false, vec![native(7, "A"), property("x", "B")]),
        profile(false, vec![native(7, "")]),
        profile(false, vec![native(7, &"é".repeat(32))]),
        profile(false, vec![property("x\n", "B")]),
        profile(
            false,
            (0..=MAX_CHANNELS)
                .map(|id| native(id as u16, "A"))
                .collect(),
        ),
    ] {
        assert!(session.configure(invalid).is_err());
        assert_eq!(session.profile(), &original);
        assert_eq!(session.channels[&7].samples.len(), 2);
    }
    session.configure(ChannelProfile::default()).unwrap();
    for id in 0..MAX_CHANNELS as u16 {
        if id != 7 {
            session
                .ingest(Message::Channel {
                    id,
                    name: format!("wire {id}"),
                    unit: String::new(),
                })
                .unwrap();
        }
    }
    assert!(session
        .configure(profile(true, vec![native(1000, "Too many")]))
        .is_err());
    assert_eq!(session.channels.len(), MAX_CHANNELS);
    assert_eq!(session.profile(), &ChannelProfile::default());
}

#[test]
fn manual_profiles_and_wire_names_survive_recording_snapshot_and_replay() {
    for source in [
        native(7, "Custom voltage"),
        property("temperature", "Custom temperature"),
    ] {
        let mut live = Session::new(20);
        live.configure(profile(false, vec![source.clone()]))
            .unwrap();
        let event = match source.source.clone() {
            ChannelSource::Native { channel_id } => {
                live.ingest(Message::Hello {
                    session_id: 10,
                    name: "board".into(),
                })
                .unwrap();
                live.ingest(Message::Channel {
                    id: channel_id,
                    name: "wire identity".into(),
                    unit: "raw".into(),
                })
                .unwrap();
                RecordEvent::Device(sample(channel_id, 0, 100))
            }
            ChannelSource::Property { property } => RecordEvent::Observed {
                time_us: 100,
                values: vec![(property, 23.5)],
            },
        };
        let mut bytes = Vec::new();
        let mut recorder = Recorder::new(&mut bytes).unwrap();
        for event in live.snapshot_events() {
            recorder.record_event(&event).unwrap();
        }
        recorder.record_event(&event).unwrap();
        recorder.flush().unwrap();
        let mut replayed = Session::new(20);
        replay_events(Cursor::new(bytes), |event| replayed.apply(&event)).unwrap();
        assert_eq!(replayed.profile(), live.profile());
        assert_eq!(replayed.channels.values().next().unwrap().name, source.name);
        assert!(replayed.received_samples > 0);
        if let ChannelSource::Native { channel_id } = source.source {
            replayed
                .ingest(Message::Channel {
                    id: channel_id,
                    name: "wire identity".into(),
                    unit: "raw".into(),
                })
                .unwrap();
        }
        let mut csv = Vec::new();
        export_csv(&replayed, &mut csv).unwrap();
        assert!(String::from_utf8(csv).unwrap().contains(&source.name));
    }
}

#[test]
fn property_removal_and_addition_reuse_free_ids_without_overwriting_other_histories() {
    let mut session = Session::new(10);
    session
        .configure(profile(false, vec![property("a", "A"), property("b", "B")]))
        .unwrap();
    session
        .observe(1, vec![("a".into(), 1.0), ("b".into(), 2.0)])
        .unwrap();
    let b_id = session.channel_id("b").unwrap();
    session
        .configure(profile(false, vec![property("b", "B"), property("c", "C")]))
        .unwrap();
    assert_eq!(session.channel_id("b"), Some(b_id));
    assert_eq!(session.channels[&b_id].samples[0].value, 2.0);
    assert_ne!(session.channel_id("c"), Some(b_id));
    session
        .observe(2, vec![("b".into(), 3.0), ("c".into(), 4.0)])
        .unwrap();
    assert_eq!(session.channels[&b_id].samples.len(), 2);
}
