use crate::{decode, failure, geometry, hostile, key, over_budget, M, MM};
use fid_io_vendor_dim::{DimError, DimFormat, GeomShape, LengthUnit};
use std::f64::consts::FRAC_PI_2;

/// Joins `code value` pairs, one pair a line, into the two-line groups of a DXF file.
fn groups(pairs: &str) -> String {
    pairs
        .lines()
        .map(|l| l.trim_start())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (code, value) = l.split_once(' ').unwrap_or((l, ""));
            format!("{code:>3}\n{value}\n")
        })
        .collect()
}

fn drawing(units: &str, entities: &str) -> String {
    groups(&format!(
        "0 SECTION\n2 HEADER\n9 $ACADVER\n1 AC1032\n9 $INSUNITS\n70 {units}\n0 ENDSEC\n\
         0 SECTION\n2 ENTITIES\n{entities}\n0 ENDSEC\n0 EOF"
    ))
}

fn one(entity: &str) -> GeomShape {
    let mut g = geometry(&drawing("6", entity), "a.dxf", None);
    assert_eq!(g.entities.len(), 1, "{:?}", g.skipped);
    g.entities.remove(0).shape
}

fn close(a: [f64; 3], b: [f64; 3]) {
    assert!(a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-15), "{a:?} != {b:?}");
}

#[test]
fn points_lines_and_faces_are_in_world_coordinates() {
    let g = geometry(
        &drawing(
            "4",
            "0 POINT\n5 1F\n8 Holes\n10 1.5\n20 -2\n30 3e1\n210 0\n220 0\n230 -1\n\
             0 LINE\n8 0\n10 0\n20 0\n30 0\n11 25.4\n21 0\n31 1\n\
             0 3DFACE\n10 0\n20 0\n30 0\n11 1\n21 0\n31 0\n12 1\n22 1\n32 0\n13 1\n23 1\n33 0\n70 5",
        ),
        "a.dxf",
        None,
    );
    assert_eq!(g.unit.unit(), LengthUnit::Mm);
    assert_eq!(g.metadata.get("acadver"), Some(&key("AC1032")));
    assert_eq!((g.entities[0].name.clone(), g.entities[0].group.clone()), (Some(key("1F")), Some(key("Holes"))));
    assert_eq!(g.entities[0].shape, GeomShape::Point([0.0015, -0.002, 0.03]));
    assert_eq!(g.entities[1].shape, GeomShape::Segment { start_m: [0.0; 3], end_m: [0.0254, 0.0, 0.001] });
    let GeomShape::Face { corners_m, invisible_edges } = &g.entities[2].shape else { panic!() };
    assert_eq!((corners_m[2], corners_m[3], *invisible_edges), ([0.001, 0.001, 0.0], [0.001, 0.001, 0.0], 5));
    assert!(g.skipped.is_empty() && g.notes.is_empty());
}

#[test]
fn units_come_from_the_file_or_the_caller_and_are_never_assumed() {
    let point = "0 POINT\n10 1\n20 0\n30 0";
    let x = |units: &str, given| match geometry(&drawing(units, point), "a.dxf", given).entities[0].shape {
        GeomShape::Point([x, ..]) => x,
        _ => panic!(),
    };
    for (code, metres) in
        [("1", 0.0254), ("2", 0.3048), ("4", 1e-3), ("5", 0.01), ("6", 1.0), ("9", 2.54e-5), ("12", 1e-9), ("13", 1e-6)]
    {
        assert_eq!(x(code, None), metres, "$INSUNITS {code}");
    }
    assert_eq!(x("0", MM), 0.001);
    assert_eq!(x("4", MM), 0.001);
    assert_eq!(failure(&drawing("0", point), "a.dxf", None), "unit_required");
    assert_eq!(failure(&drawing("1", point), "a.dxf", MM), "unit_conflict");
    assert_eq!(failure(&drawing("3", point), "a.dxf", MM), "unsupported_variant");
    assert_eq!(failure(&drawing("21", point), "a.dxf", None), "unsupported_variant");
    assert_eq!(failure(&drawing("25", point), "a.dxf", None), "dxf_bad_insunits");
    let bare = groups(&format!("0 SECTION\n2 ENTITIES\n{point}\n0 ENDSEC\n0 EOF"));
    assert_eq!(failure(&bare, "a.dxf", None), "unit_required");
    assert_eq!(geometry(&bare, "a.dxf", M).entities.len(), 1);
}

#[test]
fn circles_and_arcs_follow_the_extrusion_direction() {
    let plain = one("0 CIRCLE\n10 1\n20 2\n30 3\n40 0.5");
    assert_eq!(plain, GeomShape::Circle { center_m: [1.0, 2.0, 3.0], radius_m: 0.5, normal: [0.0, 0.0, 1.0] });
    // Extrusion -Z: the object X axis is world -X, Y stays, Z turns.
    let mirrored = one("0 CIRCLE\n10 1\n20 2\n30 3\n40 0.5\n210 0\n220 0\n230 -1");
    let GeomShape::Circle { center_m, normal, .. } = mirrored else { panic!() };
    close(center_m, [-1.0, 2.0, -3.0]);
    close(normal, [0.0, 0.0, -1.0]);
    // Extrusion +X (written with length 2): Ax = Wz x N = +Y, Ay = N x Ax = +Z.
    let GeomShape::Arc { center_m, x_axis, y_axis, start_rad, end_rad, .. } =
        one("0 ARC\n10 1\n20 2\n30 3\n40 0.5\n50 0\n51 90\n210 2\n220 0\n230 0")
    else {
        panic!()
    };
    close(center_m, [3.0, 1.0, 2.0]);
    close(x_axis, [0.0, 1.0, 0.0]);
    close(y_axis, [0.0, 0.0, 1.0]);
    assert_eq!((start_rad, end_rad), (0.0, FRAC_PI_2));
}

#[test]
fn arbitrary_axis_switches_at_one_sixty_fourth() {
    let x_axis = |nx: f64| {
        let nz = (1.0 - nx * nx).sqrt();
        match one(&format!("0 ARC\n10 0\n20 0\n30 0\n40 1\n50 0\n51 1\n210 {nx}\n220 0\n230 {nz}")) {
            GeomShape::Arc { x_axis, .. } => x_axis,
            _ => panic!(),
        }
    };
    // Below the limit Wy x N, above it Wz x N.
    assert!(x_axis(0.0156)[0] > 0.99);
    assert!(x_axis(0.0157)[1] > 0.99);
}

#[test]
fn lightweight_polyline() {
    let shape =
        one("0 LWPOLYLINE\n100 AcDbPolyline\n90 3\n70 1\n38 5\n10 0\n20 0\n42 1\n10 2\n20 0\n10 2\n20 2\n42 -0.5");
    let GeomShape::Polyline { vertices, closed, normal } = shape else { panic!() };
    assert!(closed);
    assert_eq!(normal, Some([0.0, 0.0, 1.0]));
    assert_eq!(
        vertices.iter().map(|v| v.point_m).collect::<Vec<_>>(),
        [[0.0, 0.0, 5.0], [2.0, 0.0, 5.0], [2.0, 2.0, 5.0]]
    );
    assert_eq!(vertices.iter().map(|v| v.bulge).collect::<Vec<_>>(), [1.0, 0.0, -0.5]);
    let wrong = drawing("6", "0 LWPOLYLINE\n90 3\n70 0\n10 0\n20 0");
    assert_eq!(failure(&wrong, "a.dxf", None), "dxf_vertex_count_mismatch");
}

#[test]
fn old_polylines_in_a_plane_and_in_space() {
    let plane =
        one("0 POLYLINE\n66 1\n10 0\n20 0\n30 7\n0 VERTEX\n10 1\n20 0\n30 7\n42 1\n0 VERTEX\n10 3\n20 0\n0 SEQEND");
    let GeomShape::Polyline { vertices, closed, normal } = plane else { panic!() };
    assert_eq!((closed, normal), (false, Some([0.0, 0.0, 1.0])));
    assert_eq!((vertices[0].point_m, vertices[0].bulge), ([1.0, 0.0, 7.0], 1.0));
    assert_eq!(vertices[1].point_m, [3.0, 0.0, 7.0]);
    let space = one(
        "0 POLYLINE\n70 9\n10 0\n20 0\n30 0\n0 VERTEX\n70 32\n10 1\n20 0\n30 7\n0 VERTEX\n70 32\n10 3\n20 0\n30 8\n0 SEQEND",
    );
    let GeomShape::Polyline { vertices, closed, normal } = space else { panic!() };
    assert_eq!((closed, normal, vertices[1].point_m), (true, None, [3.0, 0.0, 8.0]));
    let open = drawing("6", "0 POLYLINE\n0 VERTEX\n10 1\n20 0\n0 POINT\n10 0\n20 0");
    assert_eq!(failure(&open, "a.dxf", None), "dxf_polyline_not_ended");
}

#[test]
fn what_is_not_read_is_counted_and_named() {
    let text = groups(
        "0 SECTION\n2 HEADER\n9 $INSUNITS\n70 6\n0 ENDSEC\n\
         0 SECTION\n2 TABLES\n0 TABLE\n0 ENDTAB\n0 ENDSEC\n\
         0 SECTION\n2 BLOCKS\n0 BLOCK\n2 Part\n0 LINE\n10 0\n0 CIRCLE\n0 LINE\n0 ENDBLK\n0 ENDSEC\n\
         0 SECTION\n2 ENTITIES\n0 INSERT\n2 Part\n10 0\n20 0\n0 SPLINE\n10 0\n20 0\n10 1\n0 SPLINE\n\
         0 LINE\n67 1\n10 0\n20 0\n11 1\n21 1\n0 POINT\n60 1\n10 0\n20 0\n\
         0 POLYLINE\n70 64\n0 VERTEX\n70 192\n10 1\n20 1\n30 1\n0 VERTEX\n70 128\n71 1\n0 SEQEND\n\
         0 POLYLINE\n70 4\n0 VERTEX\n10 1\n20 1\n0 SEQEND\n\
         0 POINT\n10 1\n20 2\n39 4\n0 ENDSEC\n0 EOF",
    );
    let g = geometry(&text, "a.dxf", None);
    assert_eq!(g.entities.len(), 1);
    let skipped: Vec<(String, u64)> = g.skipped.iter().map(|(k, n)| (k.as_display().to_string(), *n)).collect();
    let expected = [
        ("BLOCKS/CIRCLE", 1),
        ("BLOCKS/LINE", 2),
        ("INSERT", 1),
        ("LINE", 1),
        ("POINT", 1),
        ("POLYLINE", 2),
        ("SPLINE", 2),
    ];
    assert_eq!(skipped, expected.map(|(k, n)| (k.to_string(), n)));
    let notes: Vec<(&str, u64)> = g.notes.iter().map(|(k, n)| (*k, *n)).collect();
    assert_eq!(
        notes,
        [
            ("invisible_entity", 1),
            ("paper_space_entity", 1),
            ("polyline_mesh", 1),
            ("polyline_with_fitted_curve", 1),
            ("section_not_read", 1),
            ("thickness_not_carried", 1),
            ("z_not_written_read_as_0", 1),
        ]
    );
}

#[test]
fn an_elevation_in_group_38_is_not_lost() {
    for entity in [
        "0 POINT\n38 7\n10 1\n20 2",
        "0 LINE\n38 7\n10 1\n20 2\n11 3\n21 4",
        "0 CIRCLE\n38 7\n10 1\n20 2\n40 3",
        "0 POLYLINE\n38 7\n0 VERTEX\n10 1\n20 2\n0 SEQEND",
        "0 POLYLINE\n0 VERTEX\n38 7\n10 1\n20 2\n0 SEQEND",
    ] {
        let g = geometry(&drawing("6", entity), "a.dxf", None);
        assert_eq!((g.entities.len(), g.skipped.len()), (0, 1), "{entity:?}");
        assert_eq!(g.notes.get("elevation_in_group_38"), Some(&1), "{entity:?}");
    }
    // Zero says nothing.
    assert_eq!(one("0 POINT\n38 0\n10 1\n20 2\n30 3"), GeomShape::Point([1.0, 2.0, 3.0]));
}

#[test]
fn application_groups_and_extended_data_are_not_geometry() {
    let shape = one("0 POINT\n102 {ACAD_REACTORS\n330 1F\n10 99\n102 }\n10 1\n20 2\n30 3\n1001 APP\n1010 9\n1020 9");
    assert_eq!(shape, GeomShape::Point([1.0, 2.0, 3.0]));
}

#[test]
fn bad_files_fail() {
    for (entity, reason) in [
        ("0 POINT\n10 1", "dxf_missing_coordinate"),
        ("0 POINT\n10 1\n10 2\n20 0", "dxf_duplicate_group"),
        ("0 POINT\n10 nan\n20 0", "dxf_bad_real"),
        ("0 POINT\n10 1e999\n20 0", "dxf_bad_real"),
        ("0 POINT\n10 1,5\n20 0", "dxf_bad_real"),
        ("0 CIRCLE\n10 0\n20 0\n40 0", "dxf_bad_radius"),
        ("0 CIRCLE\n10 0\n20 0\n40 1\n210 0\n220 0\n230 0", "dxf_bad_extrusion"),
        ("0 CIRCLE\n10 0\n20 0\n40 1\n210 1e200\n220 1e200\n230 0", "dxf_bad_extrusion"),
        ("0 CIRCLE\n10 0\n20 0\n40 1\n210 1", "dxf_incomplete_extrusion"),
        ("0 ARC\n10 0\n20 0\n40 1\n50 0", "dxf_missing_angle"),
        ("0 LINE\n10 0\n20 0", "dxf_missing_coordinate"),
        ("0 LWPOLYLINE\n90 0\n20 0", "dxf_vertex_without_x"),
        ("0 LWPOLYLINE\n90 -1", "dxf_vertex_count_mismatch"),
        ("0 POLYLINE\n70 8\n0 VERTEX\n10 0\n20 0\n30 0\n42 1", "dxf_bulge_in_3d_polyline"),
        ("0 POINT\n9999 1", "dxf_bad_group_code"),
        ("0 POINT\nx 1", "dxf_bad_group_code"),
        ("10 1", "dxf_expected_entity"),
        ("0 EOF", "dxf_section_not_ended"),
    ] {
        assert_eq!(failure(&drawing("6", entity), "a.dxf", None), reason, "{entity:?}");
    }
    assert_eq!(failure(&groups("0 EOF"), "a.dxf", M), "dxf_no_entities_section");
    assert_eq!(failure(&groups("0 LINE"), "a.dxf", M), "dxf_expected_section");
    let binary = decode(b"AutoCAD Binary DXF\r\n\x1a\0\0\0", "a.dxf", M).unwrap_err();
    assert_eq!(binary, DimError::UnsupportedVariant { format: DimFormat::AutoCadDxf, variant: "binary_dxf" });
}

#[test]
fn hostile_input_and_digest() {
    let text = drawing(
        "4",
        "0 POINT\n8 A\n10 1\n20 2\n30 3\n0 ARC\n10 0\n20 0\n30 0\n40 5\n50 10\n51 20\n\
         0 LWPOLYLINE\n90 2\n10 0\n20 0\n10 1\n20 1\n0 POLYLINE\n0 VERTEX\n10 1\n20 1\n0 SEQEND\n0 TEXT\n1 hello",
    );
    hostile(&text, "a.dxf", None);
    over_budget(&text, "a.dxf", None, 4);
    let g = geometry(&text, "a.dxf", None);
    assert_eq!(
        g.canonical_digest().to_string(),
        "sha256:a9e5de018d42c173ff03c35497c48df4bdd2b01b2c17ee77f80ac91b3fd75d54"
    );
    // Line ends and comments are not content.
    let same = text.replace('\n', "\r\n").replacen("  0\r\n", "999\r\nremark\r\n  0\r\n", 1);
    assert_eq!(geometry(&same, "a.dxf", None).canonical_digest(), g.canonical_digest());
    assert_ne!(geometry(&text.replace("TEXT", "MTEXT"), "a.dxf", None).canonical_digest(), g.canonical_digest());

    // Skipped loops (999 comment flood, skipped TABLES section, unknown-entity groups) charge elements.
    let comments = format!("{}0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n", "999\nnote\n".repeat(120));
    over_budget(&comments, "a.dxf", MM, 50);
    let skipped_sec = format!(
        "0\nSECTION\n2\nTABLES\n{}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n",
        "1\njunk\n".repeat(120)
    );
    over_budget(&skipped_sec, "a.dxf", MM, 50);
    let unknown_ent = drawing("4", &format!("0 SPLINE\n{}", "10 1\n".repeat(120)));
    over_budget(&unknown_ent, "a.dxf", None, 50);
}
