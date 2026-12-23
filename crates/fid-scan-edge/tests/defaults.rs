//! Acceptance tests of SCAN.EDGE.EST.DEFS.
#![allow(clippy::unwrap_used)]
use fid_scan_edge::est::defaults::{resolve_method, ActualKind, MethodSource, MethodSpec, ProfileMethods, TABLE};

fn spec(id: &str, params: &[(&str, f64)]) -> MethodSpec {
    MethodSpec { id: id.into(), params: params.iter().map(|(n, v)| (n.to_string(), *v)).collect() }
}

#[test]
fn the_named_method_then_the_profile_then_the_table() {
    let mesh = resolve_method(None, ActualKind::Mesh, None).unwrap();
    assert_eq!((mesh.method, mesh.source), (spec("projected_silhouette", &[]), MethodSource::Builtin(TABLE)));
    let cloud = resolve_method(None, ActualKind::Cloud, None).unwrap();
    let table = spec("tangency_break", &[("persistence", 3.), ("theta_rad", std::f64::consts::FRAC_PI_6)]);
    assert_eq!((cloud.method, cloud.source), (table, MethodSource::Builtin(TABLE)));

    let twenty = spec("tangency_break", &[("theta_rad", 20f64.to_radians())]);
    let mut profile = ProfileMethods { reference: "acme/2026/1.0.0".into(), mesh: None, cloud: Some(twenty.clone()) };
    let cloud = resolve_method(None, ActualKind::Cloud, Some(&profile)).unwrap();
    assert_eq!((cloud.method, cloud.source), (twenty, MethodSource::Profile("acme/2026/1.0.0".into())));
    // It says nothing about meshes.
    let mesh = resolve_method(None, ActualKind::Mesh, Some(&profile)).unwrap();
    assert_eq!(mesh.source, MethodSource::Builtin(TABLE));

    profile.cloud = Some(spec("edge_magic", &[]));
    let error = resolve_method(None, ActualKind::Cloud, Some(&profile)).unwrap_err();
    assert_eq!(error.code(), "scan.edge.unknown_method");
    // A named method is not looked at, and the profile not used.
    let named = spec("mesh_free_boundary", &[("x", 1.)]);
    let choice = resolve_method(Some(named.clone()), ActualKind::Cloud, Some(&profile)).unwrap();
    assert_eq!((choice.method, choice.source), (named, MethodSource::Explicit));
}
