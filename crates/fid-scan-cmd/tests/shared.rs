//! What a comparison says of points it does not judge, and the index that its parts share.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_scan_cmd::{Element, Project};
use synth::*;

/// The points of a table under the part are counted with their distance, not only as without a match.
#[test]
fn points_too_far_from_the_nominal_are_named() {
    let grid = |z: f64| (0..400).map(move |i| [0.001 * (i % 20) as f64, 0.001 * (i / 20) as f64, z]);
    let part: Vec<[f64; 3]> = grid(0.).collect();
    let triangles: Vec<[u64; 3]> = (0..19 * 19)
        .flat_map(|k| {
            let a = k / 19 * 20 + k % 19;
            [[a, a + 1, a + 21], [a, a + 21, a + 20]]
        })
        .collect();
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(fid_geo_types::Mesh::from_points(FRAME, &part, &triangles).unwrap()));
    // Beside the part: the last row of the table is 5 mm off the rim as well.
    let mut points: Vec<[f64; 3]> = grid(0.0001).chain(grid(-0.03)).collect();
    points.push([0.01, -0.003, -0.004]);
    p.elements.insert(id(2), oriented(&points, &vec![[0., 0., 1.]; points.len()]));
    p.elements.insert(id(3), oriented(&part, &vec![[0., 0., 1.]; part.len()]));
    for reference in [id(1), id(3)] {
        let line = |limit: &str| {
            format!(
                "compare surface-actual --actual {} --reference {reference} --method shortest --max-distance {limit}",
                id(2)
            )
        };
        let report = cli(&mut p, &line("2mm")).unwrap().1;
        let far = field(&report, "not_judged");
        assert_eq!((num(field(far, "count")), num(field(&report, "no_match"))), (401., 401.));
        assert!((num(field(far, "largest_distance")) - 0.03).abs() < 1e-12);
        assert!(string(field(far, "note")).contains("not judged"));
        let report = cli(&mut p, &line("40mm")).unwrap().1;
        assert_eq!(field(&report, "not_judged"), &fid_canon::CValue::Null);
    }
}

/// A kept index gives the answers of a new one bit for bit, and belongs to one version of a cloud.
#[test]
fn a_shared_index_changes_no_answer() {
    let mut rng = Rng(8);
    let mut cloud = |lift: f64| {
        let points: Vec<[f64; 3]> =
            (0..5000).map(|_| [0.02 * rng.uniform(), 0.02 * rng.uniform(), lift + 1e-5 * rng.normal()]).collect();
        oriented(&points, &vec![[0., 0., 1.]; points.len()])
    };
    let (one, two) = (cloud(0.), cloud(0.0002));
    let probes: Vec<fid_scan_cmd::Probe> = (0..200)
        .map(|k| fid_scan_cmd::Probe {
            position: [0.0013 * (k % 14) as f64 + 0.001, 0.0013 * (k / 14) as f64 + 0.001, 0.],
            direction: [0., 0., 1.],
            search_radius: 0.002,
            max_angle: 0.8,
        })
        .collect();
    let part = [[0., 0., 0.], [0.02, 0., 0.], [0.02, 0.02, 0.], [0., 0.02, 0.]];
    let nominal = mesh(fid_geo_types::Mesh::from_points(FRAME, &part, &[[0, 1, 2], [0, 2, 3]]).unwrap());
    let ask = |p: &Project| {
        let allowed: Vec<_> = probes
            .iter()
            .map(|q| (*q, fid_scan_cmd::Allowed { lower: -2e-5, upper: 2e-5, along: q.direction }))
            .collect();
        let read = p.read_probes(id(2), None, FRAME, &probes).unwrap();
        let bits: Vec<_> = read.iter().map(|v| v.map(|v| v.map(f64::to_bits))).collect();
        (bits, p.outside(id(2), None, id(1), &allowed, &[]).unwrap())
    };
    let with = |cloud: &Element| {
        let mut p = Project::default();
        p.elements.insert(id(1), nominal.clone());
        p.elements.insert(id(2), cloud.clone());
        p
    };
    let fresh = |cloud: &Element| {
        // An index of its own for each of the two questions.
        (ask(&with(cloud)).0, ask(&with(cloud)).1)
    };
    let mut p = with(&one);
    let first = ask(&p);
    assert_eq!(first, fresh(&one));
    assert_eq!(ask(&p), first);
    assert_eq!(ask(&p.clone()), first);
    // As the partial normals make it build one from the same points.
    let Element::Cloud(dense) = &one else { panic!() };
    let mut sparse = dense.as_ref().clone();
    sparse.sparse = Some(fid_scan_cmd::Normals::from_cloud(&dense.data).unwrap().into());
    assert_eq!(ask(&with(&Element::Cloud(Box::new(sparse)))), first);
    // Another cloud under the same ID.
    p.elements.insert(id(2), two.clone());
    let second = ask(&p);
    assert_ne!(second.0, first.0);
    assert_eq!(second, fresh(&two));
}
