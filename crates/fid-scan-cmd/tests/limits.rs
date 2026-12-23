//! SCAN.CMP.BAND REQ-007 to REQ-011: limits of a comparison, against points whose deviations are known.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_scan_cmd::{limits, Project};
use synth::*;

/// Points above a flat nominal at z = 0, in millimetres; the last three are out of reach.
const HEIGHTS: [f64; 11] = [0.3, 0.15, 0.1, 0.05, 0., -0.05, -0.1, -0.3, 5., 6., -7.];
const COMPARE: &str = "--alignment none --method shortest --max-distance 1mm --max-angle 90deg";

fn turned([x, y, z]: [f64; 3]) -> [f64; 3] {
    // A rotation by the quaternion (1, 2, 2, 4) / 5: columns of ninths of 25.
    let r = [[-15., 0., 20.], [16., -15., 12.], [12., 20., 9.]].map(|row: [f64; 3]| row.map(|v| v / 25.));
    [0, 1, 2].map(|k| r[k][0] * x + r[k][1] * y + r[k][2] * z + [0.01, -0.03, 0.02][k])
}
fn project(put: fn([f64; 3]) -> [f64; 3]) -> Project {
    let mut p = Project::default();
    let corners = [[-0.05, -0.05, 0.], [0.05, -0.05, 0.], [0.05, 0.05, 0.], [-0.05, 0.05, 0.]].map(put);
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &corners, &[[0, 1, 2], [0, 2, 3]]).unwrap()));
    let points: Vec<[f64; 3]> =
        HEIGHTS.iter().enumerate().map(|(i, z)| put([0.004 * i as f64 - 0.02, 0.001, z * 1e-3])).collect();
    p.elements.insert(id(2), cloud(&points));
    p
}
fn words(v: &V) -> String {
    string(field(v, "text")).to_owned()
}
fn counts(v: &V) -> [f64; 8] {
    let p = field(v, "points");
    ["of", "above", "below", "outside", "within", "no_deviation", "no_answer", "left_out"].map(|k| num(field(p, k)))
}
fn run(p: &mut Project, line: &str) -> Result<V, fid_scan_cmd::Error> {
    let words: Vec<&str> = line.split_whitespace().collect();
    p.invoke_cli(words[0], words[1], &words[2..])
}

#[test]
fn points_are_counted_against_the_limits() {
    for put in [(|p| p) as fn([f64; 3]) -> [f64; 3], turned] {
        let mut p = project(put);
        let compare = format!("compare surface-cad --actual {} --nominal {} {COMPARE}", id(2), id(1));
        let plain = run(&mut p, &compare).unwrap();
        let V::Arr(made) = field(&plain, "outputs") else { panic!() };
        let of = string(field(&made[0], "element")).to_owned();
        let show = format!("compare show-limits --field {of}");
        assert_eq!(field(&run(&mut p, &show).unwrap(), "limits"), &V::Null);

        // Not on a limit: the turned points are off by rounding.
        let set = format!("compare set-limits --field {of}");
        let told = run(&mut p, &format!("{set} --lower -0.12mm --upper 0.12mm")).unwrap();
        assert_eq!(counts(&told), [11., 2., 1., 3., 5., 3., 0., 0.]);
        let said = "3 of the 8 points with a deviation lie outside -0.12 to +0.12 mm: 2 above, 1 below. 3 points have \
                    no deviation and are not among those within. This counts points; it decides nothing about the part.";
        assert_eq!(words(&told), said);
        assert_eq!(run(&mut p, &show).unwrap(), told);

        // With one limit only that one is spoken of, and the one that is gone is named.
        let told = run(&mut p, &format!("{set} --upper 0.2mm")).unwrap();
        assert_eq!(counts(&told), [11., 1., 0., 1., 7., 3., 0., 0.]);
        assert!(words(&told).starts_with(
            "The lower limit -0.12 mm was removed. 1 of the 8 points with a deviation lies above +0.2 mm. 3 points"
        ));
        let told = run(&mut p, &format!("{set} --lower -1mm")).unwrap();
        assert!(words(&told).starts_with(
            "The upper limit +0.2 mm was removed. None of the 8 points with a deviation lies below -1 mm. 3 points"
        ));

        // With the comparison: the same element, and only the report has more.
        let both = run(&mut p, &format!("{compare} --lower -0.12mm --upper 0.12mm")).unwrap();
        assert_eq!(field(&both, "outputs"), field(&plain, "outputs"));
        let V::Obj(mut report) = field(&both, "report").clone() else { panic!() };
        assert_eq!(counts(&report.remove("limits").unwrap()), [11., 2., 1., 3., 5., 3., 0., 0.]);
        assert_eq!(&V::Obj(report), field(&plain, "report"));

        let gone = run(&mut p, &format!("compare remove-limits --field {of}")).unwrap();
        assert_eq!(words(&gone), "The lower limit -0.12 mm was removed. The upper limit +0.12 mm was removed.");
        assert_eq!(p.within_limits(id(1)), None);
    }
}

#[test]
fn a_value_on_a_limit_is_within_and_few_points_are_told_first() {
    let mut p = project(|p| p);
    let near = "--alignment none --method shortest --max-distance 0.12mm --max-angle 90deg";
    let compare = format!("compare surface-cad --actual {} --nominal {} {near}", id(2), id(1));
    let told = run(&mut p, &format!("{compare} --lower -0.1mm --upper 0.1mm")).unwrap();
    let told = field(field(&told, "report"), "limits");
    assert_eq!(counts(told), [11., 0., 0., 0., 5., 6., 0., 0.]);
    let said =
        "Only 5 of 11 points have a deviation. None of the 5 points with a deviation lies outside -0.1 to +0.1 mm.";
    assert!(words(told).starts_with(said), "{}", words(told));
    // Nothing that sounds like a verdict.
    for verdict in ["pass", "good", "ok", "conform", "accept"] {
        assert!(!words(told).to_lowercase().split(|c: char| !c.is_alphabetic()).any(|w| w.starts_with(verdict)));
    }
}

#[test]
fn limits_that_cannot_be_are_refused() {
    let mut p = project(|p| p);
    let compare = format!("compare surface-cad --actual {} --nominal {} {COMPARE}", id(2), id(1));
    let e = run(&mut p, &format!("{compare} --lower 0.2mm --upper 0.1mm")).unwrap_err();
    assert_eq!((e.code, e.detail.as_str()), ("scan.cmp.invalid_limits", "--lower is above --upper"));
    assert!(p.journal.is_empty(), "nothing was measured");
    let made = run(&mut p, &compare).unwrap();
    let V::Arr(made) = field(&made, "outputs") else { panic!() };
    let of = string(field(&made[0], "element")).to_owned();
    let refused = |p: &mut Project, line: &str| run(p, line).unwrap_err().code;
    assert_eq!(refused(&mut p, &format!("compare set-limits --field {of}")), "scan.cmp.invalid_limits");
    assert_eq!(refused(&mut p, &format!("compare remove-limits --field {of}")), "scan.cmp.no_limits");
    let scan = format!("compare set-limits --field {} --upper 1mm", id(2));
    assert_eq!(refused(&mut p, &scan), "scan.cmp.field_not_found");
    assert!(limits::Band::new(Some(f64::NAN), None).is_err());
}
