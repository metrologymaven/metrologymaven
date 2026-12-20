//! The point list `rdl-points/v1` (UNC.RDL.GEN.LSNULL). The lists of `fixtures/rdl/gen/make` come from
//! the generator, and an independent script made the same ones.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_rdl::{parse_points, RdlError, MAX_POINTS_BYTES};
use std::path::Path;

#[test]
fn the_lists_of_the_generator() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/gen/make/release/inputs");
    let mut lists = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        let points = parse_points(text.as_bytes()).unwrap();
        // The numbers as they are in the text, without the parser.
        let inner = text.split_once("[[").unwrap().1.split_once("]]").unwrap().0;
        let numbers: Vec<f64> =
            inner.split("],[").flat_map(|p| p.split(',')).map(|n| n.trim_matches('"').parse().unwrap()).collect();
        assert_eq!(points.into_flattened(), numbers);
        assert!(numbers.len() >= 15);
        lists += 1;
    }
    assert_eq!(lists, 11);
}

#[test]
fn numbers_and_refusals() {
    let list = |points: &str| format!(r#"{{"format":"rdl-points/v1","points":{points},"unit":"m"}}"#);
    let read = |text: &str| parse_points(text.as_bytes());
    let found = read(&list(r#"[["-0","1e-3","-2.5E+1"],["0.1","0","3"]]"#)).unwrap();
    assert_eq!(found, [[0.0, 1e-3, -25.0], [0.1, 0.0, 3.0]]);
    assert_eq!(found[0][0].to_bits(), 0);
    assert_eq!(read(&list("[]")).unwrap(), Vec::<[f64; 3]>::new());

    let field = |text: &str| match read(text) {
        Err(RdlError::SchemaInvalid { field, .. }) => field,
        other => panic!("{text}: {other:?}"),
    };
    for point in [
        r#"["1","2"]"#,
        r#"["1","2","3","4"]"#,
        r#"["1","2",3]"#,
        r#"["1","2","inf"]"#,
        r#"["1","2","NaN"]"#,
        r#"["1","2","1e999"]"#,
        r#"["1","2"," 3"]"#,
        r#"["1","2","+3"]"#,
        r#"["1","2","0x3"]"#,
        r#"["1","2",".5"]"#,
        r#"["1","2",""]"#,
        "null",
    ] {
        assert_eq!(field(&list(&format!(r#"[["0","0","0"],{point}]"#))), "points[1]", "{point}");
    }
    let good = list(r#"[["1","2","3"]]"#);
    assert_eq!(field(&good.replace("/v1", "/v2")), "format");
    assert_eq!(field(&good.replace(r#""m""#, r#""mm""#)), "unit");
    assert_eq!(field(&good.replace(r#""points""#, r#""point""#)), "points");
    assert_eq!(field(&good.replace(r#""unit""#, r#""normals":[],"unit""#)), "");
    for text in ["", "[]", "null"] {
        assert_eq!(field(text), "");
    }
    let large = format!("{good}{}", " ".repeat(MAX_POINTS_BYTES + 1 - good.len()));
    assert!(read(&large[..MAX_POINTS_BYTES]).is_ok());
    assert_eq!(field(&large), "");
}
