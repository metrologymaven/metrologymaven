//! End-to-end verification tests for `fid-hal-ipp-dme` (Wave 8.1):
//! - Full H1-gated I++ DME v1.4+ virtual CMM session (`StartSession` -> `Home` -> `EnumTools` ->
//!   `ChangeTool` -> `SetProp`/`GetProp` -> `SetCoordSystem`/`SetCsyTransformation` -> `GoTo` ->
//!   `PtMeas` + `ScanOnCircle` + `ScanOnLine` -> `EndSession`)
//! - Sub-picometre (`<= 0.01 pm`) `fid-fit` `SphereLs` / `PlaneLs` / `CylinderLs` certification of
//!   the emitted `fid-hal-idl` `ProbePoint`s
//! - Mandatory H1 motion gate fail-closed tests (missing token, tampered coordinate, replayed tag,
//!   wrong session/envelope key)
//! - Deterministic swept-trajectory collision interlock (`CollisionZone` -> `Faulted` -> `ClearAllErrors`)
//! - Unqualified tip refusal via `fid_hal_idl::caps::tactile::select_tip`
//! - Genuine `fid-pkg` ZIP Result Package export + `PackageReader::open` / `verify_all()` + D0 replay

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Cursor;

use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;
use fid_fit::ls_rnd::{default_params as rnd_default_params, SphereLs};
use fid_hal_idl::base::error::DeviceText;
use fid_hal_idl::caps::tactile::TipInfo;
use fid_hal_idl::units::{Quantity, SiUnit};
use fid_hal_idl::UntrustedText;
use fid_hal_ipp_dme::cmm::VirtualTarget;
use fid_hal_ipp_dme::{
    export_session_package, parse_command_line, CollisionZone, ExportMetadata, IppError, IppResponse, MachineEnvelope,
    MotionGateAuthority, SessionState, VirtualCmm, VirtualCmmConfig,
};
use fid_pkg::reader::PackageReader;
use fid_types::Digest;
use fid_uuid::Uuid;

fn test_envelope() -> MachineEnvelope {
    MachineEnvelope {
        min_m: [0.0, 0.0, 0.0],
        max_m: [0.600, 0.600, 0.400],
        home_m: [0.050, 0.050, 0.350],
        max_goto_speed_m_s: 0.250,
        max_meas_speed_m_s: 0.025,
        collision_zones: vec![CollisionZone {
            id: "clamp_west".to_owned(),
            min_m: [0.400, 0.400, 0.000],
            max_m: [0.500, 0.500, 0.200],
        }],
    }
}

fn test_tips() -> Vec<TipInfo> {
    vec![
        TipInfo {
            tip_id: UntrustedText::new("T1A0B0_R2MM"),
            radius: Quantity::new(0.002, SiUnit::Metre).unwrap(),
            qualification_ref: Some(DeviceText::new("qual:cert-2026-001")),
        },
        TipInfo {
            tip_id: UntrustedText::new("T2_UNQUALIFIED"),
            radius: Quantity::new(0.001, SiUnit::Metre).unwrap(),
            qualification_ref: None,
        },
    ]
}

fn test_session_id() -> Uuid {
    Uuid::parse("11111111-2222-5333-8444-555555555555").unwrap()
}

fn make_cmm_and_auth() -> (VirtualCmm, MotionGateAuthority) {
    let env = test_envelope();
    let env_digest = env.digest();
    let sid = test_session_id();
    let auth = MotionGateAuthority::new([0x42; 32], sid, env_digest).expect("authority");
    let cfg = VirtualCmmConfig {
        session_id: sid,
        envelope: env,
        tips: test_tips(),
        targets: vec![
            // Datum plane z = 50 mm
            VirtualTarget::Plane { point_m: [0.200, 0.200, 0.050], normal: [0.0, 0.0, 1.0] },
            // Precision tooling sphere centered at (150, 150, 150) mm, radius 20 mm
            VirtualTarget::Sphere { center_m: [0.150, 0.150, 0.150], radius_m: 0.020 },
            // Precision bore cylinder along Z at (300, 200, z) mm, radius 15 mm
            VirtualTarget::Cylinder { point_m: [0.300, 0.200, 0.100], axis: [0.0, 0.0, 1.0], radius_m: 0.015 },
        ],
        initial_clock_ns: 1_700_000_000_000_000_000,
        clock_step_ns: 1_000_000,
    };
    let cmm = VirtualCmm::new(cfg, auth.clone()).expect("VirtualCmm::new");
    (cmm, auth)
}

fn run_gated(cmm: &mut VirtualCmm, auth: &MotionGateAuthority, line: &str) -> Vec<IppResponse> {
    let cmd = parse_command_line(line).expect("parse wire line");
    let tok = if cmd.command.requires_motion_gate() {
        Some(auth.authorize("operator.alice", &cmd).expect("authorize"))
    } else {
        None
    };
    cmm.execute(&cmd, tok.as_ref())
}

#[test]
fn full_virtual_cmm_session_fits_to_sub_picometre_and_roundtrips_fid_pkg() {
    let (mut cmm, auth) = make_cmm_and_auth();

    // 1. Open session, home, list tools, select qualified tip, configure properties.
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00001 StartSession()").last(),
        Some(IppResponse::Complete { tag: 1 })
    ));
    assert_eq!(cmm.state(), SessionState::SessionOpen);

    assert!(matches!(run_gated(&mut cmm, &auth, "00002 Home()").last(), Some(IppResponse::Complete { tag: 2 })));
    assert_eq!(cmm.state(), SessionState::Homed);

    let enum_resps = run_gated(&mut cmm, &auth, "00003 EnumTools()");
    assert!(enum_resps
        .iter()
        .any(|r| matches!(r, IppResponse::Data { payload, .. } if payload.contains("T1A0B0_R2MM"))));

    assert!(matches!(
        run_gated(&mut cmm, &auth, "00004 ChangeTool(\"T1A0B0_R2MM\")").last(),
        Some(IppResponse::Complete { tag: 4 })
    ));
    assert_eq!(cmm.state(), SessionState::ToolReady);

    assert!(matches!(
        run_gated(&mut cmm, &auth, "00005 SetProp(Tool.GoToPar.Speed(120.0), Tool.PtMeasPar.Speed(8.0))").last(),
        Some(IppResponse::Complete { tag: 5 })
    ));
    let get_prop = run_gated(&mut cmm, &auth, "00006 GetProp(Tool.GoToPar.Speed(), Tool.PtMeasPar.Speed())");
    assert!(get_prop.iter().any(|r| matches!(r, IppResponse::Data { payload, .. } if payload.contains("120.000000"))));

    // 2. Probe 6 points on Datum Plane z = 50 mm via ScanOnLine.
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00007 GoTo(X(180.0), Y(180.0), Z(80.0))").last(),
        Some(IppResponse::Complete { tag: 7 })
    ));
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00008 ScanOnLine(180.0, 180.0, 50.0, 220.0, 180.0, 50.0, 0, 0, 1, 10.0)").last(),
        Some(IppResponse::Complete { tag: 8 })
    ));
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00009 ScanOnLine(180.0, 220.0, 50.0, 220.0, 220.0, 50.0, 0, 0, 1, 10.0)").last(),
        Some(IppResponse::Complete { tag: 9 })
    ));
    let plane_end = cmm.probe_points().len();
    assert_eq!(plane_end, 10);

    // 3. Probe tooling sphere at (150, 150, 150) mm, r = 20 mm from 6 orthogonal & oblique directions.
    let sphere_dirs = [
        (170.0, 150.0, 150.0, 1.0, 0.0, 0.0),
        (130.0, 150.0, 150.0, -1.0, 0.0, 0.0),
        (150.0, 170.0, 150.0, 0.0, 1.0, 0.0),
        (150.0, 130.0, 150.0, 0.0, -1.0, 0.0),
        (150.0, 150.0, 170.0, 0.0, 0.0, 1.0),
        (150.0, 150.0, 130.0, 0.0, 0.0, -1.0),
    ];
    for (tag, &(x, y, z, i, j, k)) in (10u32..).zip(sphere_dirs.iter()) {
        let line = format!("{tag:05} PtMeas(X({x:.3}), Y({y:.3}), Z({z:.3}), IJK({i:.6}, {j:.6}, {k:.6}))");
        assert!(matches!(run_gated(&mut cmm, &auth, &line).last(), Some(IppResponse::Complete { .. })));
    }
    let sphere_end = cmm.probe_points().len();
    assert_eq!(sphere_end - plane_end, 6);

    // 4. Scan cylinder at (300, 200, z) mm, r = 15 mm at two axial levels via ScanOnCircle.
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00016 GoTo(X(300.0), Y(200.0), Z(180.0))").last(),
        Some(IppResponse::Complete { tag: 16 })
    ));
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00017 ScanOnCircle(300.0, 200.0, 120.0, 315.0, 200.0, 120.0, 0, 0, 1, 360.0, 8.0)")
            .last(),
        Some(IppResponse::Complete { tag: 17 })
    ));
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00018 ScanOnCircle(300.0, 200.0, 160.0, 315.0, 200.0, 160.0, 0, 0, 1, 360.0, 8.0)")
            .last(),
        Some(IppResponse::Complete { tag: 18 })
    ));
    assert!(matches!(run_gated(&mut cmm, &auth, "00019 EndSession()").last(), Some(IppResponse::Complete { tag: 19 })));
    assert_eq!(cmm.state(), SessionState::Idle);

    // 5. Certify emitted `fid-hal-idl` ProbePoints directly with D0 `fid-fit` to <= 0.01 pm!
    let pack = |pts: &[fid_hal_idl::caps::tactile::ProbePoint]| -> Vec<f64> {
        let mut xyz = Vec::with_capacity(pts.len() * 3);
        for p in pts {
            xyz.push(p.position[0].value());
            xyz.push(p.position[1].value());
            xyz.push(p.position[2].value());
        }
        xyz
    };
    let plane_xyz = pack(&cmm.probe_points()[..plane_end]);
    let plane_fit =
        PlaneLs.fit(&PointsView::new(&plane_xyz, None).unwrap(), &FitParams::new(Method::LeastSquares), None).unwrap();
    assert!(plane_fit.stats.rms <= 1e-14, "plane rms {:e} > 0.01 pm", plane_fit.stats.rms);

    let sph_xyz = pack(&cmm.probe_points()[plane_end..sphere_end]);
    let sph_fit = SphereLs.fit(&PointsView::new(&sph_xyz, None).unwrap(), &rnd_default_params(), None).unwrap();
    assert!(sph_fit.stats.rms <= 1e-14, "sphere rms {:e} > 0.01 pm", sph_fit.stats.rms);
    assert!(matches!(sph_fit.feature, FittedFeature::Sphere { r, .. } if (r - 0.020).abs() <= 1e-14));

    let cyl_xyz = pack(&cmm.probe_points()[sphere_end..]);
    let cyl_fit = CylinderLs
        .fit(&PointsView::new(&cyl_xyz, None).unwrap(), &FitParams::new(Method::LeastSquares), Some(1))
        .unwrap();
    assert!(cyl_fit.stats.rms <= 1e-14, "cylinder rms {:e} > 0.01 pm", cyl_fit.stats.rms);
    assert!(matches!(cyl_fit.feature, FittedFeature::Cylinder { r, .. } if (r - 0.015).abs() <= 1e-14));

    // 6. Export genuine D0 `fid-pkg` Result Package and verify end-to-end with `PackageReader`!
    let meta = ExportMetadata {
        created_by: "fid-hal-ipp-dme-test".to_owned(),
        profile_digest: Digest::parse("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .unwrap(),
        kernel_manifest_digest: Digest::parse(
            "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        )
        .unwrap(),
    };
    let pkg1 = export_session_package(&cmm, &meta).expect("export fid-pkg");
    let pkg2 = export_session_package(&cmm, &meta).expect("export deterministic replay");
    assert_eq!(pkg1.container, pkg2.container, "exported fid-pkg ZIP must be byte-identical (D0)");

    let mut reader = PackageReader::open(Cursor::new(pkg1.container.as_slice())).expect("PackageReader::open");
    reader.verify_all().expect("PackageReader::verify_all");
    let transcript_json = reader
        .read_member("journal/ipp-dme-transcript.json", 4 * 1024 * 1024)
        .expect("read transcript")
        .expect("transcript present");
    let points_json = reader
        .read_member("points/tactile-probes.json", 4 * 1024 * 1024)
        .expect("read points")
        .expect("points present");
    assert!(String::from_utf8(transcript_json).unwrap().contains("operator.alice"));
    assert!(String::from_utf8(points_json).unwrap().contains("T1A0B0_R2MM"));
}

#[test]
fn h1_motion_gate_collision_interlock_and_unqualified_tip_fail_closed() {
    let (mut cmm, auth) = make_cmm_and_auth();
    run_gated(&mut cmm, &auth, "00001 StartSession()");

    // 1. Unauthorized Home() (no H1 token) -> MUST fail closed with I++ DME error 0514!
    let home_cmd = parse_command_line("00002 Home()").unwrap();
    let res = cmm.execute(&home_cmd, None);
    assert!(matches!(res.as_slice(), [IppResponse::Error { code: 514, .. }]));
    assert_eq!(cmm.state(), SessionState::SessionOpen);
    assert_eq!(cmm.denied_motion_count(), 1);

    // 2. Authorized Home() succeeds; unqualified tip MUST fail closed (code 1005)!
    assert!(matches!(run_gated(&mut cmm, &auth, "00003 Home()").last(), Some(IppResponse::Complete { tag: 3 })));
    let bad_tip = run_gated(&mut cmm, &auth, "00004 ChangeTool(\"T2_UNQUALIFIED\")");
    assert!(matches!(bad_tip.as_slice(), [IppResponse::Error { code: 1005, .. }]));
    assert_eq!(cmm.state(), SessionState::Homed);

    // Select qualified tip.
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00005 ChangeTool(\"T1A0B0_R2MM\")").last(),
        Some(IppResponse::Complete { tag: 5 })
    ));

    // 3. Tampered GoTo coordinate using a token authorized for a DIFFERENT coordinate -> 0514!
    let legit_goto = parse_command_line("00006 GoTo(X(100.0), Y(100.0), Z(250.0))").unwrap();
    let tampered_goto = parse_command_line("00006 GoTo(X(100.5), Y(100.0), Z(250.0))").unwrap();
    let legit_tok = auth.authorize("operator.bob", &legit_goto).unwrap();
    let res_tamper = cmm.execute(&tampered_goto, Some(&legit_tok));
    assert!(matches!(res_tamper.as_slice(), [IppResponse::Error { code: 514, .. }]));
    assert_eq!(cmm.head_pos_m(), [0.050, 0.050, 0.350], "head must not move on tampered token");

    // 4. Replaying an already-spent tag (00006) -> BadTag error 0001!
    let res_replay = cmm.execute(&legit_goto, Some(&legit_tok));
    assert!(matches!(res_replay.as_slice(), [IppResponse::Error { code: 1, .. }]));

    // 5. Out-of-envelope GoTo (X = 750 mm > 600 mm) -> error 0513, zero motion!
    let res_oob = run_gated(&mut cmm, &auth, "00007 GoTo(X(750.0), Y(100.0), Z(250.0))");
    assert!(matches!(res_oob.as_slice(), [IppResponse::Error { code: 513, .. }]));
    assert_eq!(cmm.head_pos_m(), [0.050, 0.050, 0.350]);

    // 6. Swept-path collision through keep-out box `clamp_west` ([400..500, 400..500, 0..200] mm):
    //    First move to (350, 450, 100) mm (clear), then try sweeping straight through to (550, 450, 100) mm!
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00008 GoTo(X(350.0), Y(450.0), Z(100.0))").last(),
        Some(IppResponse::Complete { tag: 8 })
    ));
    let res_col = run_gated(&mut cmm, &auth, "00009 GoTo(X(550.0), Y(450.0), Z(100.0))");
    assert!(matches!(res_col.as_slice(), [IppResponse::Error { severity: 2, code: 514, .. }]));
    assert_eq!(cmm.state(), SessionState::Faulted, "collision must fault CMM interlock");
    assert_eq!(cmm.head_pos_m(), [0.350, 0.450, 0.100], "head must stay at safe pre-move pose");

    // Subsequent motion while Faulted MUST be refused until ClearAllErrors()!
    let res_faulted = run_gated(&mut cmm, &auth, "00010 GoTo(X(200.0), Y(200.0), Z(250.0))");
    assert!(matches!(res_faulted.as_slice(), [IppResponse::Error { code: 506, .. }]));
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00011 ClearAllErrors()").last(),
        Some(IppResponse::Complete { tag: 11 })
    ));
    assert_eq!(cmm.state(), SessionState::ToolReady);
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00012 GoTo(X(200.0), Y(200.0), Z(250.0))").last(),
        Some(IppResponse::Complete { tag: 12 })
    ));
}

#[test]
fn part_csy_transformation_and_parser_hostile_input_checks() {
    let (mut cmm, auth) = make_cmm_and_auth();
    run_gated(&mut cmm, &auth, "00001 StartSession()");
    run_gated(&mut cmm, &auth, "00002 Home()");
    run_gated(&mut cmm, &auth, "00003 ChangeTool(\"T1A0B0_R2MM\")");

    // Place PartCsy origin directly at the tooling sphere center (150, 150, 150) mm with 90 deg Z rotation!
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00004 SetCsyTransformation(PartCsy, 150.0, 150.0, 150.0, 0.0, 0.0, 90.0)").last(),
        Some(IppResponse::Complete { tag: 4 })
    ));
    assert!(matches!(
        run_gated(&mut cmm, &auth, "00005 SetCoordSystem(PartCsy)").last(),
        Some(IppResponse::Complete { tag: 5 })
    ));
    // Probe +X of PartCsy at (20, 0, 0) mm -> maps to (150, 170, 150) mm in MachineCsy, hitting the r=20 mm sphere!
    let res = run_gated(&mut cmm, &auth, "00006 PtMeas(X(20.0), Y(0.0), Z(0.0), IJK(1, 0, 0))");
    assert!(matches!(res.last(), Some(IppResponse::Complete { tag: 6 })));
    assert_eq!(cmm.probe_points().len(), 1);
    let pt = &cmm.probe_points()[0];
    assert!((pt.position[0].value() - 0.150).abs() <= 1e-12);
    assert!((pt.position[1].value() - 0.170).abs() <= 1e-12);
    assert!((pt.position[2].value() - 0.150).abs() <= 1e-12);

    // Hostile wire parser inputs fail closed.
    assert!(matches!(parse_command_line("00000 StartSession()"), Err(IppError::BadTag { .. })));
    assert!(matches!(parse_command_line("0001 StartSession()"), Err(IppError::BadTag { .. })));
    assert!(matches!(parse_command_line("00001 GoTo(X(NaN))"), Err(IppError::InvalidArgument { .. })));
    assert!(matches!(
        parse_command_line("00001 PtMeas(X(1), Y(2), Z(3), IJK(0, 0, 0))"),
        Err(IppError::InvalidArgument { .. })
    ));
    assert!(matches!(parse_command_line("00001 EvilCmd()"), Err(IppError::UnknownCommand { .. })));
    assert!(matches!(parse_command_line("00001 StartSession(\x00)"), Err(IppError::InvalidCharacter)));
    assert!(matches!(parse_command_line("00001 OnMoveReportE(X(), X())"), Err(IppError::InvalidArgument { .. })));
}

#[test]
fn d052_regressions_authority_binding_scan_overflow_bounds_digest_and_secret_redaction() {
    use fid_hal_ipp_dme::{segment_intersects_aabb, IppCommand, PropKey, TaggedCommand};

    // 1. Blocker 1: VirtualCmm::new MUST reject mismatched authority session_id or envelope_digest.
    let env = test_envelope();
    let other_sid = Uuid::parse("99999999-2222-5333-8444-555555555555").unwrap();
    let wrong_sid_auth = MotionGateAuthority::new([0x42; 32], other_sid, env.digest()).unwrap();
    let cfg = VirtualCmmConfig {
        session_id: test_session_id(),
        envelope: env.clone(),
        tips: test_tips(),
        targets: vec![],
        initial_clock_ns: 1000,
        clock_step_ns: 100,
    };
    assert!(matches!(
        VirtualCmm::new(cfg.clone(), wrong_sid_auth),
        Err(IppError::MotionGateDenied { reason: "authority_session_mismatch" })
    ));

    let mut clean_env = env.clone();
    clean_env.collision_zones.clear();
    let wrong_env_auth = MotionGateAuthority::new([0x42; 32], test_session_id(), clean_env.digest()).unwrap();
    assert!(matches!(
        VirtualCmm::new(cfg, wrong_env_auth),
        Err(IppError::MotionGateDenied { reason: "authority_envelope_mismatch" })
    ));

    // 2. Secret key redaction in Debug + wrong key / wrong operator / token reuse across tags!
    let (mut cmm, auth) = make_cmm_and_auth();
    let dbg_str = format!("{auth:?}");
    assert!(dbg_str.contains("<redacted>"));
    assert!(!dbg_str.contains("66, 66, 66"));

    let wrong_key_auth = MotionGateAuthority::new([0x99; 32], test_session_id(), env.digest()).unwrap();
    run_gated(&mut cmm, &auth, "00001 StartSession()");
    let home_cmd = parse_command_line("00002 Home()").unwrap();
    let bad_key_tok = wrong_key_auth.authorize("operator.mallory", &home_cmd).unwrap();
    assert!(matches!(cmm.execute(&home_cmd, Some(&bad_key_tok)).as_slice(), [IppResponse::Error { code: 514, .. }]));

    // Operator tampering on a valid token -> invalid MAC (0514)!
    let home_cmd3 = parse_command_line("00003 Home()").unwrap();
    let mut tampered_op_tok = auth.authorize("operator.alice", &home_cmd3).unwrap();
    tampered_op_tok.operator_id = UntrustedText::new("operator.mallory");
    assert!(matches!(
        cmm.execute(&home_cmd3, Some(&tampered_op_tok)).as_slice(),
        [IppResponse::Error { code: 514, .. }]
    ));

    // Authorize tag 4 cleanly, then try reusing tag 4's token on tag 5 -> denied (0514)!
    let home_cmd4 = parse_command_line("00004 Home()").unwrap();
    let tok4 = auth.authorize("operator.alice", &home_cmd4).unwrap();
    assert!(matches!(cmm.execute(&home_cmd4, Some(&tok4)).last(), Some(IppResponse::Complete { tag: 4 })));
    let home_cmd5 = parse_command_line("00005 Home()").unwrap();
    assert!(matches!(cmm.execute(&home_cmd5, Some(&tok4)).as_slice(), [IppResponse::Error { code: 514, .. }]));

    run_gated(&mut cmm, &auth, "00006 ChangeTool(\"T1A0B0_R2MM\")");

    // 3. Blocker 2: Hostile tiny step_w_mm (1e-300 and 1e-322) must fail closed with error 0003
    //    (NEVER panic in debug, NEVER wrap to 0 points in release!).
    for (tag, tiny) in [(7u32, "1e-300"), (8u32, "1e-322")] {
        let line = format!("{tag:05} ScanOnLine(180.0, 180.0, 50.0, 220.0, 180.0, 50.0, 0, 0, 1, {tiny})");
        let resp = run_gated(&mut cmm, &auth, &line);
        assert!(matches!(resp.as_slice(), [IppResponse::Error { code: 3, .. }]), "got {resp:?}");
    }
    let tiny_circ = run_gated(
        &mut cmm,
        &auth,
        "00009 ScanOnCircle(300.0, 200.0, 120.0, 315.0, 200.0, 120.0, 0, 0, 1, 90.0, 1e-322)",
    );
    assert!(matches!(tiny_circ.as_slice(), [IppResponse::Error { code: 3, .. }]));

    // 4. Blocker 3: Programmatic SetProp NaN / negative values fail closed, and reduced-speed
    //    envelope clamps default ControllerProps speeds on VirtualCmm::new!
    let bad_nan_prop =
        TaggedCommand { tag: 10, command: IppCommand::SetProp { entries: vec![(PropKey::GoToSpeedMmS, f64::NAN)] } };
    assert!(matches!(cmm.execute(&bad_nan_prop, None).as_slice(), [IppResponse::Error { code: 3, .. }]));
    let bad_neg_prop =
        TaggedCommand { tag: 11, command: IppCommand::SetProp { entries: vec![(PropKey::PtMeasApproachMm, -5.0)] } };
    assert!(matches!(cmm.execute(&bad_neg_prop, None).as_slice(), [IppResponse::Error { code: 3, .. }]));

    let mut slow_env = test_envelope();
    slow_env.max_goto_speed_m_s = 0.020;
    slow_env.max_meas_speed_m_s = 0.002;
    let slow_auth = MotionGateAuthority::new([0x55; 32], test_session_id(), slow_env.digest()).unwrap();
    let slow_cmm = VirtualCmm::new(
        VirtualCmmConfig {
            session_id: test_session_id(),
            envelope: slow_env,
            tips: test_tips(),
            targets: vec![],
            initial_clock_ns: 1000,
            clock_step_ns: 100,
        },
        slow_auth,
    )
    .unwrap();
    assert!(slow_cmm.props().goto_speed_m_s <= 0.020);
    assert!(slow_cmm.props().ptmeas_speed_m_s <= 0.002);

    // 5. Blocker 4: transcript_digest MUST depend on authorizing operator_id (and C6-escape bidi).
    let (mut cmm_a, auth_a) = make_cmm_and_auth();
    let (mut cmm_b, auth_b) = make_cmm_and_auth();
    let start = parse_command_line("00001 StartSession()").unwrap();
    let home = parse_command_line("00002 Home()").unwrap();
    cmm_a.execute(&start, None);
    cmm_b.execute(&start, None);
    let tok_a = auth_a.authorize("operator.alice", &home).unwrap();
    let tok_b = auth_b.authorize("operator.bob\u{202E}evil", &home).unwrap();
    cmm_a.execute(&home, Some(&tok_a));
    cmm_b.execute(&home, Some(&tok_b));
    assert_ne!(
        cmm_a.transcript_digest().unwrap(),
        cmm_b.transcript_digest().unwrap(),
        "transcript_digest must commit to operator_id"
    );
    assert!(
        cmm_b.transcript()[1].operator_id.as_deref().unwrap().contains("\\u{202e}"),
        "hostile operator_id must be C6-escaped"
    );

    // 6. Nit 2: segment_intersects_aabb fails closed on NaN and handles subnormal d safely.
    assert!(segment_intersects_aabb([f64::NAN, 0.5, 0.5], [1.0, 0.5, 0.5], [0.0; 3], [1.0; 3]));
    assert!(segment_intersects_aabb([1.0, 0.5, 0.5], [1.0 - 1e-320, 0.5, 0.5], [0.0; 3], [1.0; 3]));
    assert!(!segment_intersects_aabb([2.0, 0.5, 0.5], [2.0 - 1e-320, 0.5, 0.5], [0.0; 3], [1.0; 3]));

    // 7. Mid-scan TargetMiss rollback leaves head_pos_m and probe_points unchanged.
    let head_before = cmm.head_pos_m();
    let pts_before = cmm.probe_points().len();
    // Scan line at z = 300 mm where no virtual target exists -> TargetMiss (1502), zero partial state!
    let miss_res =
        run_gated(&mut cmm, &auth, "00012 ScanOnLine(100.0, 100.0, 300.0, 120.0, 100.0, 300.0, 0, 0, 1, 5.0)");
    assert!(matches!(miss_res.as_slice(), [IppResponse::Error { code: 1502, .. }]));
    assert_eq!(cmm.head_pos_m(), head_before);
    assert_eq!(cmm.probe_points().len(), pts_before);

    // 8. Secret key bytes must NEVER appear inside exported fid-pkg ZIP!
    let meta = ExportMetadata {
        created_by: "test".to_owned(),
        profile_digest: Digest::parse("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .unwrap(),
        kernel_manifest_digest: Digest::parse(
            "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        )
        .unwrap(),
    };
    let pkg = export_session_package(&cmm_a, &meta).unwrap();
    assert!(!pkg.container.windows(32).any(|w| w == [0x42; 32]));
}
