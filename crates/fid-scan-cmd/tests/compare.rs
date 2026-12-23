#![allow(clippy::unwrap_used)]
use fid_geo_frame::Rigid;
use fid_geo_ooc::{to_chunks, ChunkCache, LayoutParams, MemStore};
use fid_geo_types::{AttributeSet, FrameRef, Mesh, PointBuffer, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project, Selection};
use fid_uuid::Uuid;
fn fixture() -> Project {
    let frame = FrameRef::from_bytes([1; 16]);
    let mut p = Project::default();
    let pts = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
    let plate = Mesh::from_points(frame, &pts, &[[0, 1, 2], [0, 2, 3]]).unwrap();
    p.elements.insert(Uuid::from_u128(1), Element::Mesh(Box::new(plate)));
    let normals = [vec![0.; 4], vec![0.; 4], vec![1.; 4]];
    let c = PointCloud::new(
        frame,
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some(normals), ..Default::default() },
    )
    .unwrap();
    p.elements.insert(Uuid::from_u128(2), Element::Cloud(Box::new(Cloud::new(c))));
    let cloud = PointCloud::from_points(
        frame,
        &(0..100).map(|i| [0.005 + i as f64 * 0.001, 0.025, if i < 50 { 0.00015 } else { 0. }]).collect::<Vec<_>>(),
    )
    .unwrap();
    p.elements.insert(Uuid::from_u128(3), Element::Cloud(Box::new(Cloud::new(cloud))));
    p.elements.insert(Uuid::from_u128(4), Element::Alignment { from: frame, to: frame, pose: Rigid::IDENTITY });
    p
}
#[test]
fn references_share_a_field_schema_and_replay() {
    let mut p = fixture();
    let actual = Uuid::from_u128(3);
    for i in [1, 2] {
        let reference = Uuid::from_u128(i);
        p.invoke_cli(
            "compare",
            "surface-actual",
            &[
                "--actual",
                &actual.to_string(),
                "--reference",
                &reference.to_string(),
                "--method",
                "normal",
                "--max-distance",
                "0.2",
            ],
        )
        .unwrap();
        let id = p.journal.last().unwrap().outputs[0].0;
        let Element::Field { field, .. } = &p.elements[&id] else {
            assert!(matches!(p.elements[&id], Element::Field { .. }));
            return;
        };
        for k in 0..100 {
            let expected = if k < 50 { 0.00015 } else { 0. };
            assert!((field.value(k).unwrap() - expected).abs() < 1e-10);
        }
        let prov = std::str::from_utf8(field.provenance_json()).unwrap();
        // Part of the stored form: it may not follow the version of the program, or a release would make every
        // comparison of before unreadable.
        assert_eq!(field.provenance().kernel_version, "0.0.1");
        assert!(prov.contains(r#""nominal_kind":"actual""#));
        if i == 2 {
            assert!(prov.contains("reference_normal"));
        }
        p.invoke_cli("compare", "surface-bin", &["--field", &id.to_string(), "--bands", "0,0.0001"]).unwrap();
    }
    assert_eq!(p.journal.len(), 2);
    assert_eq!(
        p.invoke_cli(
            "compare",
            "surface-actual",
            &[
                "--actual",
                &actual.to_string(),
                "--reference",
                &actual.to_string(),
                "--method",
                "normal",
                "--max-distance",
                "0.2"
            ]
        )
        .unwrap_err()
        .code,
        "scan.cmp.reference_normals_missing"
    );
    let mut replay = fixture();
    for e in &p.journal {
        replay.replay(e).unwrap();
    }
}
#[test]
fn stream_invariance_and_stale_selection() {
    let mut p = fixture();
    let (actual, nominal, alignment) = (Uuid::from_u128(3), Uuid::from_u128(1), Uuid::from_u128(4));
    let raw = format!(
        r#"{{"actual":"{actual}","nominal":"{nominal}","alignment":"{alignment}","method":"normal","max_distance":0.005,"max_angle":1}}"#
    );
    p.invoke_mcp("compare_surface_cad", raw.as_bytes()).unwrap();
    for max_chunk_points in [5, 64] {
        let mut other = fixture();
        let store = MemStore::new();
        let manifest =
            to_chunks(&other.cloud(actual).unwrap().data, &store, &LayoutParams { max_chunk_points }).unwrap();
        other
            .invoke_chunked("compare_surface_cad", raw.as_bytes(), &manifest, &store, &ChunkCache::new(4 << 20))
            .unwrap();
        assert_eq!(other.journal, p.journal);
    }
    let sel = Uuid::from_u128(8);
    p.selections.insert(sel, Selection { target: actual, digest: fid_types::Digest::TOMBSTONE, mask: vec![true; 100] });
    let stale = raw.replace('}', &format!(r#","actual_selection":"{sel}"}}"#));
    assert_eq!(p.invoke_mcp("compare_surface_cad", stale.as_bytes()).unwrap_err().code, "scan.cmp.stale_selection");
    assert_eq!(p.journal.len(), 1);
}

// Match the analytic fixture used by SCAN.CMP.DEV.PRIM.
use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, EntityIx, Frame, Sense, SurfaceDef, SurfaceParams};
use std::f64::consts::FRAC_PI_2;
const X: [f64; 3] = [1., 0., 0.];
const Z: [f64; 3] = [0., 0., 1.];
fn sphere_body(radius: f64) -> Body {
    let mut bb = BodyBuilder::new([0x53; 16]);
    bb.add_vertex([0.0, 0.0, -radius], None);
    bb.add_vertex([0.0, 0.0, radius], None);
    let frame = Frame { origin: [0.0; 3], axis: [0.0, -1.0, 0.0], ref_dir: X };
    let c = CurveDef::analytic(CurveParams::Circle { frame, radius }).unwrap();
    bb.add_edge(Some(c), 0, 1, [-FRAC_PI_2, FRAC_PI_2], None);
    bb.add_coedge(0, Sense::Same, None, None);
    bb.add_coedge(0, Sense::Reversed, None, None);
    let l = bb.add_loop(vec![0, 1], true, None);
    let s = SurfaceParams::Sphere { frame: Frame { origin: [0.0; 3], axis: Z, ref_dir: X }, radius };
    let f = bb.add_face(SurfaceDef::analytic(s).unwrap(), Sense::Same, vec![l], None);
    bb.add_shell(vec![f], false);
    bb.build().unwrap()
}

#[test]
fn analytic_cad_matches_primitive_and_replays() {
    use fid_scan_cmp::{deviation, DevParams, DevResult, DevStatus, Method, NominalRef};
    let frame = FrameRef::from_bytes([1; 16]);
    let body = sphere_body(0.05);
    let mut base = fixture();
    let [actual, nominal, alignment, selection] = [5, 6, 4, 7].map(Uuid::from_u128);
    let pts = [[0.0501, 0., 0.], [0., 0.0499, 0.], [0., 0., 0.048], [0., 0.1, 0.]];
    let cloud = PointCloud::from_points(frame, &pts).unwrap();
    base.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(cloud))));
    let digest = base.elements[&actual].digest();
    base.elements.insert(nominal, Element::Cad { body: Box::new(body.clone()), frame });
    base.selections.insert(selection, Selection { target: actual, digest, mask: vec![true, true, false, true] });
    let mut p = base.clone();
    p.invoke_cli(
        "compare",
        "surface-cad",
        &[
            "--actual",
            &actual.to_string(),
            "--nominal",
            &nominal.to_string(),
            "--alignment",
            &alignment.to_string(),
            "--actual-selection",
            &selection.to_string(),
            "--method",
            "normal",
            "--max-distance",
            "5 mm",
            "--max-angle",
            "45 deg",
            "--json",
        ],
    )
    .unwrap();
    let id = p.journal[0].outputs[0].0;
    let field = match &p.elements[&id] {
        Element::Field { field, .. } => Some(field),
        _ => None,
    }
    .unwrap();
    let face = match body.lookup(body.faces()[0].id()) {
        Some(EntityIx::Face(f)) => Some(f),
        _ => None,
    }
    .unwrap();
    let target = fid_geo_dist::FaceSetTarget::new(&body, frame, &[face]).unwrap();
    for (i, &pt) in pts[..2].iter().enumerate() {
        let primitive = deviation(
            pt,
            None,
            NominalRef::Cad(&target),
            &DevParams { method: Method::Normal, max_distance: 0.005, max_angle: std::f64::consts::FRAC_PI_4 },
        )
        .unwrap();
        assert_eq!(primitive, DevResult::Valid(field.value(i).unwrap()));
    }
    assert_eq!(field.status(2), Some(DevStatus::Excluded));
    assert_eq!(field.status(3), Some(DevStatus::NoMatch));
    assert_eq!(field.provenance().actual_digest, digest);
    assert_eq!(field.provenance().nominal_digest, p.elements[&nominal].digest());
    assert_eq!(field.provenance().alignment_digest, p.elements[&alignment].digest());
    for edges in ["0.1,0.1", "NaN,1", "0,inf"] {
        let err = p.invoke_cli("compare", "surface-bin", &["--field", &id.to_string(), "--bands", edges]).unwrap_err();
        assert_eq!(err.code, "scan.cmp.bad_band_set");
    }
    base.replay(&p.journal[0]).unwrap();
    assert_eq!(base.journal, p.journal);
}

#[test]
fn actual_plate_mesh_and_oriented_cloud_agree() {
    let frame = FrameRef::from_bytes([31; 16]);
    let mut nominal = Vec::new();
    let mut actual = Vec::new();
    let mut tris = Vec::new();
    for j in 0..=10 {
        for i in 0..=20 {
            let (x, y) = (i as f64 * 0.01, j as f64 * 0.01);
            nominal.push([x, y, 0.]);
            actual.push([x, y, if (5..=10).contains(&i) && (2..=7).contains(&j) { 0.00015 } else { 0. }]);
            if i < 20 && j < 10 {
                let a = j * 21 + i;
                tris.extend([[a, a + 1, a + 21], [a + 1, a + 22, a + 21]]);
            }
        }
    }
    let mut p = Project::default();
    let [first, second, cloud] = [100, 101, 102].map(Uuid::from_u128);
    p.elements.insert(first, Element::Mesh(Box::new(Mesh::from_points(frame, &nominal, &tris).unwrap())));
    p.elements.insert(second, Element::Mesh(Box::new(Mesh::from_points(frame, &actual, &tris).unwrap())));
    let normals = [vec![0.; nominal.len()], vec![0.; nominal.len()], vec![1.; nominal.len()]];
    let reference = PointCloud::new(
        frame,
        PointBuffer::from_points(&nominal),
        AttributeSet { normal: Some(normals), ..Default::default() },
    )
    .unwrap();
    p.elements.insert(cloud, Element::Cloud(Box::new(Cloud::new(reference))));
    for id in [first, cloud] {
        p.invoke_cli(
            "compare",
            "surface-actual",
            &[
                "--actual",
                &second.to_string(),
                "--reference",
                &id.to_string(),
                "--method",
                "normal",
                "--max-distance",
                "0.002",
                "--json",
            ],
        )
        .unwrap();
        let output = p.journal.last().unwrap().outputs[0].0;
        let f = match &p.elements[&output] {
            Element::Field { field, .. } => Some(field),
            _ => None,
        }
        .unwrap();
        for (i, expected) in actual.iter().enumerate() {
            assert!((f.value(i).unwrap() - expected[2]).abs() <= 1e-6);
        }
    }
}

#[test]
fn repeated_comparison_requires_the_original_field_owner() {
    let mut p = fixture();
    let actual = Uuid::from_u128(3).to_string();
    let reference = Uuid::from_u128(1).to_string();
    let args = ["--actual", &actual, "--reference", &reference, "--method", "normal", "--max-distance", "0.2"];
    let run = |p: &mut Project| p.invoke_cli("compare", "surface-actual", &args);
    assert_eq!(run(&mut p).unwrap(), run(&mut p).unwrap());
    let (id, digest) = p.journal[0].outputs[0];
    if let Some(Element::Field { actual, .. }) = p.elements.get_mut(&id) {
        *actual = Uuid::from_u128(2);
    }
    assert_eq!(p.elements[&id].digest(), digest);
    assert_eq!(run(&mut p).unwrap_err().code, "scan.id_collision");
    assert_eq!(p.journal.len(), 2);
}
