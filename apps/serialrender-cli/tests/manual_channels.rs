use serialrender_core::{ChannelDefinition, ChannelProfile, ChannelSource, RecordEvent, Recorder};
use serialrender_protocol::Message;
use std::fs::{self, OpenOptions};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn replay_csv(events: &[RecordEvent]) -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.artifacts/cli-tests")
        .join(format!("manual-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let input = directory.join("capture.sr.jsonl");
    let csv = directory.join("export.csv");
    {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&input)
            .unwrap();
        let mut recorder = Recorder::new(file).unwrap();
        for event in events {
            recorder.record_event(event).unwrap();
        }
        recorder.flush().unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_serialrender"))
        .arg("replay")
        .arg(&input)
        .arg("--csv")
        .arg(&csv)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "replay failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&csv).unwrap();
    fs::remove_file(csv).unwrap();
    fs::remove_file(input).unwrap();
    fs::remove_dir(directory).unwrap();
    text
}

#[test]
fn native_manual_names_survive_late_metadata_and_profile_changes_in_cli_export() {
    let mut profile = ChannelProfile {
        auto_discover: false,
        channels: vec![ChannelDefinition {
            source: ChannelSource::Native { channel_id: 7 },
            name: "Input voltage".into(),
            unit: "V".into(),
            enabled: true,
        }],
    };
    let initial = RecordEvent::ChannelProfile(profile.clone());
    profile.channels[0].name = "Renamed input".into();
    let sample = |id, sequence, start_us, values| {
        RecordEvent::Device(Message::Samples {
            channel_id: id,
            sequence,
            start_us,
            interval_us: 10,
            values,
        })
    };
    let events = vec![
        initial,
        sample(7, 0, 100, vec![1.0, 2.0]),
        RecordEvent::Device(Message::Hello {
            session_id: 42,
            name: "Board".into(),
        }),
        RecordEvent::Device(Message::Channel {
            id: 7,
            name: "Wire label".into(),
            unit: "raw".into(),
        }),
        sample(8, 0, 100, vec![999.0]),
        RecordEvent::ChannelProfile(profile),
        sample(7, 1, 200, vec![3.0]),
    ];
    let csv = replay_csv(&events);
    assert_eq!(csv.lines().count(), 4);
    assert!(csv.contains("\"Input voltage\",\"V\",100,1"));
    assert!(csv.contains("\"Renamed input\",\"V\",200,3"));
    assert!(!csv.contains("Wire label") && !csv.contains("999"));
}

#[test]
fn manually_named_property_is_exported_by_its_original_binding() {
    let profile = ChannelProfile {
        auto_discover: false,
        channels: vec![ChannelDefinition {
            source: ChannelSource::Property {
                property: "env[1]".into(),
            },
            name: "Room pressure".into(),
            unit: "Pa".into(),
            enabled: true,
        }],
    };
    let csv = replay_csv(&[
        RecordEvent::ChannelProfile(profile),
        RecordEvent::Observed {
            time_us: 100,
            values: vec![
                ("env[0]".into(), 25.0),
                ("env[1]".into(), 101325.125),
                ("env[2]".into(), 90.0),
            ],
        },
        RecordEvent::Observed {
            time_us: 200,
            values: vec![("env[1]".into(), 101326.25)],
        },
    ]);
    assert_eq!(csv.lines().count(), 3);
    assert!(csv
        .lines()
        .skip(1)
        .all(|line| line.starts_with("host_arrival,")));
    assert!(csv.contains("\"Room pressure\",\"Pa\",100,101325.125"));
    assert!(!csv.contains("env[0]") && !csv.contains("env[1]") && !csv.contains("env[2]"));
}
