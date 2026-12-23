//! `view.get_readout@1` in a project that was built through the bus only (`VIZ.PICK.READOUT`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_store::OpenMode;
use fid_types::CommandId;

fn send(port: &mut impl BusPort, command: &str, params: &[(&str, V)]) -> Result<V, String> {
    let command = CommandId::parse(command).unwrap();
    match port.call(&BusCall { command, params: obj(params), dry_run: false }) {
        ApiReply::Committed { result, .. } | ApiReply::Computed { result } => Ok(result.unwrap()),
        other => Err(format!("{other:?}")),
    }
}
fn at<'a>(v: &'a V, path: &[&str]) -> &'a V {
    path.iter().fold(v, |v, key| match v {
        V::Obj(o) => &o[*key],
        V::Arr(list) => &list[key.parse::<usize>().unwrap()],
        _ => panic!("{v:?} has no {key}"),
    })
}

#[test]
fn a_place_on_a_compared_cloud_has_its_deviation_in_the_frame_that_is_asked_for() {
    let base = temp_dir("viewer-readout");
    new_project(&base);
    let composition = Composition::workspace().unwrap();
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut port = host.into_port();
    let mut done = |command: &str, params: &[(&str, V)]| send(&mut port, command, params);
    let grid = |z: &dyn Fn(i32) -> f64| {
        let rows = (0..12).flat_map(|y| (0..12).map(move |x| (x, y)));
        rows.map(|(x, y)| format!("{x} {y} {}", z(x))).collect::<Vec<_>>().join(";")
    };
    let mut set = |name: &str, z: &dyn Fn(i32) -> f64| {
        let made = done(
            "geo.create_point_set@1",
            &[("name", text(name)), ("coordinates", text(&grid(z))), ("unit", text("mm"))],
        );
        text_at(&made.unwrap(), &["element"]).unwrap()
    };
    let nominal = set("nominal", &|_| 0.);
    let actual = set("<i>Scan</i>", &|x| f64::from(x) * 0.1 - 0.55);
    // Before a comparison there is a place and no deviation.
    #[allow(clippy::type_complexity)]
    let read = |port: &mut dyn FnMut(&str, &[(&str, V)]) -> Result<V, String>, more: &[(&str, V)]| {
        port("view.get_readout@1", &[&[("entity", text(&actual))], more].concat())
    };
    let first = read(&mut done, &[("index", V::Num(3.))]).unwrap();
    assert_eq!((at(&first, &["coords", "0", "value"]), at(&first, &["frame"])), (&text("3.0000"), &text("none")));
    assert_eq!(at(&first, &["name", "text"]), &text("<i>Scan</i>"));
    assert!(matches!(&first, V::Obj(o) if !o.contains_key("deviation")));

    let output = |v: V| text_at(at(&v, &["outputs", "0"]), &["element"]).unwrap();
    let normals = output(done("cloud.estimate_normals@1", &[("cloud", text(&nominal)), ("k", V::Num(8.))]).unwrap());
    let toward = [("cloud", text(&normals)), ("mode", text("propagate")), ("axis", text("z"))];
    let oriented = output(done("cloud.orient_normals@1", &toward).unwrap());
    let compare = [
        ("actual", text(&actual)),
        ("reference", text(&oriented)),
        ("method", text("normal")),
        ("max_distance", V::Num(0.002)),
    ];
    let field = output(done("compare.surface_actual@1", &compare).unwrap());
    // Column 3 lies at -0.25 mm. The one whose colours are shown is read without being asked for.
    let near = [("point_m", V::Arr(vec![V::Num(0.0032), V::Num(0.0049), V::Num(-0.0002)]))];
    let read_near = read(&mut done, &near).unwrap();
    assert_eq!(at(&read_near, &["deviation", "value"]), &text("-0.2500"));
    assert_eq!(at(&read_near, &["deviation", "field"]), &text(&field));
    assert_eq!((at(&read_near, &["index"]), at(&read_near, &["nearest_vertex"])), (&V::Num(63.), &V::Bool(true)));
    assert_eq!(at(&read_near, &["coords", "1", "value"]), &text("5.0000"), "a cloud is only where its points are");

    // In an alignment, by its ID.
    let point = |x: f64, y: f64, z: f64| V::Arr(vec![V::Num(x), V::Num(y), V::Num(z)]);
    let pair = |x: f64, y: f64| obj(&[("measured", point(x, y, 0.)), ("reference", point(x + 0.01, y, 0.002))]);
    let pairs = V::Arr(vec![pair(0., 0.), pair(0.01, 0.), pair(0., 0.01), pair(0.01, 0.01)]);
    let made = done("align.run_pick_pairs@1", &[("pairs", pairs)]).unwrap();
    let alignment = text_at(&made, &["alignment"]).unwrap();
    let moved = read(&mut done, &[("index", V::Num(63.)), ("frame", text(&alignment))]).unwrap();
    assert_eq!(at(&moved, &["coords", "0", "value"]), &text("13.0000"));
    assert_eq!((at(&moved, &["frame"]), at(&moved, &["deviation", "value"])), (&text(&alignment), &text("-0.2500")));
    let still = read(&mut done, &[("index", V::Num(63.)), ("frame", text("none"))]).unwrap();
    assert_eq!(at(&still, &["coords", "0", "value"]), &text("3.0000"));

    for (params, code) in [
        (vec![("index", V::Num(999.))], "IndexOutOfRange"),
        (vec![("index", V::Num(1.)), ("frame", text(&nominal))], "UnknownFrame"),
        (vec![("index", V::Num(1.)), ("field", text(&nominal))], "UnknownField"),
    ] {
        let refused = read(&mut done, &params).unwrap_err();
        assert!(refused.contains(code), "{code}: {refused}");
    }
    let nobody = [("entity", text("00000000-0000-4000-8000-0000000000ff")), ("index", V::Num(1.))];
    assert!(done("view.get_readout@1", &nobody).unwrap_err().contains("UnknownEntity"));
    drop(port);
    std::fs::remove_dir_all(base).unwrap();
}
