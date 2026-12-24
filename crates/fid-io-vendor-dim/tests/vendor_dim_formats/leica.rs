use crate::{changed, cloud, decode, failure, over_budget, M, MM};
use fid_io_vendor_dim::LengthUnit;

const PTS: &str = "3\n-0.41025 -2.0806 8.00981 55 52 44 65\n0.1 0.2 0.3 -1204\n-0.5 0.0 1.25\n";

/// Rotation by 90 degrees about Z, then a translation: rows of the file are the turned axes.
const PTX: &str = concat!(
    "2\n2\n",
    "10 20 30\n0 1 0\n-1 0 0\n0 0 1\n",
    "0 1 0 0\n-1 0 0 0\n0 0 1 0\n10 20 30 1\n",
    "0 0 0 0.500000 0 0 0\n",
    "1.5 0 0 0.159304 168 183 142\n",
    "0 2 0 0.183719\n",
    "0 0 0 0.5\n",
    "1\n1\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n1 0 0 0\n0 1 0 0\n0 0 1 0\n0 0 0 1\n",
    "1 2 3 0.25\n",
);

#[test]
fn pts_rows_of_three_four_and_seven_values() {
    let c = cloud(PTS, "scan.pts", M);
    let p = &c.stations[0].points;
    assert_eq!(p.len(), 3);
    assert_eq!(p[0].xyz_m, [-0.41025, -2.0806, 8.00981]);
    assert_eq!((p[0].intensity, p[0].rgb), (Some(55.0), Some([52, 44, 65])));
    assert_eq!((p[1].intensity, p[1].rgb), (Some(-1204.0), None));
    assert_eq!(p[2].intensity, None);
    assert_eq!(c.stations[0].grid, None);
}

#[test]
fn neither_format_is_read_without_a_unit() {
    assert_eq!(failure(PTS, "scan.pts", None), "unit_required");
    assert_eq!(failure(PTX, "scan.ptx", None), "unit_required");
    assert_eq!(cloud(PTS, "scan.pts", MM).stations[0].points[2].xyz_m, [-0.0005, 0.0, 0.00125]);
    assert_eq!(cloud(PTS, "scan.pts", MM).unit.unit(), LengthUnit::Mm);
}

#[test]
fn ptx_transform_maps_scan_points_to_the_registered_frame() {
    let c = cloud(PTX, "scan.ptx", MM);
    assert_eq!(c.stations.len(), 2);
    let s = &c.stations[0];
    assert_eq!(s.grid, Some((2, 2)));
    let t = s.transform_4x4;
    assert_eq!(t[3], [0.0, 0.0, 0.0, 1.0]);
    // The scanner's X axis (1.5, 0, 0) points along world Y, as the header's `sx` says.
    let p = s.points[0].xyz_m;
    let world: Vec<f64> = (0..3).map(|r| t[r][0] * p[0] + t[r][1] * p[1] + t[r][2] * p[2] + t[r][3]).collect();
    for (w, expected) in world.iter().zip([0.010, 0.0215, 0.030]) {
        assert!((w - expected).abs() < 1e-15);
    }
    let pose = s.scanner.unwrap();
    assert_eq!(pose.position_m, [0.01, 0.02, 0.03]);
    assert_eq!(pose.axes[0], [0.0, 1.0, 0.0]);
    assert!(pose.agrees_with_transform);
}

#[test]
fn ptx_missing_returns_are_counted_and_the_grid_place_is_kept() {
    let s = &cloud(PTX, "scan.ptx", M).stations[0];
    assert_eq!((s.missing_returns, s.points.len()), (2, 2));
    assert_eq!(s.points.iter().map(|p| p.grid_index).collect::<Vec<_>>(), [Some(1), Some(2)]);
}

#[test]
fn ptx_header_of_the_published_example_is_a_rotation() {
    // Six printed decimals miss orthonormality by about 1e-7.
    let text = concat!(
        "1\n1\n558312.218127 5240857.469093 76.298415\n",
        "0.644200 -0.764857 0.000038\n0.764857 0.644200 -0.000027\n-0.000004 0.000047 1\n",
        "0.644200 -0.764857 0.000038 0\n0.764857 0.644200 -0.000027 0\n-0.000004 0.000047 1.000000 0\n",
        "558312.218127 5240857.469093 76.298415 1\n",
        "12.032272 -2.613480 -2.036392 0.159304 168 183 142\n",
    );
    let c = cloud(text, "scan.ptx", M);
    assert_eq!(c.stations[0].transform_4x4[0], [0.6442, 0.764857, -0.000004, 558312.218127]);
}

#[test]
fn ptx_pose_that_contradicts_the_transform_is_flagged() {
    let text = PTX.replacen("10 20 30\n", "10 20 31\n", 1);
    assert!(!cloud(&text, "scan.ptx", M).stations[0].scanner.unwrap().agrees_with_transform);
}

#[test]
fn ptx_transform_must_be_a_rotation_and_a_translation() {
    let shear = PTX.replacen("0 1 0 0\n", "0 1 0.1 0\n", 1);
    assert_eq!(failure(&shear, "scan.ptx", M), "ptx_transform_not_rigid");
    let mirror = PTX.replacen("0 0 1 0\n", "0 0 -1 0\n", 1);
    assert_eq!(failure(&mirror, "scan.ptx", M), "ptx_transform_not_rigid");
    let swapped = PTX.replacen("0 0 1 0\n10 20 30 1\n", "0 0 1 30\n0 0 0 1\n", 1);
    assert_eq!(failure(&swapped, "scan.ptx", M), "ptx_transform_not_affine");
    let huge = PTX.replacen("0 1 0 0\n", "0 1e300 0 0\n", 1);
    assert_eq!(failure(&huge, "scan.ptx", M), "ptx_transform_not_rigid");
}

#[test]
fn bad_rows_fail() {
    for (text, reason) in [
        ("x\n", "pts_bad_point_count"),
        ("-1\n", "pts_bad_point_count"),
        ("1\n0 0\n", "pts_bad_point_row"),
        ("1\nNaN 0 0\n", "pts_bad_point_row"),
        ("1\n1e999 0 0\n", "pts_bad_point_row"),
        ("1\n1,5 0 0\n", "pts_bad_point_row"),
        ("1\n1 2 3 4 5\n", "pts_bad_point_row"),
        ("1\n1 2 3 4 5 6 7 8\n", "pts_bad_point_row"),
        ("1\n1 2 3 4 0.5 0.5 0.5\n", "colour_not_8_bit"),
        ("1\n1 2 3 4 256 0 0\n", "colour_not_8_bit"),
        ("1\n1 2 3\n4 5 6\n", "pts_more_rows_than_declared"),
        ("2\n1 2 3\n", "truncated_file"),
        ("", "truncated_file"),
        ("99999999999999999999999\n", "pts_bad_point_count"),
        ("18446744073709551615\n", "limit_exceeded"),
    ] {
        assert_eq!(failure(text, "scan.pts", M), reason, "{text:?}");
    }
    assert_eq!(failure(&PTX.replacen("1.5 0 0 0.159304 168 183 142", "1.5 0 0", 1), "s.ptx", M), "ptx_bad_point_row");
    assert_eq!(failure("0\n2\n", "s.ptx", M), "ptx_bad_cols");
    assert_eq!(failure("4294967295\n4294967295\n", "s.ptx", M), "truncated_file");
}

#[test]
fn a_grid_size_alone_allocates_nothing() {
    // 65535 x 65535 points announced, one written: far under the default allocation limit.
    let end = PTX.find("0 0 0 0.500000").unwrap();
    let text = format!("{}1 2 3 4\n", PTX[..end].replacen("2\n2\n", "65535\n65535\n", 1));
    assert_eq!(failure(&text, "s.ptx", M), "truncated_file");
    over_budget(PTS, "scan.pts", M, 2);
    over_budget(PTX, "scan.ptx", M, 3);
}

#[test]
fn hostile_input_returns() {
    // The last number of a file cannot be told from a shorter one, so cut before it.
    let whole = PTX.trim_end().len();
    for n in 0..whole - 4 {
        // A cut between two scans leaves a whole file.
        if n + 1 != PTX.find("1\n1\n0 0 0\n1 0 0").unwrap() && n != PTX.find("1\n1\n0 0 0\n1 0 0").unwrap() {
            let cut = decode(&PTX.as_bytes()[..n], "s.ptx", M);
            let in_last_value = PTX[..n].ends_with("0 0 0 0.") || PTX[..n].ends_with("0 0 0 0");
            assert!(cut.is_err() || in_last_value, "prefix of {n} bytes was accepted");
        }
    }
    changed(PTX.as_bytes(), "s.ptx", M);
    changed(PTS.as_bytes(), "s.pts", M);
}

#[test]
fn digest_is_stable_and_covers_the_content() {
    let d = |text: &str, unit| cloud(text, "s.ptx", unit).canonical_digest();
    assert_eq!(d(PTX, M).to_string(), "sha256:605493cf0c558ba3e8016ca7bdaf77bc679d31ae3c26427331e4de14e6c8f725");
    assert_ne!(d(PTX, M), d(PTX, MM));
    assert_ne!(d(PTX, M), d(&PTX.replacen("0 0 0 0.5\n", "0 0 1 0.5\n", 1), M));
    assert_eq!(
        cloud(PTS, "s.pts", M).canonical_digest().to_string(),
        "sha256:0428283613b7228c3036ddaf75277fc5471ba2865a22d54c879e4748ca884366"
    );
}
