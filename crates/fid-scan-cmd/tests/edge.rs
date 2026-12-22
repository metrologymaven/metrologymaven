//! Acceptance tests of SCAN.EDGE.EDEV's trim comparison, and of the methods it runs, through the
//! command. The nominal is a 200 mm by 100 mm plate whose +x edge runs along y at x = 100 mm.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_frame::{transform_element, Rigid, Transform};
use fid_geo_types::{FrameRef, GeometryElement, Mesh};
use fid_scan_cmd::{Element, Project};
use synth::*;

const LINE: &str = "compare edge-trim --face top --edges e2 --spacing 10mm --search 3mm";

fn plate_body() -> Body {
    let corners = [[-0.1, -0.05, 0.], [0.1, -0.05, 0.], [0.1, 0.05, 0.], [-0.1, 0.05, 0.]];
    let mut b = BodyBuilder::new([9; 16]);
    let v: Vec<usize> =
        corners.iter().enumerate().map(|(i, p)| b.add_vertex(*p, Some(&format!("v{}", i + 1)))).collect();
    let up = [0., 0., 1.];
    let along = [[1., 0., 0.], [0., 1., 0.], [-1., 0., 0.], [0., -1., 0.]];
    let coedges = (0..4)
        .map(|i| {
            let frame = Frame { origin: corners[i], axis: up, ref_dir: along[i] };
            let curve = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
            let length = if i % 2 == 0 { 0.2 } else { 0.1 };
            let e = b.add_edge(Some(curve), v[i], v[(i + 1) % 4], [0., length], Some(&format!("e{}", i + 1)));
            b.add_coedge(e, Sense::Same, None, None)
        })
        .collect();
    let outer = b.add_loop(coedges, true, None);
    let frame = Frame { origin: [0.; 3], axis: up, ref_dir: [1., 0., 0.] };
    let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
    let face = b.add_face(plane, Sense::Same, vec![outer], Some("top"));
    b.add_shell(vec![face], false);
    b.build().unwrap()
}

/// A mesh fixture of SCAN.EDGE.MESHBND, in the frame `FRAME`.
fn fixture(name: &str) -> Mesh {
    let path = format!("{}/../../fixtures/scan/{name}/mesh.txt", env!("CARGO_MANIFEST_DIR"));
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words[0] {
            "v" => points.push([1, 2, 3].map(|k| words[k].parse::<f64>().unwrap())),
            "t" => triangles.push([1, 2, 3].map(|k| words[k].parse::<u64>().unwrap())),
            _ => {}
        }
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}
fn start(actual: Element) -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), Element::Cad { body: Box::new(plate_body()), frame: FRAME });
    p.elements.insert(id(2), actual);
    p
}
fn run(p: &mut Project, more: &str) -> V {
    let (made, report) = cli(p, &format!("{LINE} --nominal {} --actual {} {more}", id(1), id(2))).unwrap();
    assert_eq!(made.len(), 1);
    report
}
fn near(v: &V, want: f64, tolerance: f64) {
    assert!((num(v) - want).abs() < tolerance, "{v:?} is not {want}");
}

#[test]
fn a_trimmed_and_raised_plate_reads_minus_a_half_and_plus_a_tenth() {
    // The part is measured in its own frame, a quarter turn from the nominal. The turn is exact: the
    // first and last station lie on corners of the mesh and would miss it by a rounding error.
    let other = FrameRef::from_bytes([3; 16]);
    let pose = Rigid::new([[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]], [0.; 3]).unwrap();
    let back = Transform::Rigid(pose).inverse().unwrap();
    let measured = transform_element(&GeometryElement::Mesh(fixture("edge_plate_trimmed")), &back, other).unwrap();
    let GeometryElement::Mesh(measured) = measured else { panic!() };
    let mut p = start(mesh(measured));
    p.elements.insert(id(3), Element::Alignment { from: other, to: FRAME, pose });
    let fresh = p.clone();
    let failed = cli(&mut p, &format!("{LINE} --nominal {} --actual {}", id(1), id(2))).unwrap_err();
    assert_eq!(failed.code, "geo.frame.mismatch");
    assert!(p.journal.is_empty());

    let report = run(&mut p, &format!("--alignment {} --method mesh_free_boundary --json", id(3)));
    let stations = list(field(&report, "stations"));
    assert_eq!(stations.len(), 11);
    for s in stations {
        assert_eq!(string(field(s, "status")), "VALID");
        near(field(s, "trim"), -0.0005, 2e-6);
        near(field(s, "normal"), 0.0001, 2e-6);
    }
    for (name, want) in [("trim", -0.0005), ("normal", 0.0001)] {
        let stats = field(&report, name);
        ["min", "max", "mean"].iter().for_each(|k| near(field(stats, k), want, 2e-6));
        near(field(stats, "rms"), want.abs(), 2e-6);
    }
    assert_eq!(num(field(&report, "no_match")), 0.);
    let method = field(&report, "method");
    assert_eq!((string(field(method, "id")), string(field(method, "source"))), ("mesh_free_boundary", "explicit"));
    assert_eq!(string(field(field(&report, "alignment"), "element")), id(3).to_string());
    replays(&p, fresh);
}

#[test]
fn a_missing_section_has_no_value_and_is_counted() {
    let mut p = start(mesh(fixture("edge_plate_notch")));
    let line = format!("{LINE} --nominal {} --actual {} --method mesh_free_boundary", id(1), id(2));
    let report = cli(&mut p, &line.replace("10mm", "3.5mm")).unwrap().1;
    let mut gaps = 0;
    for s in list(field(&report, "stations")) {
        let y = num(&list(field(s, "point"))[1]);
        // The notch is the 20 mm in the middle.
        if y.abs() < 0.01 {
            gaps += 1;
            assert_eq!(string(field(s, "status")), "NO_MATCH");
            let V::Obj(row) = s else { panic!() };
            assert!(!row.contains_key("trim") && !row.contains_key("normal") && row.contains_key("reason"));
        } else {
            near(field(s, "trim"), -0.0005, 2e-6);
        }
    }
    assert_eq!(gaps, 6);
    assert_eq!(num(field(&report, "no_match")), f64::from(gaps));
    near(field(field(&report, "trim"), "max"), -0.0005, 2e-6);
}

/// A sheet scanned from above: flat up to 0.7 mm before the nominal edge, then rounded off with a
/// radius of 1 mm.
fn rounded_sheet() -> Element {
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for j in 0..=200 {
        let y = -0.05 + 0.0005 * f64::from(j);
        for i in 0..60 {
            points.push([0.0963 + 0.00005 * f64::from(i), y, 0.]);
            normals.push([0., 0., 1.]);
        }
        for i in 1..=60 {
            let (sin, cos) = f64::from(i).to_radians().sin_cos();
            points.push([0.0993 + 0.001 * sin, y, 0.001 * (cos - 1.)]);
            normals.push([sin, 0., cos]);
        }
    }
    oriented(&points, &normals)
}

#[test]
fn without_a_method_a_cloud_breaks_at_thirty_degrees_and_a_mesh_ends_at_its_silhouette() {
    let mut p = start(rounded_sheet());
    let report = run(&mut p, "");
    let method = field(&report, "method");
    assert_eq!(string(field(method, "id")), "tangency_break");
    assert_eq!(
        (string(field(method, "source")), string(field(method, "table"))),
        ("builtin", "scan.edge.default_methods@1")
    );
    near(field(field(method, "params"), "theta_rad"), 30f64.to_radians(), 1e-15);
    near(field(field(method, "params"), "slab_half_width_m"), 0.005, 1e-15);
    let at = |angle: f64| {
        let (sin, cos) = angle.to_radians().sin_cos();
        (-0.0007 + 0.001 * sin, 0.001 * (cos - 1.))
    };
    let check = |report: &V, (trim, normal): (f64, f64)| {
        near(field(field(report, "trim"), "mean"), trim, 1e-6);
        near(field(field(report, "normal"), "mean"), normal, 1e-6);
        assert_eq!(num(field(report, "no_match")), 0.);
    };
    check(&report, at(30.));
    check(&run(&mut p, "--method tangency_break --theta 20deg"), at(20.));
    // The outermost point is where the scan ends.
    check(&run(&mut p, "--method projected_silhouette"), at(60.));

    let mut p = start(mesh(fixture("edge_plate_trimmed")));
    let report = run(&mut p, "");
    assert_eq!(string(field(field(&report, "method"), "id")), "projected_silhouette");
    near(field(field(&report, "trim"), "mean"), -0.0005, 2e-6);
}

#[test]
fn bad_requests_are_refused_with_a_reason() {
    let mut p = start(mesh(fixture("edge_plate_trimmed")));
    let mut fail = |old: &str, new: &str| {
        let line = format!("{LINE} --nominal {} --actual {}", id(1), id(2)).replace(old, new);
        cli(&mut p, &line).unwrap_err().code
    };
    assert_eq!(fail("--search 3mm", "--search 3mm --method edge_magic"), "scan.edge.unknown_method");
    assert_eq!(fail("--spacing 10mm", "--spacing 0mm"), "scan.edge.bad_spacing");
    assert_eq!(fail("e2", "e7"), "scan.edge.unknown_entity");
    assert_eq!(fail("top", "bottom"), "scan.edge.unknown_entity");
    assert_eq!(fail("--search 3mm", "--search 3mm --theta 20deg"), "scan.edge.unsupported_param");
    assert_eq!(fail(&id(2).to_string(), &id(1).to_string()), "scan.edge.unsupported_actual");
    assert!(p.journal.is_empty());
}
