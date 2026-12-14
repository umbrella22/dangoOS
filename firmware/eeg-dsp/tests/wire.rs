use eeg_dsp::{
    ads1299::{self, FrameAssembler, Status, FRAME_BYTES, LSB_UV},
    recording::{Header, Segment},
    sigma::{self, Channel, ENVELOPE_SAMPLES},
};

#[test]
fn known_dout_vector_decodes_status_order_sign_and_rails() {
    let raw = [
        0xCA, 0x53, 0xCB, // 1100, LOFF_STATP=A5, LOFF_STATN=3C, GPIOD=B
        0x80, 0, 0, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 1, 0x80, 0, 1, 0x12, 0x34,
        0x56, 0xFF, 0, 0,
    ];
    let frame = ads1299::decode(&raw).unwrap();
    assert_eq!(
        frame.status,
        Status {
            lead_off_p: 0xA5,
            lead_off_n: 0x3C,
            gpio: 0xB
        }
    );
    assert_eq!(
        frame.counts,
        [-8_388_608, 8_388_607, -1, 0, 1, -8_388_607, 0x12_3456, -65_536]
    );
    assert_eq!(frame.eeg_uv(), [-187_500.0, (187_500.0 - LSB_UV) as f32]);
    assert_eq!(LSB_UV, 0.022351741790771484);
}

#[test]
fn encoder_has_known_bytes_and_clips_instead_of_wrapping() {
    let (frame, clipped) = ads1299::encode_eeg([-LSB_UV, LSB_UV]).unwrap();
    assert_eq!(clipped, 0);
    assert_eq!(frame[..9], [0xC0, 0, 0, 0xFF, 0xFF, 0xFF, 0, 0, 1]);
    assert_eq!(frame[9..], [0; 18]);
    let (frame, clipped) = ads1299::encode_eeg([-200_000.0, 200_000.0]).unwrap();
    assert_eq!(clipped, 2);
    assert_eq!(frame[3..9], [0x80, 0, 0, 0x7F, 0xFF, 0xFF]);
    assert_eq!(ads1299::quantize(-187_500.0).unwrap(), (-8_388_608, false));
    assert_eq!(
        ads1299::quantize(187_500.0 - LSB_UV).unwrap(),
        (8_388_607, false)
    );
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(ads1299::quantize(bad).is_err());
    }
}

#[test]
fn malformed_frames_are_rejected_at_the_known_boundary() {
    let (mut raw, _) = ads1299::encode_eeg([1.0, -1.0]).unwrap();
    for len in 0..FRAME_BYTES {
        assert!(ads1299::decode(&raw[..len]).is_err());
    }
    assert!(ads1299::decode(&[0xC0; FRAME_BYTES + 1]).is_err());
    raw[0] = 0xD0;
    assert!(ads1299::decode(&raw).is_err());
    let mut stream = FrameAssembler::default();
    stream
        .feed(&raw[..26], |_| -> Result<(), ()> {
            panic!("partial frame delivered")
        })
        .unwrap();
    assert!(stream.finish().is_err());
}

#[test]
fn arbitrary_read_boundaries_preserve_every_frame() {
    let mut payload = Vec::new();
    for i in 0..399 {
        payload.extend(ads1299::encode_eeg([i as f64 * LSB_UV, 0.0]).unwrap().0);
    }
    for chunk in (1..=FRAME_BYTES + 1).chain([4096]) {
        let mut stream = FrameAssembler::default();
        let mut i = 0;
        for block in payload.chunks(chunk) {
            stream
                .feed(block, |bytes| {
                    assert_eq!(ads1299::decode(bytes)?.counts[0], i);
                    i += 1;
                    Ok::<_, &'static str>(())
                })
                .unwrap();
        }
        stream.finish().unwrap();
        assert_eq!(i, 399);
    }
}

#[test]
fn header_checks_metadata_even_when_payload_is_unchanged() {
    let h = Header {
        segment: Segment {
            id: 9,
            samples: 10,
            start_us: 2,
            end_us: 20_002,
        },
        first_frame: 3,
        frames: 7,
        payload_crc32: 0x1234_5678,
    };
    let bytes = h.encode().unwrap();
    assert_eq!(Header::parse(&bytes).unwrap(), h);
    let mut bad = bytes;
    bad[40] ^= 1;
    assert_eq!(Header::parse(&bad), Err("header CRC32 mismatch"));
    for (i, value) in [(0, b'X'), (4, 2), (16, 12), (17, 4), (56, 1), (32, 9)] {
        let mut bad = bytes;
        bad[i] = value;
        let crc = crc32fast::hash(&bad[..60]);
        bad[60..].copy_from_slice(&crc.to_le_bytes());
        assert!(Header::parse(&bad).is_err());
    }
    assert!(Header {
        first_frame: u32::MAX,
        ..h
    }
    .encode()
    .is_err());
}

#[test]
fn rms_uses_complete_windows_and_decimation_discards_only_partial_groups() {
    let mut window = [19.0; ENVELOPE_SAMPLES];
    assert!(sigma::alert_from_fp1_rms(
        sigma::window_rms(&window).unwrap()
    ));
    window[3] = f32::NAN;
    assert!(sigma::window_rms(&window).is_none());
    let mut work = [0.0; 2];
    let frames = [[1.0, 2.0]; 12];
    assert_eq!(
        sigma::sigma_500(&frames, Channel::Fp1, &mut work).unwrap(),
        &[0.0; 2]
    );
    assert!(sigma::sigma_500(&frames, Channel::Fp2, &mut []).is_err());
}

#[test]
fn envelope_page_emits_only_full_central_windows() {
    let mut pairs = [[0.0_f32; 2]; 57];
    for (i, pair) in pairs.iter_mut().enumerate() {
        pair[1] = 60.0 * (std::f32::consts::TAU * 13.0 * i as f32 / 100.0).sin();
    }
    let mut work = [0.0; 57];
    let mut out = [[-1.0; 2]; 3];
    let count = sigma::envelope_page(&pairs, 7..53, &mut work, &mut out).unwrap();
    assert_eq!(count, 2);
    assert!(out[..2]
        .iter()
        .all(|pair| !sigma::alert_from_fp1_rms(pair[0]) && pair[1] > 19.0));
    assert_eq!(out[2], [-1.0; 2]);
    assert!(sigma::envelope_page(&pairs, 0..58, &mut work, &mut out).is_err());
    assert!(sigma::envelope_page(&pairs, 0..40, &mut work, &mut out[..1]).is_err());
    assert!(sigma::envelope_page(&pairs, 0..40, &mut work[..56], &mut out).is_err());
}
