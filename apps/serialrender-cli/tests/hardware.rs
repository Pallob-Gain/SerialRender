//! Opt-in test for the supplied three-channel ESP32-S3 example.
//! SERIALRENDER_TEST_PORT=COM36 cargo test -p serialrender-cli --test hardware -- --ignored --nocapture
use serialrender_core::Session;
use serialrender_protocol::Message;
use serialrender_transport::{Command, Config, Connection, Event};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn event(connection: &Connection, session: &mut Session, paused: bool) -> Option<Message> {
    match connection.events.recv_timeout(Duration::from_millis(50)) {
        Ok(Event::Message(message)) => {
            if paused && matches!(message, Message::Samples { .. }) {
                session.skip_native(&message).unwrap();
            } else {
                session.ingest(message.clone()).unwrap();
            }
            Some(message)
        }
        Ok(Event::Diagnostic(text)) => panic!("unexpected device diagnostic: {text}"),
        Ok(Event::Disconnected(text)) => panic!("device disconnected: {text}"),
        Ok(Event::Observed { .. }) => panic!("expected native SerialRender example"),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
        Err(error) => panic!("serial worker stopped: {error}"),
    }
}

fn acknowledge(connection: &Connection, session: &mut Session, ids: &[u16], enabled: bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut pending = ids.to_vec();
    while !pending.is_empty() && Instant::now() < deadline {
        if let Some(Message::Subscription {
            channel_id,
            enabled: actual,
        }) = event(connection, session, false)
        {
            if actual == enabled {
                pending.retain(|id| *id != channel_id);
            }
        }
    }
    assert!(
        pending.is_empty(),
        "missing subscription acknowledgments: {pending:?}"
    );
}

fn sample_window(
    connection: &Connection,
    session: &mut Session,
    paused: bool,
) -> BTreeMap<u16, usize> {
    let deadline = Instant::now() + Duration::from_millis(800);
    let mut counts = BTreeMap::new();
    while Instant::now() < deadline {
        if let Some(Message::Samples {
            channel_id, values, ..
        }) = event(connection, session, paused)
        {
            *counts.entry(channel_id).or_insert(0) += values.len();
        }
    }
    counts
}

#[test]
#[ignore = "requires SerialRender ESP32-S3 example and exclusive serial port access"]
fn live_subscriptions_and_local_pause() {
    let port =
        std::env::var("SERIALRENDER_TEST_PORT").expect("set SERIALRENDER_TEST_PORT explicitly");
    let config = Config::new(port, 115200);
    let connection = serialrender_transport::spawn(config.clone()).unwrap();
    let mut session = Session::new(1000);
    connection
        .commands
        .send(Command::SetAllChannels(true))
        .unwrap();
    acknowledge(&connection, &mut session, &[0, 1, 2], true);
    let baseline = sample_window(&connection, &mut session, false);
    assert!(
        (0..3).all(|id| baseline.get(&id).copied().unwrap_or(0) >= 40),
        "baseline: {baseline:?}"
    );

    connection
        .commands
        .send(Command::SetChannel {
            channel_id: 1,
            enabled: false,
        })
        .unwrap();
    acknowledge(&connection, &mut session, &[1], false);
    let disabled = sample_window(&connection, &mut session, false);
    assert!(
        !disabled.contains_key(&1),
        "disabled channel still transmitted: {disabled:?}"
    );
    assert!(
        disabled.get(&0).copied().unwrap_or(0) >= 40
            && disabled.get(&2).copied().unwrap_or(0) >= 40
    );
    connection
        .commands
        .send(Command::SetChannel {
            channel_id: 1,
            enabled: true,
        })
        .unwrap();
    acknowledge(&connection, &mut session, &[1], true);
    let enabled = sample_window(&connection, &mut session, false);
    assert!(
        enabled.get(&1).copied().unwrap_or(0) >= 40,
        "reenabled channel missing"
    );

    let before_pause = session.received_samples;
    let retained: Vec<_> = session
        .channels
        .values()
        .map(|c| c.samples.back().unwrap().time_us)
        .collect();
    let paused = sample_window(&connection, &mut session, true);
    assert!(
        paused.values().sum::<usize>() >= 120,
        "board stopped streaming while host dropped samples"
    );
    assert_eq!(session.received_samples, before_pause);
    assert!(session.dropped_samples >= 120);
    assert_eq!(
        retained,
        session
            .channels
            .values()
            .map(|c| c.samples.back().unwrap().time_us)
            .collect::<Vec<_>>()
    );
    sample_window(&connection, &mut session, false);
    assert!(session.received_samples > before_pause);
    assert_eq!(
        session.gaps, 0,
        "intentional drops should not inflate packet loss"
    );

    connection
        .commands
        .send(Command::SetAllChannels(false))
        .unwrap();
    acknowledge(&connection, &mut session, &[0, 1, 2], false);
    assert!(sample_window(&connection, &mut session, false).is_empty());
    connection.commands.send(Command::Describe).unwrap();
    acknowledge(&connection, &mut session, &[0, 1, 2], false);
    connection
        .commands
        .send(Command::Text("ECH=subscription-check".into()))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut echoed = false;
    while Instant::now() < deadline && !echoed {
        match connection.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Diagnostic(text)) if text.contains("subscription-check") => echoed = true,
            Ok(Event::Message(message)) => session.ingest(message).unwrap(),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            other => panic!("unexpected command response: {other:?}"),
        }
    }
    assert!(
        echoed,
        "custom ECH command did not respond while all channels disabled"
    );
    connection
        .commands
        .send(Command::SetAllChannels(true))
        .unwrap();
    acknowledge(&connection, &mut session, &[0, 1, 2], true);
    drop(connection);

    // No Start command: disconnect must leave the device streaming.
    let connection = serialrender_transport::spawn(config).unwrap();
    let mut reconnected = Session::new(1000);
    let after_reconnect = sample_window(&connection, &mut reconnected, false);
    assert!(
        after_reconnect.values().sum::<usize>() >= 120,
        "disconnect stopped the device"
    );
    println!("COM hardware checks passed: baseline={baseline:?}, disabled={disabled:?}, paused incoming={paused:?}, dropped={}, gaps={}, custom echo, reconnect={after_reconnect:?}", session.dropped_samples, session.gaps);
}
