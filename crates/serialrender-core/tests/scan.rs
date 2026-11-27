use serialrender_core::scan::{GateMetric, ScanBuffer, ScanConfig, MAX_SCAN_SAMPLES};

fn config() -> ScanConfig {
    ScanConfig {
        origin_us: 100,
        sample_interval_us: 10,
        samples_per_trace: 4,
        trace_period_us: 40,
        columns: 2,
        rows: 2,
        gate_start: 0,
        gate_end: 4,
        ..ScanConfig::default()
    }
}

#[test]
fn timestamp_mapping_does_not_depend_on_packet_segmentation() {
    let values: Vec<_> = (0..16).map(|value| value as f32).collect();
    let mut whole = ScanBuffer::new(config()).unwrap();
    whole.ingest(100, 10, &values).unwrap();
    let mut split = ScanBuffer::new(config()).unwrap();
    for (start, end) in [(0, 3), (3, 9), (9, 10), (10, 16)] {
        split
            .ingest(100 + start as u64 * 10, 10, &values[start..end])
            .unwrap();
    }
    assert_eq!(split.traces, whole.traces);
    assert_eq!(split.frame_index, Some(0));
    assert_eq!(split.sample_count(), 16);
    assert_eq!(
        split.latest_trace(),
        Some((3, &[Some(12.0), Some(13.0), Some(14.0), Some(15.0)][..]))
    );
}

#[test]
fn holes_do_not_shift_later_traces_and_late_samples_fill_the_original_slots() {
    let mut scan = ScanBuffer::new(config()).unwrap();
    scan.ingest(100, 10, &[1.0, 2.0]).unwrap();
    // Missing/paused samples at120,130,140 retain their places.
    scan.ingest(150, 10, &[6.0, 7.0, 8.0]).unwrap();
    assert_eq!(scan.traces[&0], vec![Some(1.0), Some(2.0), None, None]);
    assert_eq!(scan.traces[&1], vec![None, Some(6.0), Some(7.0), Some(8.0)]);
    assert_eq!(scan.gate_value(0), None);
    assert_eq!(scan.gate_value(1), None);
    scan.ingest(120, 10, &[3.0, 4.0, 5.0]).unwrap();
    assert_eq!(scan.sample_count(), 8);
    assert_eq!(scan.gate_value(0), Some(4.0));
    assert_eq!(scan.gate_value(1), Some(8.0));
    scan.ingest(120, 10, &[3.0, 4.0, 5.0]).unwrap();
    assert_eq!(scan.sample_count(), 8);
    assert_eq!(scan.ignored.duplicates, 3);
}

#[test]
fn new_frames_clear_old_values_and_late_old_frames_cannot_mix_in() {
    let mut scan = ScanBuffer::new(config()).unwrap();
    scan.ingest(240, 10, &[14.0, 15.0, 16.0, 17.0]).unwrap();
    assert_eq!(scan.frame_index, Some(1));
    assert_eq!(scan.traces.len(), 1);
    assert_eq!(scan.traces[&0], vec![Some(16.0), Some(17.0), None, None]);
    scan.ingest(100, 10, &[1.0, 2.0]).unwrap();
    assert_eq!(scan.frame_index, Some(1));
    assert_eq!(scan.sample_count(), 2);
    assert_eq!(scan.ignored.older_frame, 2);
    scan.ingest(600, 0, &[60.0]).unwrap();
    assert_eq!(scan.frame_index, Some(3));
    assert_eq!(scan.sample_count(), 1);
    assert_eq!(scan.traces[&0], vec![None, None, Some(60.0), None]);
}

#[test]
fn origin_off_grid_and_idle_samples_are_distinct_from_empty_scan_cells() {
    let mut setup = config();
    setup.trace_period_us = 70;
    let mut scan = ScanBuffer::new(setup).unwrap();
    scan.ingest(90, 0, &[9.0]).unwrap();
    scan.ingest(101, 0, &[1.0]).unwrap();
    scan.ingest(140, 10, &[4.0, 5.0, 6.0]).unwrap();
    assert!(scan.traces.is_empty());
    assert_eq!(scan.frame_index, None);
    assert_eq!(scan.ignored.before_origin, 1);
    assert_eq!(scan.ignored.off_grid, 1);
    assert_eq!(scan.ignored.idle, 3);
    scan.ingest(170, 10, &[7.0, 8.0]).unwrap();
    assert!(!scan.traces.contains_key(&0));
    assert_eq!(scan.traces[&1], vec![Some(7.0), Some(8.0), None, None]);
}

#[test]
fn invalid_or_conflicting_batches_leave_all_state_unchanged() {
    let mut scan = ScanBuffer::new(config()).unwrap();
    scan.ingest(100, 10, &[1.0, 2.0, 3.0, 4.0]).unwrap();
    let traces = scan.traces.clone();
    let ignored = scan.ignored;
    for (start, interval, values) in [
        (90, 10, vec![0.0, 1.0, 99.0]), // conflict after an ignored value
        (130, 10, vec![f32::INFINITY]),
        (260, 10, vec![5.0, f32::NAN]), // nonfinite after candidate newframe
        (u64::MAX, 10, vec![1.0, 2.0]),
        (140, 0, vec![1.0, 2.0]),
        (140, 20, vec![1.0, 2.0]),
        (140, 10, vec![]),
    ] {
        assert!(scan.ingest(start, interval, &values).is_err());
        assert_eq!(scan.traces, traces);
        assert_eq!(scan.frame_index, Some(0));
        assert_eq!(scan.ignored, ignored);
    }
}

#[test]
fn gate_metrics_use_only_complete_gates_and_preserve_first_peak_time() {
    let mut scan = ScanBuffer::new(config()).unwrap();
    scan.config.gate_start = 1;
    scan.ingest(100, 10, &[99.0, -3.0, 4.0, -4.0]).unwrap();
    assert_eq!(scan.gate_value(0), Some(4.0));
    scan.config.metric = GateMetric::MeanAbs;
    assert!((scan.gate_value(0).unwrap() - 11.0 / 3.0).abs() < 1e-12);
    scan.config.metric = GateMetric::Rms;
    assert!((scan.gate_value(0).unwrap() - (41.0_f64 / 3.0).sqrt()).abs() < 1e-12);
    scan.config.metric = GateMetric::PeakTimeUs;
    assert_eq!(scan.gate_value(0), Some(20.0));
    scan.ingest(140, 10, &[0.0, 0.0, 0.0, 0.0]).unwrap();
    assert_eq!(scan.gate_value(1), Some(10.0));
    assert_eq!(scan.gate_value(2), None);

    // Exercise the f64 representation directly: gates must not overflow sums
    // or squares even when values exceed the current f32 native wire range.
    scan.traces.insert(2, vec![Some(f64::MAX); 4]);
    for metric in [GateMetric::PeakAbs, GateMetric::Rms, GateMetric::MeanAbs] {
        scan.config.metric = metric;
        assert_eq!(scan.gate_value(2), Some(f64::MAX));
    }
}

#[test]
fn configuration_limits_bound_memory_and_serpentine_coordinates_are_stable() {
    let mut setup = ScanConfig {
        samples_per_trace: 4096,
        sample_interval_us: 1,
        trace_period_us: 4096,
        columns: 256,
        rows: 1,
        gate_end: 4096,
        ..ScanConfig::default()
    };
    assert_eq!(
        setup.samples_per_trace * setup.columns * setup.rows,
        MAX_SCAN_SAMPLES
    );
    setup.validate().unwrap();
    setup.rows = 2;
    assert!(setup.validate().is_err());
    for invalid in [
        ScanConfig {
            samples_per_trace: 1,
            ..config()
        },
        ScanConfig {
            samples_per_trace: 4097,
            ..config()
        },
        ScanConfig {
            sample_interval_us: 0,
            ..config()
        },
        ScanConfig {
            trace_period_us: 39,
            ..config()
        },
        ScanConfig {
            columns: 0,
            ..config()
        },
        ScanConfig {
            rows: 257,
            ..config()
        },
        ScanConfig {
            gate_start: 4,
            ..config()
        },
        ScanConfig {
            gate_end: 5,
            ..config()
        },
        ScanConfig {
            columns: usize::MAX,
            rows: usize::MAX,
            ..config()
        },
    ] {
        assert!(ScanBuffer::new(invalid).is_err());
    }
    let setup = ScanConfig {
        columns: 3,
        rows: 2,
        serpentine: true,
        ..config()
    };
    assert_eq!(
        (0..6)
            .map(|index| setup.position(index))
            .collect::<Vec<_>>(),
        vec![(0, 0), (1, 0), (2, 0), (2, 1), (1, 1), (0, 1)]
    );
}

#[test]
fn clearing_reanchors_mapping_without_changing_the_selected_configuration() {
    let mut scan = ScanBuffer::new(config()).unwrap();
    scan.ingest(100, 10, &[1.0, 2.0]).unwrap();
    scan.config.origin_us = 1000;
    assert!(scan.ingest(1000, 10, &[1.0, 2.0]).is_err());
    scan.clear();
    assert!(scan.traces.is_empty());
    assert_eq!(scan.frame_index, None);
    assert_eq!(scan.config.origin_us, 1000);
    scan.ingest(1000, 10, &[3.0, 4.0]).unwrap();
    assert_eq!(scan.traces[&0], vec![Some(3.0), Some(4.0), None, None]);
}

#[test]
fn extreme_timestamp_and_period_values_do_not_overflow_frame_mapping() {
    let mut setup = config();
    setup.origin_us = u64::MAX - 30;
    let mut scan = ScanBuffer::new(setup).unwrap();
    scan.ingest(u64::MAX - 30, 10, &[1.0, 2.0, 3.0, 4.0])
        .unwrap();
    assert_eq!(scan.sample_count(), 4);
    assert_eq!(scan.gate_value(0), Some(4.0));

    let setup = ScanConfig {
        origin_us: 0,
        trace_period_us: u64::MAX,
        ..config()
    };
    let mut scan = ScanBuffer::new(setup).unwrap();
    scan.ingest(u64::MAX, 0, &[7.0]).unwrap();
    assert_eq!(scan.frame_index, Some(0));
    assert_eq!(scan.traces[&1][0], Some(7.0));
}

#[test]
fn scan_configuration_json_round_trips_and_rejects_unknown_fields() {
    let setup = config();
    let json = serde_json::to_string(&setup).unwrap();
    assert_eq!(serde_json::from_str::<ScanConfig>(&json).unwrap(), setup);
    let invalid = json.replacen('{', "{\"unexpected\":true,", 1);
    assert!(serde_json::from_str::<ScanConfig>(&invalid).is_err());
}
