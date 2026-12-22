//! Acceptance tests of SCAN.CLOUD.MGMT through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_scan_cmd::{Cloud, Element, Normals, Project};
use fid_uuid::Uuid;
use synth::*;

const N: usize = 10_000;

/// One scan of a 0.2 x 0.1 x 0.05 m box volume with intensities, a scan ID and a sensor origin.
fn scan(k: u32, frame: FrameRef) -> PointCloud {
    let mut rng = Rng(21 + u64::from(k));
    let points: Vec<[f64; 3]> =
        (0..N).map(|_| [0.2 * rng.uniform(), 0.1 * rng.uniform(), 0.05 * rng.uniform()]).collect();
    let attrs = AttributeSet {
        intensity: Some((0..N).map(|_| rng.uniform() as f32).collect()),
        scanner_id: Some(vec![10 + k; N]),
        scan_origins: vec![(10 + k, [f64::from(k), 0., 1.])],
        ..Default::default()
    };
    PointCloud::new(frame, PointBuffer::from_points(&points), attrs).unwrap()
}
fn put(p: &mut Project, key: u128, c: PointCloud) {
    p.elements.insert(id(key), Element::Cloud(Box::new(Cloud::new(c))));
}
fn start() -> Project {
    let mut p = Project::default();
    for k in 0..3 {
        put(&mut p, u128::from(k) + 1, scan(k, FRAME));
    }
    p
}
fn data(p: &Project, id: Uuid) -> &PointCloud {
    &p.cloud(id).unwrap().data
}
fn merged(p: &mut Project) -> Uuid {
    cli(p, &format!("cloud merge-clouds --clouds {} {} {} --json", id(1), id(2), id(3))).unwrap().0[0]
}

#[test]
fn a_merge_is_undone_by_a_split_by_scan() {
    let mut p = start();
    let all = merged(&mut p);
    let c = data(&p, all);
    assert_eq!(c.len(), 3 * N as u64);
    let ids = c.attributes().scanner_id.clone().unwrap();
    assert!((0..3).all(|k| ids[k * N..(k + 1) * N].iter().all(|v| *v == 10 + k as u32)));
    let (parts, report) = cli(&mut p, &format!("cloud split-cloud --cloud {all} --by scan")).unwrap();
    assert_eq!(parts.len(), 3);
    for (k, part) in parts.iter().enumerate() {
        // The same bytes: coordinates, channels and the origin of its own scan only.
        assert_eq!(p.elements[part].digest(), p.elements[&id(k as u128 + 1)].digest());
        assert_eq!(num(field(&list(field(&report, "clouds"))[k], "scan_id")), 10. + k as f64);
    }
    replays(&p, start());
}

#[test]
fn a_split_by_selection_or_grid_keeps_every_point_once() {
    let mut p = start();
    let all = merged(&mut p);
    let mask: Vec<bool> = (0..3 * N).map(|i| i % 24 == 7 && i / 24 < 1234).collect();
    select(&mut p, 9, all, mask.clone());
    let line = format!("cloud split-cloud --cloud {all} --by selection --selection {}", id(9));
    let parts = cli(&mut p, &line).unwrap().0;
    let points =
        |p: &Project, id: Uuid| (0..data(p, id).len()).map(|i| data(p, id).point(i).unwrap()).collect::<Vec<_>>();
    let whole = points(&p, all);
    let pick = |want: bool| whole.iter().zip(&mask).filter(|(_, m)| **m == want).map(|(q, _)| *q).collect::<Vec<_>>();
    assert_eq!((points(&p, parts[0]), points(&p, parts[1])), (pick(true), pick(false)));
    assert_eq!((data(&p, parts[0]).len(), data(&p, parts[1]).len()), (1234, 28_766));

    let (cells, report) = cli(&mut p, &format!("cloud split-cloud --cloud {all} --by grid --cell 0.05")).unwrap();
    assert_eq!(cells.len(), 8);
    // x has four cells, y two: Morton order goes through x and y in squares of two.
    let order: Vec<Vec<f64>> =
        list(field(&report, "clouds")).iter().map(|r| list(field(r, "cell")).iter().map(num).collect()).collect();
    let want = [[0., 0.], [1., 0.], [0., 1.], [1., 1.], [2., 0.], [3., 0.], [2., 1.], [3., 1.]];
    assert_eq!(order, want.map(|[x, y]| vec![x, y, 0.]));
    let bits = |v: Vec<[f64; 3]>| {
        let mut b: Vec<_> = v.into_iter().map(|q| q.map(f64::to_bits)).collect();
        b.sort_unstable();
        b
    };
    let union = cells.iter().flat_map(|&c| points(&p, c)).collect();
    assert_eq!(bits(union), bits(whole));
}

#[test]
fn a_group_names_its_members_and_copies_nothing() {
    let mut p = start();
    let line = format!("cloud group-clouds --clouds {} {} {} --name scans", id(3), id(1), id(2));
    let (made, report) = cli(&mut p, &line).unwrap();
    assert_eq!(string(field(&report, "name")), "scans");
    let members = list(field(&report, "members"));
    for (m, k) in members.iter().zip([3, 1, 2]) {
        assert_eq!(string(field(m, "element")), id(k).to_string());
        assert_eq!(string(field(m, "digest")), p.elements[&id(k)].digest().as_str());
    }
    assert_eq!(members.len(), 3);
    assert!(matches!(&p.elements[&made[0]], Element::Record(r) if r.kind == "cloud_group"));
    replays(&p, start());
}

#[test]
fn a_merge_refuses_what_it_cannot_join() {
    let mut p = start();
    put(&mut p, 4, scan(3, FrameRef::from_bytes([2; 16])));
    // The first scan's ID with another origin.
    let mut other = scan(0, FRAME).into_parts();
    other.2.scan_origins[0].1 = [9., 9., 9.];
    put(&mut p, 5, PointCloud::new(other.0, other.1, other.2).unwrap());
    let fail = |p: &mut Project, line: String| cli(p, &line).unwrap_err().code;
    for (line, code) in [
        (format!("cloud merge-clouds --clouds {} {}", id(1), id(4)), "geo.frame.mismatch"),
        (format!("cloud merge-clouds --clouds {} {}", id(1), id(5)), "scan.cloud.attribute_conflict"),
        (format!("cloud merge-clouds --clouds {}", id(1)), "scan.cloud.invalid_parameter"),
        (format!("cloud split-cloud --cloud {} --by grid", id(1)), "scan.cloud.invalid_parameter"),
        (format!("cloud split-cloud --cloud {} --by grid --cell 0", id(1)), "scan.cloud.invalid_parameter"),
    ] {
        assert_eq!(fail(&mut p, line.clone()), code, "{line}");
    }
    select(&mut p, 9, id(1), vec![true; 5]);
    p.selections.get_mut(&id(9)).unwrap().digest = fid_types::Digest::TOMBSTONE;
    let line = format!("cloud split-cloud --cloud {} --by selection --selection {}", id(1), id(9));
    assert_eq!(fail(&mut p, line), "scan.cloud.stale_selection");
    assert!(p.journal.is_empty());
}

/// Clouds without scan IDs get one each, and channels only some inputs have are dropped.
#[test]
fn new_scan_ids_are_derived_and_partial_normals_are_kept() {
    let start = || {
        let mut p = Project::default();
        let points = [[0., 0., 0.], [1., 0., 0.]];
        for k in 1..=3u128 {
            let data = PointCloud::from_points(FRAME, &points.map(|q| [q[0], k as f64, 0.])).unwrap();
            let mut c = Cloud::new(data);
            c.sparse = Some(Normals::from_vectors(&c.data, vec![Some([0., 0., 1.]), None]).unwrap().into());
            p.elements.insert(id(k), Element::Cloud(Box::new(c)));
        }
        p
    };
    let mut p = start();
    let all = merged(&mut p);
    let ids = data(&p, all).attributes().scanner_id.clone().unwrap();
    assert!(ids[0] == ids[1] && ids[2] == ids[3] && ids[4] == ids[5]);
    assert!(ids[0] != ids[2] && ids[2] != ids[4] && ids[0] != ids[4]);
    let sparse = p.cloud(all).unwrap().sparse.clone().unwrap();
    assert_eq!(sparse.vectors, [Some([0., 0., 1.]), None].repeat(3));
    let parts = cli(&mut p, &format!("cloud split-cloud --cloud {all} --by scan")).unwrap().0;
    assert!(parts.iter().all(|k| p.cloud(*k).unwrap().sparse.as_ref().unwrap().valid_count == 1));
    put(&mut p, 4, scan(0, FRAME));
    let line = format!("cloud merge-clouds --clouds {} {}", id(1), id(4));
    let mixed = cli(&mut p, &line).unwrap().0[0];
    assert!(p.cloud(mixed).unwrap().sparse.is_none() && data(&p, mixed).attributes().intensity.is_none());
}

/// What a merge cannot keep is named: channels that only some clouds have, and scan IDs that two share.
#[test]
fn a_merge_names_what_it_drops() {
    use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
    use fid_scan_cmd::Cloud;
    let make = |x: f64, intensity: Option<Vec<f32>>| {
        let points = [[x, 0., 0.], [x, 1., 0.]];
        let attrs = AttributeSet { intensity, scanner_id: Some(vec![4; 2]), ..Default::default() };
        Element::Cloud(Box::new(Cloud::new(PointCloud::new(FRAME, PointBuffer::from_points(&points), attrs).unwrap())))
    };
    let mut p = Project::default();
    p.elements.insert(id(1), make(0., Some(vec![1.; 2])));
    p.elements.insert(id(2), make(1., None));
    let report = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", id(1), id(2))).unwrap().1;
    assert_eq!(list(field(&report, "dropped_channels")).iter().map(string).collect::<Vec<_>>(), ["intensity"]);
    assert_eq!(list(field(&report, "shared_scan_ids")).iter().map(num).collect::<Vec<_>>(), [4.]);
    let report = cli(&mut p, &format!("cloud merge-clouds --clouds {} {} --name x", id(1), id(1)));
    assert!(report.is_err());
}
