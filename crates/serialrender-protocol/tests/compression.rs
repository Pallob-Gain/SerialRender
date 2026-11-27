use serialrender_protocol::{
    decode, encode, encode_with_compression, validate, Message, ProtocolError, MAX_SAMPLES,
};

// Four consecutive binary32 words: 3f800000, 3f800001, 3f800003, 3f800000.
// The first word is literal; XOR differences are exactly 1, 2, 3.
const COMPRESSED: &[u8] = &[
    1, 5, 7, 0, 0, 0, 0x34, 0x12, 0xe8, 3, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 4, 0, 1, 0, 0, 0x80,
    0x3f, 1, 2, 3,
];
const TRANSFER: &[u8] = &[1, 6, 0, 4, 1, 1];

fn message(values: Vec<f32>) -> Message {
    Message::Samples {
        sequence: 7,
        channel_id: 0x1234,
        start_us: 1000,
        interval_us: 10,
        values,
    }
}

fn bits(message: &Message) -> Vec<u32> {
    match message {
        Message::Samples { values, .. } => values.iter().map(|v| v.to_bits()).collect(),
        _ => panic!("expected samples"),
    }
}

#[test]
fn fixed_compressed_fixture_preserves_ieee_words_and_metadata() {
    let expected = message(
        [0x3f800000, 0x3f800001, 0x3f800003, 0x3f800000]
            .map(f32::from_bits)
            .to_vec(),
    );
    let decoded = decode(COMPRESSED).unwrap();
    assert_eq!(decoded, expected);
    assert_eq!(bits(&decoded), bits(&expected));
    assert_eq!(
        encode_with_compression(&expected, true).unwrap(),
        COMPRESSED
    );
    assert_eq!(
        encode_with_compression(&expected, false).unwrap(),
        encode(&expected).unwrap()
    );
    for prefix in 0..COMPRESSED.len() {
        assert_eq!(decode(&COMPRESSED[..prefix]), Err(ProtocolError::Truncated));
    }
    let mut trailing = COMPRESSED.to_vec();
    trailing.push(0);
    assert_eq!(decode(&trailing), Err(ProtocolError::TrailingBytes(1)));
}

#[test]
fn transfer_state_has_a_fixed_strict_contract() {
    let transfer = Message::Transfer {
        max_samples: 1024,
        compression_supported: true,
        compression_enabled: true,
    };
    assert_eq!(encode(&transfer).unwrap(), TRANSFER);
    assert_eq!(encode_with_compression(&transfer, true).unwrap(), TRANSFER);
    assert_eq!(decode(TRANSFER).unwrap(), transfer);
    for prefix in 0..TRANSFER.len() {
        assert_eq!(decode(&TRANSFER[..prefix]), Err(ProtocolError::Truncated));
    }
    assert_eq!(
        decode(&[1, 6, 0, 4, 0, 1]),
        Err(ProtocolError::InvalidTransferState)
    );
    for offset in [4, 5] {
        let mut invalid = TRANSFER.to_vec();
        invalid[offset] = 2;
        assert_eq!(decode(&invalid), Err(ProtocolError::InvalidTransferState));
    }
    for count in [0, MAX_SAMPLES + 1] {
        let transfer = Message::Transfer {
            max_samples: count as u16,
            compression_supported: true,
            compression_enabled: false,
        };
        assert_eq!(
            validate(&transfer),
            Err(ProtocolError::InvalidSampleCount(count))
        );
        assert_eq!(
            encode(&transfer),
            Err(ProtocolError::InvalidSampleCount(count))
        );
    }
    let unsupported = Message::Transfer {
        max_samples: 256,
        compression_supported: false,
        compression_enabled: true,
    };
    assert_eq!(
        validate(&unsupported),
        Err(ProtocolError::InvalidTransferState)
    );
    let mut trailing = TRANSFER.to_vec();
    trailing.push(0);
    assert_eq!(decode(&trailing), Err(ProtocolError::TrailingBytes(1)));
}

#[test]
fn malformed_compression_is_rejected_without_unbounded_expansion() {
    let mut invalid = COMPRESSED.to_vec();
    invalid[22] = 99;
    assert_eq!(decode(&invalid), Err(ProtocolError::UnsupportedCodec(99)));
    for count in [0, MAX_SAMPLES as u16 + 1, u16::MAX] {
        invalid = COMPRESSED.to_vec();
        invalid[20..22].copy_from_slice(&count.to_le_bytes());
        assert_eq!(
            decode(&invalid),
            Err(ProtocolError::InvalidSampleCount(usize::from(count)))
        );
    }
    // Decode exactly one varint; continuation overflow and noncanonical zero
    // extension must fail even when the represented low bits would fit u32.
    for varint in [
        &[0x80, 0x00][..],
        &[0x81, 0x00],
        &[0x80, 0x80, 0x80, 0x80, 0x10],
        &[0xff, 0xff, 0xff, 0xff, 0x80],
        &[0x80, 0x80, 0x80, 0x80, 0x80, 0],
    ] {
        invalid = COMPRESSED[..27].to_vec();
        invalid[20..22].copy_from_slice(&2_u16.to_le_bytes());
        invalid.extend_from_slice(varint);
        assert_eq!(decode(&invalid), Err(ProtocolError::InvalidVarint));
    }
    for prefix in 1..5 {
        invalid = COMPRESSED[..27].to_vec();
        invalid[20..22].copy_from_slice(&2_u16.to_le_bytes());
        invalid.extend_from_slice(&[0x80; 4][..prefix]);
        assert_eq!(decode(&invalid), Err(ProtocolError::Truncated));
    }
    for value in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        invalid = COMPRESSED.to_vec();
        invalid[23..27].copy_from_slice(&value.to_le_bytes());
        assert_eq!(decode(&invalid), Err(ProtocolError::NonFiniteSample));
        assert_eq!(
            encode_with_compression(&message(vec![value; 16]), true),
            Err(ProtocolError::NonFiniteSample)
        );
    }
    // A finite literal followed by a canonical XOR producing infinity.
    invalid = COMPRESSED[..27].to_vec();
    invalid[20..22].copy_from_slice(&2_u16.to_le_bytes());
    invalid[23..27].fill(0);
    invalid.extend_from_slice(&[0x80, 0x80, 0x80, 0xfc, 0x07]);
    assert_eq!(decode(&invalid), Err(ProtocolError::NonFiniteSample));
}

#[test]
fn signed_zero_and_subnormals_survive_five_byte_xors_exactly() {
    let mut fixture = COMPRESSED[..23].to_vec();
    fixture[20..22].copy_from_slice(&4_u16.to_le_bytes());
    fixture.extend_from_slice(&[0, 0, 0, 0]);
    fixture.extend_from_slice(&[0x80, 0x80, 0x80, 0x80, 0x08]);
    fixture.extend_from_slice(&[0x80, 0x80, 0x80, 0x80, 0x08]);
    fixture.push(1);
    assert_eq!(bits(&decode(&fixture).unwrap()), [0, 0x80000000, 0, 1]);
    let original = message(vec![-0.0; MAX_SAMPLES]);
    let encoded = encode_with_compression(&original, true).unwrap();
    assert_eq!(encoded[1], 5);
    assert_eq!(bits(&decode(&encoded).unwrap()), bits(&original));
}

#[test]
fn adaptive_encoding_never_expands_raw_payload_and_requires_minimum_saving() {
    for count in [1, 2, 3, 4, 10, 64, 256, MAX_SAMPLES] {
        let constant = message(vec![1.0; count]);
        let raw = encode(&constant).unwrap();
        let adaptive = encode_with_compression(&constant, true).unwrap();
        assert!(adaptive.len() <= raw.len());
        if adaptive[1] == 5 {
            assert!(raw.len() - adaptive.len() >= 8.max(raw.len().div_ceil(20)));
        } else {
            assert_eq!(adaptive, raw);
        }
        assert_eq!(bits(&decode(&adaptive).unwrap()), bits(&constant));
    }
    let noisy = message(
        (0..MAX_SAMPLES)
            .map(|i| if i % 2 == 0 { f32::MIN } else { f32::MAX })
            .collect(),
    );
    let raw = encode(&noisy).unwrap();
    assert_eq!(encode_with_compression(&noisy, true).unwrap(), raw);
}

#[test]
fn bounded_random_finite_words_and_compressible_words_round_trip_bitwise() {
    let mut rng = 0x1234_5678_u32;
    for iteration in 0..64 {
        let mut values = Vec::with_capacity(MAX_SAMPLES);
        while values.len() < MAX_SAMPLES {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            let word = if iteration % 2 == 0 {
                rng
            } else {
                0x3f800000 | (rng & 0x7f)
            };
            let value = f32::from_bits(word);
            if value.is_finite() {
                values.push(value);
            }
        }
        let original = message(values);
        let raw = encode(&original).unwrap();
        let adaptive = encode_with_compression(&original, true).unwrap();
        assert!(adaptive.len() <= raw.len());
        assert_eq!(bits(&decode(&raw).unwrap()), bits(&original));
        assert_eq!(bits(&decode(&adaptive).unwrap()), bits(&original));
    }
}
