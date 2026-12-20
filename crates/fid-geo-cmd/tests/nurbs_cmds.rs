//! GEO.NURBS.CMD AC-1 through AC-4.
#![allow(clippy::unwrap_used, clippy::panic)]
mod geo_common;
use fid_canon::{parse, CValue as V};
use fid_geo_cmd::nurbs_cmds::*;
use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts, Placement, Sphere, Surface};
use geo_common::*;
fn bits(x: &V) -> f64 {
    let hex = s(x).trim_start_matches("0x");
    f64::from_bits(u64::from_str_radix(hex, 16).unwrap())
}
fn reference(file: &str, name: &str) -> V {
    let raw = std::fs::read(format!("{}/../../fixtures/geo/nurbs/{file}.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let data = fid_canon::parse_with_limits(&raw, raw.len(), 64).unwrap();
    rows(field(&data, "entities")).iter().find(|e| s(field(e, "id")) == name).unwrap().clone()
}
fn check_vector(v: &V, want: [f64; 3]) {
    assert_eq!(rows(v).len(), 3);
    for (n, x) in rows(v).iter().zip(want) {
        assert_eq!(bits(field(n, "hex")).to_bits(), x.to_bits());
        let decimal = s(field(n, "dec"));
        assert_eq!(decimal.parse::<f64>().unwrap().to_bits(), x.to_bits());
        assert_eq!(decimal.split('e').next().unwrap().chars().filter(char::is_ascii_digit).count(), 17);
    }
}
#[test]
fn bicubic_hex_and_decimal_round_trip() {
    check_manifest(&[EVALUATE_CURVE, EVALUATE_SURFACE, INVERT_POINT]);
    let def = reference("ref_set_v1", "s0303n");
    let values = |key: &str| rows(field(field(&def, key), "hex"));
    let knots = |key: &str| values(key).iter().map(bits).collect();
    let ctrl = values("ctrl")
        .iter()
        .map(|v| {
            let p = rows(v);
            [bits(&p[0]), bits(&p[1]), bits(&p[2])]
        })
        .collect();
    let cardinality = |k: &str| match field(&def, k) {
        V::Num(n) => *n as usize,
        _ => panic!(),
    };
    let surf = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 3,
        degree_v: 3,
        n_u: cardinality("n_u"),
        n_v: cardinality("n_v"),
        knots_u: knots("knots_u"),
        knots_v: knots("knots_v"),
        ctrl,
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let args = V::Obj(
        [("def".into(), def), ("order".into(), V::Num(2.)), ("params".into(), parse(b"[[0.3,0.4]]").unwrap())]
            .into_iter()
            .collect(),
    );
    let result = execute(EVALUATE_SURFACE, &args).unwrap();
    let actual = &rows(field(&result, "results"))[0];
    let expected = surf.eval(0.3, 0.4, 2).unwrap();
    for (key, v) in [
        ("p", expected.p),
        ("su", expected.su.unwrap()),
        ("sv", expected.sv.unwrap()),
        ("suu", expected.suu.unwrap()),
        ("suv", expected.suv.unwrap()),
        ("svv", expected.svv.unwrap()),
    ] {
        check_vector(field(actual, key), v);
    }
}

#[test]
fn ten_sphere_inversions_and_indexed_failures() {
    let mut p = Project::new();
    let def = r#"{"type":"sphere","origin":[0,0,0],"axis":[0,0,1],"ref_dir":[1,0,0],"radius":2}"#;
    let points = (1..=10).map(|x| format!("[{x},4,1]")).collect::<Vec<_>>().join(",");
    let result = p.cli(&["invert-point", "--def", def, "--points", &format!("[{points}]"), "--json"]).unwrap();
    let sphere = Sphere::new(Placement::new([0.; 3], [0., 0., 1.], [1., 0., 0.]).unwrap(), 2.).unwrap();
    let actual = rows(field(&result, "results"));
    assert_eq!(actual.len(), 10);
    for (i, h) in actual.iter().enumerate() {
        check_vector(field(h, "foot"), sphere.invert([(i + 1) as f64, 4., 1.]).unwrap().foot);
    }
    let call = r#"{"def":{"type":"nurbs_curve","degree":3,"knots":[0,0,0,0,1,1,1,1],"ctrl":[[0,0,0],[1,0,0],[1,1,0],[2,1,0]],"weights":[1,1,1,-1]},"params":[0.2],"order":2}"#;
    let err = p.mcp("geo_evaluate_curve", call).unwrap_err();
    assert_eq!((err.code(), err.index), ("bad_weight", Some(3)));
    let good = call.replace("-1", "1");
    assert_eq!(rows(field(&p.mcp("geo_evaluate_curve", &good).unwrap(), "results")).len(), 1);
    let err = p.mcp("geo_evaluate_curve", &good.replace("0.2", "0.2,1.1")).unwrap_err();
    assert_eq!((err.code(), err.index), ("outside_domain", Some(1)));
    let too_many = good.replace("0.2", &vec!["0"; 10001].join(","));
    assert_eq!(p.mcp("geo_evaluate_curve", &too_many).unwrap_err().code(), "too_many_queries");
    assert!(p.document.journal.is_empty());
}
