use serialrender_protocol::{
    decode, encode, Message, ProtocolError, MAX_SAMPLES, MAX_STRING_BYTES,
};

// Handwritten fixtures: these bytes are the cross-language contract, independent
// of the encoder. The firmware implementation must produce the same payloads.
const HELLO: &[u8] = &[1, 1, 0x78, 0x56, 0x34, 0x12, 3, b'S', b'3', b'!'];
const CHANNEL: &[u8] = &[1, 2, 0x34, 0x12, 1, 1, 1, b'V', b'V'];
const SAMPLES: &[u8] = &[
    1, 3, 7, 0, 0, 0, 0x34, 0x12, 0xe8, 3, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 2, 0, 0, 0, 0x80, 0x3f,
    0, 0, 0x20, 0xc0,
];
const SUBSCRIPTION: &[u8] = &[1, 4, 0x34, 0x12, 1];

fn sample_message() -> Message {
    Message::Samples {
        sequence: 7,
        channel_id: 0x1234,
        start_us: 1000,
        interval_us: 10,
        values: vec![1.0, -2.5],
    }
}

#[test]
fn fixed_payloads_match_the_wire_contract() {
    for (message, expected) in [
        (
            Message::Hello {
                session_id: 0x1234_5678,
                name: "S3!".into(),
            },
            HELLO,
        ),
        (
            Message::Channel {
                id: 0x1234,
                name: "V".into(),
                unit: "V".into(),
            },
            CHANNEL,
        ),
        (sample_message(), SAMPLES),
        (
            Message::Subscription {
                channel_id: 0x1234,
                enabled: true,
            },
            SUBSCRIPTION,
        ),
    ] {
        assert_eq!(decode(expected).unwrap(), message);
        assert_eq!(encode(&message).unwrap(), expected);
    }
}

#[test]
fn every_truncated_fixture_is_rejected() {
    for fixture in [HELLO, CHANNEL, SAMPLES, SUBSCRIPTION] {
        for len in 0..fixture.len() {
            assert_eq!(decode(&fixture[..len]), Err(ProtocolError::Truncated));
        }
        let mut trailing = fixture.to_vec();
        trailing.push(0);
        assert_eq!(decode(&trailing), Err(ProtocolError::TrailingBytes(1)));
    }
}

#[test]
fn subscription_state_is_a_strict_boolean() {
    let disabled = Message::Subscription {
        channel_id: u16::MAX,
        enabled: false,
    };
    assert_eq!(encode(&disabled).unwrap(), [1, 4, 255, 255, 0]);
    assert_eq!(decode(&[1, 4, 255, 255, 0]).unwrap(), disabled);
    for state in [2, 255] {
        assert_eq!(
            decode(&[1, 4, 0, 0, state]),
            Err(ProtocolError::InvalidSubscriptionState(state))
        );
    }
}

#[test]
fn unsupported_versions_kinds_and_types_are_rejected() {
    assert_eq!(decode(&[2, 1]), Err(ProtocolError::UnsupportedVersion(2)));
    assert_eq!(decode(&[1, 99]), Err(ProtocolError::UnknownKind(99)));
    let mut channel = CHANNEL.to_vec();
    channel[4] = 99;
    assert_eq!(
        decode(&channel),
        Err(ProtocolError::UnsupportedSampleType(99))
    );
}

#[test]
fn string_limits_count_utf8_bytes() {
    let message = Message::Hello {
        session_id: 1,
        name: "x".repeat(MAX_STRING_BYTES),
    };
    assert_eq!(decode(&encode(&message).unwrap()).unwrap(), message);
    let too_long = Message::Hello {
        session_id: 1,
        name: "é".repeat(32),
    };
    assert_eq!(encode(&too_long), Err(ProtocolError::StringTooLong(64)));
    let mut invalid_utf8 = HELLO.to_vec();
    invalid_utf8[7] = 0xff;
    assert_eq!(decode(&invalid_utf8), Err(ProtocolError::InvalidUtf8));
    let mut invalid_length = HELLO.to_vec();
    invalid_length[6] = 64;
    assert_eq!(
        decode(&invalid_length),
        Err(ProtocolError::StringTooLong(64))
    );
}

#[test]
fn malformed_sample_counts_and_nonfinite_values_are_rejected() {
    for count in [0_u16, MAX_SAMPLES as u16 + 1, u16::MAX] {
        let mut bytes = SAMPLES.to_vec();
        bytes[20..22].copy_from_slice(&count.to_le_bytes());
        assert_eq!(
            decode(&bytes),
            Err(ProtocolError::InvalidSampleCount(usize::from(count)))
        );
    }
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut bytes = SAMPLES.to_vec();
        bytes[22..26].copy_from_slice(&value.to_le_bytes());
        assert_eq!(decode(&bytes), Err(ProtocolError::NonFiniteSample));
        let message = Message::Samples {
            sequence: 0,
            channel_id: 0,
            start_us: 0,
            interval_us: 1,
            values: vec![value],
        };
        assert_eq!(encode(&message), Err(ProtocolError::NonFiniteSample));
    }
}

#[test]
fn sample_count_and_timestamp_boundaries_are_checked() {
    let message = Message::Samples {
        sequence: u32::MAX,
        channel_id: u16::MAX,
        start_us: 1,
        interval_us: u32::MAX,
        values: vec![f32::MAX; MAX_SAMPLES],
    };
    assert_eq!(decode(&encode(&message).unwrap()).unwrap(), message);

    for count in [0, MAX_SAMPLES + 1] {
        let message = Message::Samples {
            sequence: 0,
            channel_id: 0,
            start_us: 0,
            interval_us: 1,
            values: vec![0.0; count],
        };
        assert_eq!(
            encode(&message),
            Err(ProtocolError::InvalidSampleCount(count))
        );
    }
    let mut overflowing = SAMPLES.to_vec();
    overflowing[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(decode(&overflowing), Err(ProtocolError::TimestampOverflow));

    let mut zero_interval = SAMPLES.to_vec();
    zero_interval[16..20].fill(0);
    assert_eq!(
        decode(&zero_interval),
        Err(ProtocolError::InvalidSampleInterval)
    );

    let mut invalid_interval = sample_message();
    if let Message::Samples { interval_us, .. } = &mut invalid_interval {
        *interval_us = 0;
    }
    assert_eq!(
        encode(&invalid_interval),
        Err(ProtocolError::InvalidSampleInterval)
    );

    let last_timestamp = Message::Samples {
        sequence: 0,
        channel_id: 0,
        start_us: u64::MAX,
        interval_us: u32::MAX,
        values: vec![0.0],
    };
    assert_eq!(
        decode(&encode(&last_timestamp).unwrap()).unwrap(),
        last_timestamp
    );
}
