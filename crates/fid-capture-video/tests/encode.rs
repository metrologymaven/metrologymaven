//! VIZ.CAPTURE.VIDEO.ENCODE AC-1, AC-2, AC-4, AC-5 and the colour conversion.
#![allow(clippy::unwrap_used, clippy::panic)]
mod common;
use common::*;
use fid_capture_video::encode::*;

fn params(width: u32, height: u32, preset: Preset) -> EncodeParams {
    EncodeParams { width, height, preset, fps_hint: 30, threads: 0 }
}

/// AC-1 and AC-2 as written. Run it with `-- --ignored`: the portable encoder takes minutes.
#[test]
#[ignore = "encodes 300 frames of 1280x720, about 5 minutes"]
fn ac1_ac2_frames_300_decode_above_35_db_and_the_structure_holds() {
    structure_and_quality(1280, 720, 300);
}

/// The same checks on every run, over more than one cluster of a smaller picture.
#[test]
fn a_short_segment_meets_the_same_checks() {
    structure_and_quality(320, 180, 36);
}

fn structure_and_quality(w: u32, h: u32, count: u64) {
    let start = 7_123_456_789u64;
    let at = |n: u64| start + n * 33_333_000;
    let mut enc = Av1Encoder::new();
    enc.begin(params(w, h, Preset::Quality)).unwrap();
    for n in 0..count {
        enc.push(&frame(7, n, w, h, at(n))).unwrap();
    }
    let segment = enc.finish().unwrap();
    assert_eq!(
        (segment.frame_count, segment.first_mono_ns, segment.last_mono_ns),
        (count as u32, start, at(count - 1))
    );
    assert_eq!(segment.encoder_id, "rav1e 0.8.1 quality");

    // AC-2: one AV1 video track, a key frame first, exact times, nothing that names a place or a date.
    let top = children(&segment.webm);
    assert_eq!(top.len(), 2);
    assert_eq!(find(&children(find(&top, 0x1A45_DFA3)), 0x4282), b"webm");
    let body = children(find(&top, 0x1853_8067));
    let tracks = children(find(&body, 0x1654_AE6B));
    assert_eq!(tracks.len(), 1);
    let track = children(find(&tracks, 0xAE));
    assert_eq!(find(&track, 0x86), b"V_AV1");
    assert_eq!(uint(find(&track, 0x83)), 1);
    assert_eq!(find(&track, 0x63A2)[0], 0x81, "av1C marker and version");
    let video = children(find(&track, 0xE0));
    assert_eq!((uint(find(&video, 0xB0)), uint(find(&video, 0xBA))), (u64::from(w), u64::from(h)));
    let info: Vec<u32> = children(find(&body, 0x1549_A966)).iter().map(|e| e.id).collect();
    // TimestampScale, Duration, MuxingApp, WritingApp: no DateUTC (0x4461), Title (0x7BA9),
    // SegmentUID (0x73A4) or SegmentFilename (0x7384).
    assert_eq!(info, [0x2A_D7B1, 0x4489, 0x4D80, 0x5741]);
    assert_eq!(find(&children(find(&body, 0x1549_A966)), 0x5741), b"fid-capture-video");
    let ids: Vec<u32> = body.iter().map(|e| e.id).collect();
    assert_eq!(ids[..3], [0x1549_A966, 0x1654_AE6B, 0x1C53_BB6B]);
    assert!(ids[3..].iter().all(|&id| id == 0x1F43_B675));
    // The cue names the byte where the first cluster starts.
    let raw = find(&top, 0x1853_8067);
    let point = children(children(find(&body, 0x1C53_BB6B))[0].body);
    let cue = uint(find(&children(find(&point, 0xB7)), 0xF1)) as usize;
    assert_eq!(raw[cue..cue + 4], [0x1F, 0x43, 0xB6, 0x75]);
    let rows = blocks(&segment.webm);
    assert!(rows[0].1);
    let times: Vec<u64> = rows.iter().map(|r| r.0).collect();
    assert_eq!(times, (0..count).map(|n| n * 33_333_000 / 1_000_000).collect::<Vec<_>>());

    // AC-1
    let Some(decoded) = decode(&segment.webm, &format!("ac1-{count}")) else { return };
    let size = (w * h * 3 / 2) as usize;
    assert_eq!(decoded.len(), size * count as usize);
    let mut total = 0.;
    for (n, got) in decoded.chunks_exact(size).enumerate() {
        let want = yuv420(&frame(7, n as u64, w, h, 0).rgba, w as usize, h as usize).unwrap().concat();
        let sum: u64 = got.iter().zip(&want).map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2)).sum();
        total += 10. * (255. * 255. * size as f64 / (sum.max(1) as f64)).log10();
    }
    let mean = total / count as f64;
    eprintln!("mean PSNR {mean:.2} dB, {} bytes", segment.webm.len());
    assert!(mean >= 35., "{mean}");
}

#[test]
fn ac4_a_changed_size_ends_the_segment_at_the_frame_before() {
    let mut enc = Av1Encoder::new();
    enc.begin(params(320, 180, Preset::Realtime)).unwrap();
    for n in 0..10 {
        enc.push(&frame(7, n, 320, 180, n * 33_333_000 + 5)).unwrap();
    }
    assert_eq!(enc.push(&frame(7, 10, 640, 360, 400_000_000)), Err(EncodeError::FrameSizeChanged));
    let segment = enc.finish().unwrap();
    assert_eq!((segment.frame_count, segment.last_mono_ns), (10, 9 * 33_333_000 + 5));
    assert_eq!(blocks(&segment.webm).len(), 10);
    if let Some(decoded) = decode(&segment.webm, "ac4") {
        assert_eq!(decoded.len(), 320 * 180 * 3 / 2 * 10);
    }
}

#[test]
fn refusals_leave_no_half_open_segment() {
    let mut enc = Av1Encoder::new();
    assert!(enc.finish().is_err());
    assert!(enc.push(&frame(7, 0, 320, 180, 0)).is_err());
    assert!(enc.begin(params(8, 180, Preset::Quality)).is_err());
    enc.begin(params(320, 180, Preset::Quality)).unwrap();
    assert!(enc.begin(params(320, 180, Preset::Quality)).is_err());
    let good = frame(7, 0, 320, 180, 50);
    enc.push(&good).unwrap();
    assert!(enc.push(&good).is_err(), "the time does not increase");
    let mut short = frame(7, 1, 320, 180, 90);
    short.rgba = vec![0; 16].into();
    assert!(enc.push(&short).is_err());
    assert_eq!(enc.finish().unwrap().frame_count, 1);
}

#[test]
fn planes_match_the_bt709_definition_within_one_code() {
    assert!(yuv420(&[0; 12], 2, 2).is_none());
    for r in (0..=255).step_by(15) {
        for g in (0..=255).step_by(15) {
            for b in (0..=255).step_by(15) {
                let rgba = [r as u8, g as u8, b as u8, 255].repeat(4);
                let [y, cb, cr] = yuv420(&rgba, 2, 2).unwrap();
                let [r, g, b] = [r, g, b].map(|v| f64::from(v) / 255.);
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let want = [16. + 219. * luma, 128. + 224. * (b - luma) / 1.8556, 128. + 224. * (r - luma) / 1.5748];
                for (got, want) in [y[0], cb[0], cr[0]].into_iter().zip(want) {
                    assert!((f64::from(got) - want).abs() <= 0.51, "{r} {g} {b}: {got} {want}");
                }
            }
        }
    }
    // An odd edge repeats its last row and column.
    let [y, cb, _] = yuv420(&[255; 36], 3, 3).unwrap();
    assert_eq!((y.len(), cb.len(), y[8], cb[3]), (9, 4, 235, 128));
}

/// AC-5: informative until the reference profile is measured. Run with
/// `cargo test --release -p fid-capture-video -- --ignored --nocapture bench`.
#[test]
#[ignore = "benchmark"]
fn bench_realtime_1080p() {
    let frames: Vec<_> = (0..90).map(|n| frame(7, n, 1920, 1080, n * 33_333_333)).collect();
    let mut enc = Av1Encoder::new();
    enc.begin(params(1920, 1080, Preset::Realtime)).unwrap();
    let start = std::time::Instant::now();
    for f in &frames {
        enc.push(f).unwrap();
    }
    let segment = enc.finish().unwrap();
    let fps = 90. / start.elapsed().as_secs_f64();
    eprintln!("realtime 1920x1080: {fps:.1} fps, {} bytes; the requirement is 30 fps", segment.webm.len());
}
