//! UI-independent acquisition, channel discovery, analysis, and recording.
#![forbid(unsafe_code)]
pub mod analysis;
mod profile;
mod recording;
pub mod scan;
mod session;
pub use profile::{ChannelDefinition, ChannelProfile, ChannelSource};
pub use recording::{
    csv_event, csv_header, export_csv, replay, replay_events, RecordEvent, Recorder,
};
pub use session::{ChannelState, ClockKind, Sample, Session, MAX_CHANNELS};

#[cfg(test)]
mod tests {
    use super::*;
    use serialrender_protocol::Message;
    fn batch(sequence: u32, start_us: u64) -> Message {
        Message::Samples {
            sequence,
            channel_id: 7,
            start_us,
            interval_us: 10,
            values: vec![1.0, 2.0],
        }
    }
    #[test]
    fn discovery_is_immediate_and_late_metadata_keeps_history() {
        let mut s = Session::new(3);
        s.ingest(batch(0, 100)).unwrap();
        assert_eq!(s.channels[&7].name, "Channel 7");
        s.ingest(Message::Hello {
            session_id: 1,
            name: "board".into(),
        })
        .unwrap();
        s.ingest(Message::Channel {
            id: 7,
            name: "Voltage".into(),
            unit: "V".into(),
        })
        .unwrap();
        assert_eq!(s.channels[&7].samples.len(), 2);
        assert_eq!(s.channels[&7].name, "Voltage");
        s.ingest(batch(2, 120)).unwrap();
        assert_eq!(s.gaps, 1);
        assert_eq!(s.channels[&7].samples.len(), 3);
        assert!(s.ingest(batch(2, 140)).is_err());
        assert_eq!(s.received_samples, 4);
    }
    #[test]
    fn native_wraparound_and_restart() {
        let mut s = Session::new(10);
        s.ingest(Message::Hello {
            session_id: 1,
            name: "board".into(),
        })
        .unwrap();
        s.ingest(batch(u32::MAX, 100)).unwrap();
        s.ingest(batch(0, 120)).unwrap();
        assert_eq!(s.gaps, 0);
        s.ingest(Message::Hello {
            session_id: 2,
            name: "board".into(),
        })
        .unwrap();
        assert!(s.channels.is_empty());
    }
    #[test]
    fn observed_ids_and_double_precision_are_preserved() {
        let mut s = Session::new(2);
        let precise = 1.000000000000001_f64;
        s.observe(
            100,
            vec![("env[0]".into(), precise), ("env[1]".into(), 2.0)],
        )
        .unwrap();
        let id = s.channel_id("env[0]").unwrap();
        s.observe(200, vec![("new".into(), 3.0), ("env[0]".into(), 4.0)])
            .unwrap();
        assert_eq!(s.clock_kind, ClockKind::HostArrival);
        assert_eq!(s.channel_id("env[0]"), Some(id));
        assert_eq!(s.channels[&id].samples[0].value, precise);
        assert!(s.observe(300, vec![("bad".into(), f64::NAN)]).is_err());
        assert_eq!(s.channels.len(), 3);
        assert!(s.observe(200, vec![("env[0]".into(), 1.0)]).is_err());
    }
    #[test]
    fn source_switch_does_not_mix_clocks_and_clear_keeps_channels() {
        let mut s = Session::new(10);
        s.observe(10, vec![("test".into(), 1.0)]).unwrap();
        s.clear_history();
        assert_eq!(s.channels.len(), 1);
        assert_eq!(s.received_samples, 0);
        s.ingest(batch(0, 0)).unwrap();
        assert_eq!(s.clock_kind, ClockKind::Device);
        assert_eq!(s.channels.len(), 1);
        assert!(s.channels.contains_key(&7));
    }
    #[test]
    fn v2_round_trip_and_v1_compatibility() {
        let event = RecordEvent::Observed {
            time_us: 100,
            values: vec![("v".into(), 1.000000000000001)],
        };
        let mut bytes = Vec::new();
        {
            let mut r = Recorder::new(&mut bytes).unwrap();
            r.record_event(&event).unwrap();
            r.flush().unwrap();
        }
        let mut events = Vec::new();
        replay_events(bytes.as_slice(), |e| {
            events.push(e);
            Ok(())
        })
        .unwrap();
        assert_eq!(events, vec![event]);
        bytes.pop();
        assert!(replay_events(bytes.as_slice(), |_| Ok(())).is_err());
        let old = b"{\"format\":\"serialrender\",\"version\":1}\n{\"Hello\":{\"session_id\":1,\"name\":\"old\"}}\n";
        let mut s = Session::new(10);
        replay_events(old.as_slice(), |event| s.apply(&event)).unwrap();
        assert_eq!(s.device_name.as_deref(), Some("old"));
    }
    #[test]
    fn csv_labels_clock_and_escapes_names() {
        let mut s = Session::new(10);
        s.observe(10, vec![("a,\"b".into(), 1.25)]).unwrap();
        let mut bytes = Vec::new();
        export_csv(&s, &mut bytes).unwrap();
        assert!(String::from_utf8(bytes)
            .unwrap()
            .contains("host_arrival,0,0,\"a,\"\"b\",\"\",10,1.25"));
    }

    #[test]
    fn recording_seed_preserves_late_discovery() {
        let mut live = Session::new(10);
        live.ingest(batch(0, 10)).unwrap();
        let mut restored = Session::new(10);
        for event in live.snapshot_events() {
            restored.apply(&event).unwrap();
        }
        restored.ingest(batch(1, 40)).unwrap();
        restored
            .ingest(Message::Hello {
                session_id: 9,
                name: "board".into(),
            })
            .unwrap();
        restored
            .ingest(Message::Channel {
                id: 7,
                name: "Voltage".into(),
                unit: "V".into(),
            })
            .unwrap();
        assert_eq!(restored.channels[&7].name, "Voltage");
        assert_eq!(restored.received_samples, 2);
        live.clear_history();
        assert!(live.ingest(batch(0, 10)).is_err());
        live.ingest(batch(1, 10)).unwrap();
        assert_eq!(live.received_samples, 2);
    }

    fn times(session: &Session) -> Vec<u64> {
        session.channels[&7]
            .samples
            .iter()
            .map(|s| s.time_us)
            .collect()
    }

    #[test]
    fn delayed_batches_sort_by_timestamp_and_repair_sequence_gaps() {
        let mut s = Session::new(10);
        s.ingest(batch(0, 100)).unwrap();
        s.ingest(batch(2, 140)).unwrap();
        assert_eq!(s.gaps, 1);
        s.ingest(batch(1, 120)).unwrap();
        assert_eq!(times(&s), vec![100, 110, 120, 130, 140, 150]);
        assert_eq!(s.gaps, 0);
        assert_eq!(s.reordered_batches, 1);
        // The device timestamp, rather than the sequence, determines plot order.
        s.ingest(batch(3, 80)).unwrap();
        assert_eq!(times(&s), vec![80, 90, 100, 110, 120, 130, 140, 150]);
        assert_eq!(s.reordered_batches, 2);
        assert_eq!(s.received_samples, 8);
    }

    #[test]
    fn overlap_is_deduplicated_and_conflicting_batches_are_atomic() {
        let mut s = Session::new(10);
        s.ingest(batch(0, 15)).unwrap();
        let mut conflict = batch(2, 5);
        if let Message::Samples { values, .. } = &mut conflict {
            *values = vec![8.0, 9.0];
        }
        let error = s.ingest(conflict.clone()).unwrap_err();
        assert!(error.contains("conflicting value at timestamp 15 us on channel 7"));
        assert_eq!(times(&s), vec![15, 25]);
        assert_eq!(s.received_samples, 2);
        assert_eq!(s.gaps, 0);
        assert_eq!(s.reordered_batches, 0);
        if let Message::Samples { values, .. } = &mut conflict {
            values[1] = 1.0;
        }
        s.ingest(conflict).unwrap();
        assert_eq!(times(&s), vec![5, 15, 25]);
        assert_eq!(s.received_samples, 3);
        assert_eq!(s.gaps, 1);
        s.ingest(batch(1, 15)).unwrap();
        assert_eq!(s.received_samples, 3);
        assert_eq!(s.gaps, 0);
        assert!(s.ingest(batch(1, 15)).is_err());
        assert_eq!(times(&s), vec![5, 15, 25]);
    }

    #[test]
    fn retention_discards_oldest_timestamp_even_for_late_arrivals() {
        let mut s = Session::new(3);
        s.ingest(batch(0, 100)).unwrap();
        s.ingest(batch(2, 140)).unwrap();
        s.ingest(batch(1, 120)).unwrap();
        assert_eq!(times(&s), vec![130, 140, 150]);
        s.ingest(batch(3, 0)).unwrap();
        assert_eq!(times(&s), vec![130, 140, 150]);
        assert_eq!(s.received_samples, 8);
        assert_eq!(s.gaps, 0);
        let mut one = Session::new(0);
        one.ingest(batch(1, 100)).unwrap();
        one.ingest(batch(0, 10)).unwrap();
        assert_eq!(times(&one), vec![110]);
    }

    #[test]
    fn reorder_window_repairs_all_recent_gaps_across_sequence_wrap() {
        let mut s = Session::new(10);
        let base = u32::MAX - 127;
        s.ingest(batch(base, 0)).unwrap();
        s.ingest(batch(base.wrapping_add(256), 5120)).unwrap();
        assert_eq!(s.gaps, 255);
        for offset in (1..256_u32).step_by(2).chain((2..256_u32).step_by(2)) {
            s.ingest(batch(base.wrapping_add(offset), u64::from(offset) * 20))
                .unwrap();
        }
        assert_eq!(s.gaps, 0);
        assert_eq!(s.received_samples, 514);
        assert!(s
            .ingest(batch(base, 0))
            .unwrap_err()
            .contains("reorder window"));
        assert!(s
            .ingest(batch(base.wrapping_add(255), 5100))
            .unwrap_err()
            .contains("duplicate"));
        assert!(times(&s).windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn distant_sequence_jump_keeps_retired_gaps_without_accepting_stale_data() {
        let mut s = Session::new(10);
        s.ingest(batch(0, 0)).unwrap();
        s.ingest(batch(1_000_000, 100)).unwrap();
        assert_eq!(s.gaps, 999_999);
        s.ingest(batch(999_999, 80)).unwrap();
        assert_eq!(s.gaps, 999_998);
        assert!(s.ingest(batch(1, 20)).is_err());
        assert_eq!(s.received_samples, 6);
    }

    #[test]
    fn pending_gaps_and_seen_batches_move_with_the_reorder_window() {
        let mut s = Session::new(10);
        s.ingest(batch(0, 0)).unwrap();
        s.ingest(batch(100, 2000)).unwrap();
        s.ingest(batch(164, 3280)).unwrap();
        assert_eq!(s.gaps, 162);
        s.ingest(batch(40, 800)).unwrap();
        s.ingest(batch(101, 2020)).unwrap();
        assert_eq!(s.gaps, 160);
        s.ingest(batch(200, 4000)).unwrap();
        assert_eq!(s.gaps, 195);
        assert!(s
            .ingest(batch(100, 2000))
            .unwrap_err()
            .contains("duplicate"));
        assert!(s.ingest(batch(0, 0)).unwrap_err().contains("duplicate"));
        s.ingest(batch(436, 8720)).unwrap();
        assert_eq!(s.gaps, 430);
        s.ingest(batch(181, 3620)).unwrap();
        assert_eq!(s.gaps, 429);
        assert!(s
            .ingest(batch(180, 3600))
            .unwrap_err()
            .contains("reorder window"));
    }

    #[test]
    fn intentional_drops_are_counted_without_false_gaps_or_stored_samples() {
        let mut s = Session::new(10);
        s.ingest(batch(0, 0)).unwrap();
        s.skip_native(&batch(1, 20)).unwrap();
        s.apply(&RecordEvent::SkippedNative {
            channel_id: 7,
            sequence: 2,
            count: 2,
        })
        .unwrap();
        s.ingest(batch(3, 60)).unwrap();
        assert_eq!(times(&s), vec![0, 10, 60, 70]);
        assert_eq!(s.gaps, 0);
        assert_eq!(s.received_samples, 4);
        assert_eq!(s.dropped_samples, 4);
        assert!(s.skip_native(&batch(2, 40)).is_err());
        assert_eq!(s.dropped_samples, 4);
        assert!(s.skip_batch(7, 4, 0).is_err());
        assert!(s
            .skip_batch(7, 4, serialrender_protocol::MAX_SAMPLES as u16 + 1)
            .is_err());
        s.skip_batch(7, 4, 256).unwrap();
        assert_eq!(s.dropped_samples, 260);
        s.skip_native(&Message::Subscription {
            channel_id: 7,
            enabled: false,
        })
        .unwrap();
        assert_eq!(s.channels[&7].enabled, Some(false));
    }

    #[test]
    fn dense_samples_and_full_size_pause_markers_round_trip_recording() {
        let count = serialrender_protocol::MAX_SAMPLES;
        assert_eq!(count, 1024);
        let extremes = [
            f32::MAX,
            f32::MIN,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            -0.0,
            1.2345679,
        ];
        let values: Vec<_> = (0..count)
            .map(|index| extremes[index % extremes.len()])
            .collect();
        let sample = |sequence, start_us| {
            RecordEvent::Device(Message::Samples {
                sequence,
                channel_id: 7,
                start_us,
                interval_us: 1,
                values: values.clone(),
            })
        };
        let events = [
            sample(0, 1000),
            RecordEvent::SkippedNative {
                channel_id: 7,
                sequence: 1,
                count: count as u16,
            },
            sample(2, 1000 + 2 * count as u64),
        ];
        let mut live = Session::new(2 * count);
        let mut bytes = Vec::new();
        let mut recorder = Recorder::new(&mut bytes).unwrap();
        for event in &events {
            live.apply(event).unwrap();
            recorder.record_event(event).unwrap();
        }
        recorder.flush().unwrap();
        let mut replayed = Session::new(2 * count);
        let mut replayed_events = Vec::new();
        replay_events(bytes.as_slice(), |event| {
            replayed.apply(&event)?;
            replayed_events.push(event);
            Ok(())
        })
        .unwrap();
        assert_eq!(replayed_events, events);
        assert_eq!(replayed.received_samples, (2 * count) as u64);
        assert_eq!(replayed.dropped_samples, count as u64);
        assert_eq!(replayed.gaps, 0);
        assert_eq!(replayed.channels[&7].samples.len(), 2 * count);
        assert_eq!(times(&replayed), times(&live));
        for (index, sample) in replayed.channels[&7].samples.iter().enumerate() {
            assert_eq!(
                sample.value.to_bits(),
                f64::from(values[index % count]).to_bits()
            );
        }
        let mut dropped = Session::new(1);
        if let RecordEvent::Device(message) = &events[0] {
            dropped.skip_native(message).unwrap();
        }
        assert_eq!(dropped.dropped_samples, count as u64);
        assert!(dropped.channels[&7].samples.is_empty());
    }

    #[test]
    fn transfer_state_seeds_recordings_and_resets_only_with_device_identity() {
        let transfer = Message::Transfer {
            max_samples: serialrender_protocol::MAX_SAMPLES as u16,
            compression_supported: true,
            compression_enabled: true,
        };
        let hello = |session_id| Message::Hello {
            session_id,
            name: "Dense device".into(),
        };
        let mut live = Session::new(1);
        live.ingest(transfer.clone()).unwrap();
        live.ingest(hello(9)).unwrap();
        assert_eq!(live.transfer, Some(transfer.clone()));
        let snapshot = live.snapshot_events();
        assert_eq!(
            snapshot,
            [
                RecordEvent::Device(hello(9)),
                RecordEvent::Device(transfer.clone())
            ]
        );
        let mut replayed = Session::new(1);
        for event in snapshot {
            replayed.apply(&event).unwrap();
        }
        assert_eq!(replayed.transfer, Some(transfer.clone()));
        replayed.clear_history();
        assert_eq!(replayed.transfer, Some(transfer.clone()));
        replayed.ingest(hello(9)).unwrap();
        assert_eq!(replayed.transfer, Some(transfer));
        replayed.ingest(hello(10)).unwrap();
        assert_eq!(replayed.transfer, None);
    }

    #[test]
    fn history_clear_preserves_dedup_without_subtracting_preclear_gaps() {
        let mut s = Session::new(10);
        s.ingest(batch(0, 0)).unwrap();
        s.ingest(batch(2, 40)).unwrap();
        s.skip_batch(7, 3, 2).unwrap();
        s.clear_history();
        assert_eq!(s.gaps, 0);
        assert_eq!(s.dropped_samples, 0);
        assert_eq!(s.reordered_batches, 0);
        assert!(s.ingest(batch(2, 40)).is_err());
        s.ingest(batch(5, 100)).unwrap();
        assert_eq!(s.gaps, 1);
        s.ingest(batch(1, 20)).unwrap();
        assert_eq!(s.gaps, 1);
        s.skip_batch(7, 4, 2).unwrap();
        assert_eq!(s.gaps, 0);
    }

    #[test]
    fn subscriptions_wait_for_discovery_and_survive_recording_seed() {
        let mut s = Session::new(10);
        s.ingest(Message::Subscription {
            channel_id: 7,
            enabled: false,
        })
        .unwrap();
        assert!(s.channels.is_empty());
        let mut restored = Session::new(10);
        for event in s.snapshot_events() {
            restored.apply(&event).unwrap();
        }
        restored.ingest(batch(0, 0)).unwrap();
        assert_eq!(restored.channels[&7].enabled, Some(false));
        s.ingest(Message::Channel {
            id: 7,
            name: "Voltage".into(),
            unit: "V".into(),
        })
        .unwrap();
        assert_eq!(s.channels[&7].enabled, Some(false));
        s.ingest(Message::Subscription {
            channel_id: 7,
            enabled: true,
        })
        .unwrap();
        let snapshot = s.snapshot_events();
        assert!(matches!(
            snapshot[0],
            RecordEvent::Device(Message::Channel { .. })
        ));
        assert_eq!(
            snapshot[1],
            RecordEvent::Device(Message::Subscription {
                channel_id: 7,
                enabled: true
            })
        );
        s.ingest(Message::Hello {
            session_id: 1,
            name: "board".into(),
        })
        .unwrap();
        s.ingest(Message::Hello {
            session_id: 2,
            name: "board".into(),
        })
        .unwrap();
        assert!(s.channels.is_empty());
        s.ingest(batch(0, 0)).unwrap();
        assert_eq!(s.channels[&7].enabled, None);
    }

    #[test]
    fn subscription_capacity_does_not_create_unbounded_unknown_ids() {
        let mut s = Session::new(1);
        for channel_id in 0..MAX_CHANNELS as u16 {
            s.ingest(Message::Subscription {
                channel_id,
                enabled: true,
            })
            .unwrap();
        }
        assert!(s
            .ingest(Message::Subscription {
                channel_id: 999,
                enabled: true
            })
            .is_err());
        s.ingest(batch(0, 0)).unwrap();
        assert_eq!(s.channels.len(), 1);
        assert_eq!(s.channels[&7].enabled, Some(true));
    }
}
