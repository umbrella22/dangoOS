use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn replay(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_replay"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn packed_clip_replays_through_crc_decoder_and_rms() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("manifest.json"),
        r#"{"waveform":{"sample_rate":500}}"#,
    )
    .unwrap();
    fs::write(root.join("eeg_segments.csv"), "night_start,index,start,end,samples,reason\nx,1,2026-01-01T00:00:00Z,2026-01-01T00:00:00.002Z,2,\nx,2,2026-01-01T00:00:01Z,2026-01-01T00:00:01.998Z,500,gap\n").unwrap();
    let mut wave = String::from("night_start,ts,fp1_uv,fp2_uv\nx,2026-01-01T00:00:00Z,99999,0\nx,2026-01-01T00:00:00.002Z,99999,0\n");
    for i in 0..500 {
        let uv = 50.0 * (i as f64 * std::f64::consts::TAU * 13.0 / 500.0).sin();
        wave.push_str(&format!("x,2026-01-01T00:00:01.{:03}Z,{uv},0\n", i * 2));
    }
    fs::write(root.join("eeg_waveform.csv"), wave).unwrap();
    let pack = replay(root, &["pack", ".", "2", "clip.eeg", "50", "399"]);
    assert!(
        pack.status.success(),
        "{}",
        String::from_utf8_lossy(&pack.stderr)
    );
    let check = replay(root, &["verify", ".", "clip.eeg", "trace.svg"]);
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report = String::from_utf8(check.stdout).unwrap();
    assert!(report.contains("nominal_grid windows=3 tail_frames=99"));
    assert!(report.contains("fp1_lit_direct=3 fp1_lit_decoded=3 changed=0"));
    assert!(fs::read_to_string(root.join("trace.svg"))
        .unwrap()
        .contains("19 µV"));
    let file = root.join("clip.eeg");
    let bytes = fs::read(&file).unwrap();
    assert_eq!(bytes.len(), 64 + 399 * 27);
    // Re-seal the header with an incorrect payload CRC to isolate the integrity check.
    let mut bad = bytes.clone();
    bad[36] ^= 1;
    let crc = crc32fast::hash(&bad[..60]);
    bad[60..64].copy_from_slice(&crc.to_le_bytes());
    fs::write(&file, bad).unwrap();
    assert!(
        String::from_utf8_lossy(&replay(root, &["verify", ".", "clip.eeg"]).stderr)
            .contains("payload count or CRC32 mismatch")
    );
    fs::write(&file, &bytes[..bytes.len() - 1]).unwrap();
    assert!(!replay(root, &["verify", ".", "clip.eeg"]).status.success());
    assert!(!replay(root, &["pack", ".", "2", "bad.eeg", "450", "100"])
        .status
        .success());
    assert!(!root.join("bad.eeg").exists());
}
