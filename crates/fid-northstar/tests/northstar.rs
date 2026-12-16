//! Integration tests proving `PLAT.HW.SUITE.NSTAR` (D-056) AC-1..AC-5:
//! - AC-1: full end-to-end zero-human suite across P1..P6 writing canonical scoreboard.json + SCOREBOARD.md
//! - AC-2: anti-gaming (blank RGBA frame, empty/missing measurement digest) fails closed with `NS-ANTI-GAME`
//! - AC-3: perceptual readability defects (low contrast, text clip, sibling overlap, 3D callout overlap
//!   & crossing leaders, misaligned decimal column, deuteranopia collapse) detected deterministically
//! - AC-4: `fid-slice` Form 3 CSV round-trip passes 100%, while Debug leaks / missing remediation /
//!   reserved-word misuse fail with `NS-READ-*` codes
//! - AC-5: Floor violation fails check, and monotonic ratchet tightens improved Floors without ever loosening

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fid_fit::contract::FittedFeature;
use fid_gps::form::{FormAssociation, FormElement, FormFlag, FormPayload};
use fid_gps::zone::shape::{ZoneInput, ZoneShape};
use fid_northstar::p1_speed::{
    build_tilted_zone_pose, synth_zone_two_planes, verified_axis_angle_rad, verify_form_mz_circle, verify_so3_rotation,
    ZONE_DRIVING_PRIMARY,
};
use fid_northstar::p2_visual::{
    apca_lc, audit_callouts_3d, audit_layout, audit_rgba_frame, cielab_delta_e, parse_hex_rgb, simulate_cvd,
    wcag_contrast, Callout3d, LayoutBox, Rect2d, Rgb8, RgbaImage, TextProbeRegion, VisionMode,
};
use fid_northstar::p3_readability::{
    audit_error_message, audit_slice_report_roundtrip, load_reserved_words, prose_readability,
};
use fid_northstar::p4_ergonomics::{audit_a11y_tree, A11yNode};
use fid_northstar::run_and_write;
use fid_northstar::targets::{
    baseline_to_canonical_json, evaluate_scoreboard, load_baseline_strict, load_targets, parse_baseline_json,
    parse_targets_toml, ratchet_baseline, render_scoreboard_markdown, round2, round4, Baseline, Direction,
    MetricStatus, RawMetric, TargetSpec,
};
use fid_slice::{demo_job, run_slice};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn ac1_full_northstar_suite_runs_and_passes_all_ci_floors() {
    let root = repo_root();
    let targets = root.join("benchmarks").join("targets.toml");
    let baseline = root.join("benchmarks").join("baseline.json");
    let out = std::env::temp_dir().join("fid-northstar-ac1-test");
    let _ = std::fs::remove_dir_all(&out);

    let board = run_and_write(&root, &targets, Some(&baseline), &out).expect("full North Star run must succeed");
    assert!(board.ci_failures.is_empty(), "unexpected CI floor failures: {:?}", board.ci_failures);
    assert_eq!(board.metrics.len(), 35, "expected full 35-target 6-pillar North Star coverage");
    assert!(out.join("scoreboard.json").exists());
    assert!(out.join("SCOREBOARD.md").exists());

    let md = std::fs::read_to_string(out.join("SCOREBOARD.md")).unwrap();
    assert!(md.contains("Ranked Moonshot Gaps"));
    for required_id in [
        "p2.tokens.min_apca_lc_text",
        "p2.tokens.min_apca_lc_status",
        "p4.workflow.max_klm_actions",
        "p5.oracle.cylinder_exact_err_pm",
        "p1.render.scene_proj_kelem_s",
        "p1.render.viewport_frame_ms",
        "p1.align.icp_bestfit_us",
        "p1.gdt.roundness_mz_us",
        "p1.gdt.zone_eval_10k_us",
        "p2.render3d.viewport_coverage_pct",
        "p2.callout3d.occlusion_errors",
        "p5.oracle.align_icp_exact_err_pm",
        "p5.oracle.align_321_exact_err_pm",
        "p5.oracle.gdt_roundness_mz_err_pm",
        "p5.oracle.gdt_zone_exact_err_pm",
    ] {
        assert!(md.contains(required_id), "SCOREBOARD.md missing metric '{required_id}'");
    }

    let klm = board
        .metrics
        .iter()
        .find(|m| m.id == "p4.workflow.max_klm_actions")
        .expect("p4.workflow.max_klm_actions present in evaluated scoreboard");
    assert!(klm.value <= 8.0, "expected p4.workflow.max_klm_actions <= 8.0, got {}", klm.value);
    assert!((klm.effective_floor - 8.0).abs() < 1e-9, "expected ratcheted floor 8.0, got {}", klm.effective_floor);
    assert_eq!(klm.status, MetricStatus::MoonshotMet);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn ac2_anti_gaming_rejects_blank_frame_and_empty_digest() {
    // 1. Blank RGBA frame rejected with NS-ANTI-GAME.
    let bg = Rgb8::new(245, 245, 245);
    let blank = RgbaImage::solid(256, 128, bg);
    let err = audit_rgba_frame(&blank, bg, &[]).expect_err("blank frame must fail anti-gaming check");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // 2. Empty oracle digest rejected with NS-ANTI-GAME.
    let target = TargetSpec {
        id: "demo.speed".to_owned(),
        pillar: "P1".to_owned(),
        title: "Demo".to_owned(),
        unit: "us".to_owned(),
        direction: Direction::LowerIsBetter,
        floor: 100.0,
        moonshot: 10.0,
        ci_gated: true,
        anti_gaming: "digest required".to_owned(),
    };
    let raw = RawMetric {
        id: "demo.speed".to_owned(),
        value: 5.0,
        unit: "us".to_owned(),
        digest: String::new(),
        detail: "missing digest".to_owned(),
    };
    let err = evaluate_scoreboard(&[target], &[raw], &Baseline::default()).expect_err("empty digest must fail closed");
    assert_eq!(err.code, "NS-ANTI-GAME");
}

#[test]
fn ac3_perceptual_engine_detects_all_visual_and_layout_defects() {
    // (a) Low-contrast rendered pixels detected.
    let bg = Rgb8::new(240, 240, 240);
    let low_fg = Rgb8::new(205, 205, 205);
    let mut img = RgbaImage::solid(128, 64, bg);
    img.fill_rect(Rect2d::new(16.0, 16.0, 96.0, 32.0), low_fg);
    let region = TextProbeRegion {
        id: "low.contrast".to_owned(),
        rect: Rect2d::new(8.0, 8.0, 112.0, 48.0),
        min_wcag: 4.5,
        min_apca_lc: 60.0,
    };
    let (vis_findings, _hash, _cov) = audit_rgba_frame(&img, bg, &[region]).unwrap();
    assert!(vis_findings.iter().any(|f| f.code == "NS-VIS-CONTRAST"));

    // Sanity check APCA + WCAG on crisp black-on-white.
    assert!(wcag_contrast(Rgb8::new(0, 0, 0), Rgb8::new(255, 255, 255)) > 20.9);
    assert!(apca_lc(Rgb8::new(0, 0, 0), Rgb8::new(255, 255, 255)).abs() > 100.0);

    // (b) Clipped text, (c) sibling overlap, (d) undersized target & misaligned decimal column.
    let boxes = vec![
        LayoutBox {
            id: "parent".to_owned(),
            parent_id: None,
            rect: Rect2d::new(0.0, 0.0, 400.0, 200.0),
            text_bounds: None,
            interactive: false,
            kiosk_mode: false,
            decimal_column: None,
        },
        LayoutBox {
            id: "clipped.btn".to_owned(),
            parent_id: Some("parent".to_owned()),
            rect: Rect2d::new(10.0, 10.0, 50.0, 16.0), // too short for 24px desktop target!
            text_bounds: Some(Rect2d::new(10.0, 10.0, 90.0, 16.0)), // clips outside 50px width!
            interactive: true,
            kiosk_mode: false,
            decimal_column: Some(("dev_mm".to_owned(), 42.0)),
        },
        LayoutBox {
            id: "overlapping.cell".to_owned(),
            parent_id: Some("parent".to_owned()),
            rect: Rect2d::new(30.0, 12.0, 80.0, 28.0), // overlaps clipped.btn!
            text_bounds: Some(Rect2d::new(34.0, 14.0, 60.0, 16.0)),
            interactive: false,
            kiosk_mode: false,
            decimal_column: Some(("dev_mm".to_owned(), 45.5)), // 3.5 px decimal jitter!
        },
    ];
    let lay = audit_layout(&boxes);
    assert!(lay.iter().any(|f| f.code == "NS-LAY-CLIP"));
    assert!(lay.iter().any(|f| f.code == "NS-LAY-TARGET"));
    assert!(lay.iter().any(|f| f.code == "NS-LAY-OVERLAP"));
    assert!(lay.iter().any(|f| f.code == "NS-LAY-TABULAR"));

    // (c2) Overlapping 3D callout boxes + crossing leader lines detected.
    let callouts = vec![
        Callout3d {
            id: "L1".to_owned(),
            box_rect: Rect2d::new(0.0, 0.0, 40.0, 20.0),
            anchor: [0.0, 0.0],
            tip: [100.0, 100.0],
        },
        Callout3d {
            id: "L2".to_owned(),
            box_rect: Rect2d::new(20.0, 5.0, 40.0, 20.0),
            anchor: [0.0, 100.0],
            tip: [100.0, 0.0],
        },
    ];
    let (overlaps, crossings, pct) = audit_callouts_3d(&callouts);
    assert_eq!(overlaps, 1);
    assert_eq!(crossings, 1);
    assert!((pct - 100.0).abs() < 1e-6);

    // (e) Deuteranopia collapses naive pure red vs green far more than normal vision.
    let red = Rgb8::new(190, 50, 40);
    let green = Rgb8::new(60, 155, 50);
    let de_normal = cielab_delta_e(red, green);
    let de_deutan =
        cielab_delta_e(simulate_cvd(red, VisionMode::Deuteranopia), simulate_cvd(green, VisionMode::Deuteranopia));
    assert!(
        de_deutan < de_normal * 0.5,
        "deuteranopia should sharply collapse naive red/green (normal={de_normal:.1}, deutan={de_deutan:.1})"
    );
}

#[test]
fn ac4_report_roundtrip_error_rubric_and_a11y_orphan_detection() {
    let root = repo_root();
    let reserved = load_reserved_words(&root.join("design").join("reserved-words.json")).unwrap();

    // Valid fid-slice CSV passes 100 % round-trip.
    let out = run_slice(&demo_job()).unwrap();
    assert!(audit_slice_report_roundtrip(&out).is_empty());

    // Tampered CSV value fails round-trip deterministically.
    let mut tampered = out.clone();
    tampered.form3_csv = tampered.form3_csv.replace("CHAR-001", "CHAR-999");
    let rt_findings = audit_slice_report_roundtrip(&tampered);
    assert!(rt_findings.iter().any(|f| f.code == "NS-READ-ROUNDTRIP"));

    // Defective error message with Debug leak, missing remediation, and reserved-word misuse.
    let bad_err = audit_error_message("viz.dialog.misc", "Approved automatically with Err(Some(42))", &reserved);
    assert!(bad_err.iter().any(|f| f.code == "NS-READ-DEBUG-LEAK"));
    assert!(bad_err.iter().any(|f| f.code == "NS-READ-NO-ACTION"));
    assert!(bad_err.iter().any(|f| f.code == "NS-READ-RESERVED"));

    // Prose readability sanity check.
    let stats = prose_readability("Measure the part. Check the fit. Export the package.");
    assert_eq!(stats.sentences, 3);
    assert!(stats.flesch_kincaid_grade < 8.0);

    // P4 AccessKit orphan TreeItem (catches egui SPKTREE limitation #4).
    let orphan_tree = vec![A11yNode {
        id: "item-1".to_owned(),
        parent_id: None,
        role: "TreeItem".to_owned(),
        name: "Datum A".to_owned(),
        interactive: true,
        keyboard_focusable: true,
        state_summary: "collapsed".to_owned(),
    }];
    let (pct, a11y_findings) = audit_a11y_tree(&orphan_tree);
    assert!(pct < 100.0);
    assert!(a11y_findings.iter().any(|f| f.code == "NS-A11Y-ORPHAN-TREEITEM"));
    assert!(a11y_findings.iter().any(|f| f.code == "NS-A11Y-MISSING-CONTAINER"));
}

#[test]
fn ac5_floor_gate_fails_on_regression_and_ratchet_is_monotonic() {
    let toml_src = r#"
schema = 1
[[target]]
id = "m.latency"
pillar = "P1"
title = "Test latency"
unit = "ms"
direction = "lower"
floor = 50.0
moonshot = 5.0
ci_gated = true
anti_gaming = "digest checked"
"#;
    let targets = parse_targets_toml(toml_src).unwrap();

    // 1. Regression above Floor fails CI gate.
    let bad = vec![RawMetric {
        id: "m.latency".to_owned(),
        value: 75.0,
        unit: "ms".to_owned(),
        digest: "sha256:00".to_owned(),
        detail: "regressed".to_owned(),
    }];
    let board_bad = evaluate_scoreboard(&targets, &bad, &Baseline::default()).unwrap();
    assert_eq!(board_bad.ci_failures, vec!["m.latency".to_owned()]);
    assert_eq!(board_bad.metrics[0].status, MetricStatus::FloorFailed);
    assert!(ratchet_baseline(&targets, &board_bad, &Baseline::default()).is_err());

    // 2. Improvement tightens Floor monotonically (50.0 -> 20.0), and a subsequent worse-but-ok
    //    value (30.0) fails against the ratcheted baseline (20.0) and never loosens it.
    let better = vec![RawMetric {
        id: "m.latency".to_owned(),
        value: 20.0,
        unit: "ms".to_owned(),
        digest: "sha256:11".to_owned(),
        detail: "improved".to_owned(),
    }];
    let board_ok = evaluate_scoreboard(&targets, &better, &Baseline::default()).unwrap();
    let (ratcheted, tightened) = ratchet_baseline(&targets, &board_ok, &Baseline::default()).unwrap();
    assert_eq!(tightened.len(), 1);
    assert_eq!(ratcheted.floors.get("m.latency").copied(), Some(20.0));

    // Round-trip baseline JSON deterministically.
    let bytes = baseline_to_canonical_json(&ratcheted).unwrap();
    let parsed = parse_baseline_json(&bytes).unwrap();
    assert_eq!(parsed, ratcheted);

    let regressed_after_ratchet = vec![RawMetric {
        id: "m.latency".to_owned(),
        value: 30.0,
        unit: "ms".to_owned(),
        digest: "sha256:22".to_owned(),
        detail: "worse than ratcheted 20.0".to_owned(),
    }];
    let board_after = evaluate_scoreboard(&targets, &regressed_after_ratchet, &ratcheted).unwrap();
    assert_eq!(board_after.ci_failures, vec!["m.latency".to_owned()]);

    // Confirm real targets.toml parses cleanly.
    let real_targets = load_targets(&repo_root().join("benchmarks").join("targets.toml")).unwrap();
    assert!(!real_targets.is_empty());
}

#[test]
fn regression_utf8_hex_overflow_and_transparent_rgba() {
    // Non-ASCII multi-byte UTF-8 hex string must return None without panicking.
    assert_eq!(parse_hex_rgb("#€€", None), None);
    assert_eq!(parse_hex_rgb("#ff000080", Some(Rgb8::new(0, 0, 0))), Some(Rgb8::new(128, 0, 0)));

    // Huge RGBA dimensions must fail closed via checked_mul instead of overflowing.
    let huge = RgbaImage { width: u32::MAX, height: u32::MAX, pixels: Vec::new() };
    let err_ovf = audit_rgba_frame(&huge, Rgb8::new(255, 255, 255), &[]).expect_err("overflow must fail closed");
    assert_eq!(err_ovf.code, "NS-ANTI-GAME");

    // Fully transparent RGBA(0, 0, 0, 0) buffer composites to background (0% coverage) -> fails closed.
    let transparent = RgbaImage { width: 64, height: 64, pixels: vec![0u8; 64 * 64 * 4] };
    let err_alpha =
        audit_rgba_frame(&transparent, Rgb8::new(255, 255, 255), &[]).expect_err("transparent frame must fail");
    assert_eq!(err_alpha.code, "NS-ANTI-GAME");
}

#[test]
fn regression_oracle_nan_unit_and_nonfinite_guards() {
    // NaN and non-unit vectors must fail closed with NS-ANTI-GAME.
    let err_nan = verified_axis_angle_rad([f64::NAN, 0.0, 1.0], [0.0, 0.0, 1.0], "nan_axis")
        .expect_err("NaN vector must fail closed");
    assert_eq!(err_nan.code, "NS-ANTI-GAME");

    let err_scale = verified_axis_angle_rad([2.0, 0.0, 0.0], [1.0, 0.0, 0.0], "scaled_axis")
        .expect_err("non-unit vector must fail closed");
    assert_eq!(err_scale.code, "NS-ANTI-GAME");

    // Limits of 1e-11 rad need angles of that size. The sense of an axis does not count.
    for tilt in [0.0, 1e-12, 2e-11, 1e-8, 1e-5] {
        for (axis, across) in [
            ([0.6, 0.0, 0.8], [0.0, 1.0, 0.0]),
            ([0.0, 0.28, -0.96], [0.0, 0.96, 0.28]),
            // All components of the cross product count here.
            ([0.48, 0.6, 0.64], [0.8, 0.0, -0.6]),
        ] {
            let tilted = [0, 1, 2].map(|i| axis[i] + tilt * across[i]);
            for found in [tilted, tilted.map(|c| -c)] {
                let angle = verified_axis_angle_rad(found, axis, "tilted_axis").unwrap();
                assert!((angle - tilt).abs() < 2e-16 + 1e-9 * tilt, "{tilt:e}: {angle:e}");
            }
        }
    }

    assert!(round2(f64::NAN).is_nan());
    assert!(round4(f64::INFINITY).is_infinite());

    let target = TargetSpec {
        id: "m.oracle".to_owned(),
        pillar: "P5".to_owned(),
        title: "Oracle".to_owned(),
        unit: "pm".to_owned(),
        direction: Direction::LowerIsBetter,
        floor: 10.0,
        moonshot: 0.01,
        ci_gated: true,
        anti_gaming: "unit + finite".to_owned(),
    };

    // Whitespace-only digest rejected.
    let ws_digest = RawMetric {
        id: "m.oracle".to_owned(),
        value: 0.1,
        unit: "pm".to_owned(),
        digest: "   ".to_owned(),
        detail: "blank digest".to_owned(),
    };
    assert_eq!(
        evaluate_scoreboard(std::slice::from_ref(&target), &[ws_digest], &Baseline::default()).unwrap_err().code,
        "NS-ANTI-GAME"
    );

    // NaN measurement rejected.
    let nan_val = RawMetric {
        id: "m.oracle".to_owned(),
        value: f64::NAN,
        unit: "pm".to_owned(),
        digest: "sha256:aa".to_owned(),
        detail: "nan".to_owned(),
    };
    assert_eq!(
        evaluate_scoreboard(std::slice::from_ref(&target), &[nan_val], &Baseline::default()).unwrap_err().code,
        "NS-ANTI-GAME"
    );

    // Mismatched unit rejected.
    let bad_unit = RawMetric {
        id: "m.oracle".to_owned(),
        value: 0.1,
        unit: "mm".to_owned(),
        digest: "sha256:bb".to_owned(),
        detail: "wrong unit".to_owned(),
    };
    assert_eq!(evaluate_scoreboard(&[target], &[bad_unit], &Baseline::default()).unwrap_err().code, "NS-ANTI-GAME");
}

#[test]
fn regression_layout_invalid_geometry_and_bounded_callout_crossings() {
    let boxes = vec![
        LayoutBox {
            id: "nan_rect".to_owned(),
            parent_id: None,
            rect: Rect2d::new(0.0, 0.0, f64::NAN, 24.0),
            text_bounds: None,
            interactive: false,
            kiosk_mode: false,
            decimal_column: None,
        },
        LayoutBox {
            id: "neg_text".to_owned(),
            parent_id: None,
            rect: Rect2d::new(0.0, 0.0, 100.0, 30.0),
            text_bounds: Some(Rect2d::new(5.0, 5.0, -10.0, 12.0)),
            interactive: false,
            kiosk_mode: false,
            decimal_column: Some(("col_a".to_owned(), f64::NAN)),
        },
    ];
    let findings = audit_layout(&boxes);
    assert_eq!(findings.iter().filter(|f| f.code == "NS-LAY-INVALID").count(), 2);
    assert!(findings.iter().any(|f| f.code == "NS-LAY-TABULAR"));

    // 4 mutually crossing leaders (6 crossing pairs) must report 100.0% (bounded [0, 100]).
    let fan = vec![
        Callout3d {
            id: "c1".to_owned(),
            box_rect: Rect2d::new(0.0, 0.0, 10.0, 10.0),
            anchor: [0.0, 0.0],
            tip: [100.0, 100.0],
        },
        Callout3d {
            id: "c2".to_owned(),
            box_rect: Rect2d::new(20.0, 0.0, 10.0, 10.0),
            anchor: [0.0, 100.0],
            tip: [100.0, 0.0],
        },
        Callout3d {
            id: "c3".to_owned(),
            box_rect: Rect2d::new(40.0, 0.0, 10.0, 10.0),
            anchor: [50.0, -10.0],
            tip: [50.0, 110.0],
        },
        Callout3d {
            id: "c4".to_owned(),
            box_rect: Rect2d::new(60.0, 0.0, 10.0, 10.0),
            anchor: [-10.0, 50.0],
            tip: [110.0, 50.0],
        },
    ];
    let (_ov, pairs, pct) = audit_callouts_3d(&fan);
    assert_eq!(pairs, 6);
    assert!((pct - 100.0).abs() < 1e-6);

    // Collinear overlapping leaders must be detected.
    let collinear = vec![
        Callout3d {
            id: "k1".to_owned(),
            box_rect: Rect2d::new(0.0, 0.0, 10.0, 10.0),
            anchor: [0.0, 0.0],
            tip: [100.0, 0.0],
        },
        Callout3d {
            id: "k2".to_owned(),
            box_rect: Rect2d::new(20.0, 0.0, 10.0, 10.0),
            anchor: [50.0, 0.0],
            tip: [150.0, 0.0],
        },
    ];
    let (_ov2, col_pairs, col_pct) = audit_callouts_3d(&collinear);
    assert_eq!(col_pairs, 1);
    assert!((col_pct - 100.0).abs() < 1e-6);
}

#[test]
fn regression_whole_word_action_verbs_csv_14_cols_and_a11y_state() {
    // Substrings "use" inside "because" and "set" inside "offset" must NOT satisfy actionability.
    let f = audit_error_message("viz.misc", "Failed because the offset was invalid.", &[]);
    assert!(f.iter().any(|x| x.code == "NS-READ-NO-ACTION"));

    // Hyphenated remediation verb "re-export" satisfies actionability cleanly.
    let ok = audit_error_message("viz.misc", "Checksum mismatch on package; re-export from journal.", &[]);
    assert!(!ok.iter().any(|x| x.code == "NS-READ-NO-ACTION"));

    // All 14 CSV columns + numeric f64 agreement checked.
    let base = run_slice(&demo_job()).unwrap();
    let mut bad_rev = base.clone();
    bad_rev.revision = "Z9".to_owned();
    assert!(audit_slice_report_roundtrip(&bad_rev).iter().any(|f| f.code == "NS-READ-ROUNDTRIP"));

    let mut bad_sn = base.clone();
    bad_sn.serial_number = "SN-9999".to_owned();
    assert!(audit_slice_report_roundtrip(&bad_sn).iter().any(|f| f.code == "NS-READ-ROUNDTRIP"));

    let mut bad_req = base.clone();
    bad_req.characteristics[0].requirement = "TAMPERED".to_owned();
    assert!(audit_slice_report_roundtrip(&bad_req).iter().any(|f| f.code == "NS-READ-ROUNDTRIP"));

    let mut bad_basis = base.clone();
    bad_basis.characteristics[0].evaluation_basis = "TAMPERED".to_owned();
    assert!(audit_slice_report_roundtrip(&bad_basis).iter().any(|f| f.code == "NS-READ-ROUNDTRIP"));

    let mut num_drift = base.clone();
    num_drift.characteristics[0].value_m += 0.01; // 10 mm drift vs CSV formatted_mm!
    assert!(audit_slice_report_roundtrip(&num_drift).iter().any(|f| f.code == "NS-READ-NUMERIC-DRIFT"));

    // Empty state_summary on interactive A11y node must be flagged.
    let tree = vec![A11yNode {
        id: "btn.run".to_owned(),
        parent_id: None,
        role: "Button".to_owned(),
        name: "Run".to_owned(),
        interactive: true,
        keyboard_focusable: true,
        state_summary: "   ".to_owned(),
    }];
    let (_pct, a11y_findings) = audit_a11y_tree(&tree);
    assert!(a11y_findings.iter().any(|x| x.code == "NS-A11Y-NO-STATE"));
}

#[test]
fn regression_ratchet_rounding_manifest_floor_gap_and_strict_baseline() {
    let target = TargetSpec {
        id: "m.gap".to_owned(),
        pillar: "P2".to_owned(),
        title: "Gap metric".to_owned(),
        unit: "ms".to_owned(),
        direction: Direction::LowerIsBetter,
        floor: 100.0,
        moonshot: 0.0,
        ci_gated: true,
        anti_gaming: "checked".to_owned(),
    };
    // 5-decimal measurement tests round4 consistency between ratchet and re-evaluation.
    let raw = vec![RawMetric {
        id: "m.gap".to_owned(),
        value: 40.12346,
        unit: "ms".to_owned(),
        digest: "sha256:cc".to_owned(),
        detail: "pipe | escaped".to_owned(),
    }];

    let b1 = evaluate_scoreboard(std::slice::from_ref(&target), &raw, &Baseline::default()).unwrap();
    let (ratcheted, tightened) = ratchet_baseline(std::slice::from_ref(&target), &b1, &Baseline::default()).unwrap();
    assert_eq!(tightened.len(), 1);
    let json = baseline_to_canonical_json(&ratcheted).unwrap();
    let reloaded = parse_baseline_json(&json).unwrap();

    // Re-evaluating the exact same 5-decimal measurement against the ratcheted baseline MUST pass,
    // and moonshot_gap_pct MUST remain ~40.12% (relative to manifest_floor 100.0), NOT reset to 100%!
    let b2 = evaluate_scoreboard(&[target], &raw, &reloaded).unwrap();
    assert!(b2.ci_failures.is_empty(), "ratcheted self-check must pass: {:?}", b2.ci_failures);
    assert!(
        (b2.metrics[0].moonshot_gap_pct - 40.12).abs() < 0.02,
        "gap must be computed against manifest_floor, got {}",
        b2.metrics[0].moonshot_gap_pct
    );

    // Markdown table escapes pipes in detail text.
    let md = render_scoreboard_markdown(&b2);
    assert!(md.contains("pipe \\| escaped"));

    // Strict baseline loader fails closed on missing path.
    let missing = std::env::temp_dir().join("fid-northstar-definitely-missing-baseline.json");
    let _ = std::fs::remove_file(&missing);
    assert_eq!(load_baseline_strict(&missing).unwrap_err().code, "NS-IO");
}

#[test]
fn regression_align_and_gdt_anti_gaming_guards() {
    // 1. Improper reflection (det = -1) and non-orthonormal matrix rejected by SO(3) verifier.
    let reflection = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    assert_eq!(verify_so3_rotation(&reflection, "reflection").unwrap_err().code, "NS-ANTI-GAME");

    let non_ortho = [[1.0, 0.05, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    assert_eq!(verify_so3_rotation(&non_ortho, "non_ortho").unwrap_err().code, "NS-ANTI-GAME");

    // 2. Voronoi MZ form verifier rejects ConservativeUpperBound flag or LeastSquares fallback.
    let outer = [36usize, 109, 182];
    let inner = [73usize, 146, 219];
    let mut flags_cub = BTreeSet::new();
    flags_cub.insert(FormFlag::ConservativeUpperBound);
    let bad_flag_payload = FormPayload {
        element: FormElement::Circle2d,
        value_si: 25.0e-6,
        reference: FittedFeature::Circle2 { c: [0.0375, -0.0235], r: 0.015 },
        association: FormAssociation::MinimumZone,
        algorithm_id: "fit.circle2d.mz_vor@1.0.0".to_owned(),
        peak_index: outer[0],
        valley_index: inner[0],
        flags: flags_cub,
    };
    assert_eq!(
        verify_form_mz_circle(&bad_flag_payload, &outer, &inner, [0.0375, -0.0235], 0.015, 12.5e-6).unwrap_err().code,
        "NS-ANTI-GAME"
    );

    let bad_assoc_payload =
        FormPayload { association: FormAssociation::LeastSquares, flags: BTreeSet::new(), ..bad_flag_payload };
    assert_eq!(
        verify_form_mz_circle(&bad_assoc_payload, &outer, &inner, [0.0375, -0.0235], 0.015, 12.5e-6).unwrap_err().code,
        "NS-ANTI-GAME"
    );

    // 3. ZoneShape exact boundary (`contains(size.next_down()) == false`) & lowest-index tie-break (137 over 2911).
    let (pose, r_zone, origin) = build_tilted_zone_pose().unwrap();
    let pts = synth_zone_two_planes(4096, &r_zone, origin, 18.0e-6, 0x0520_9999);
    let usage = ZoneShape::TwoPlanes.usage(&pose, ZoneInput::Points(&pts)).unwrap();
    assert_eq!(usage.driving_index as usize, ZONE_DRIVING_PRIMARY, "lowest-index tie-break must pick 137 over 2911");
    assert_eq!(ZoneShape::TwoPlanes.contains(&pose, usage.size_m, ZoneInput::Points(&pts)), Ok(true));
    assert_eq!(ZoneShape::TwoPlanes.contains(&pose, usage.size_m.next_down(), ZoneInput::Points(&pts)), Ok(false));
}
