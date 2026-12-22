//! The display frame of a mapped deviation field, from a project built through the bus only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_types::CommandId;

fn call(port: &mut impl BusPort, command: &str, params: &[(&str, V)]) -> V {
    let command = CommandId::parse(command).unwrap();
    match port.call(&BusCall { command, params: obj(params), dry_run: false }) {
        ApiReply::Committed { result, .. } | ApiReply::Computed { result } => result.unwrap(),
        other => panic!("{other:?}"),
    }
}
fn output(v: &V) -> String {
    let V::Obj(o) = v else { panic!() };
    let V::Arr(rows) = &o["outputs"] else { panic!("{v:?}") };
    text_at(&rows[0], &["element"]).unwrap()
}
fn grid(z: impl Fn(i32, i32) -> f64) -> String {
    let rows = (0..12).flat_map(|y| (0..12).map(move |x| (x, y)));
    rows.map(|(x, y)| format!("{x} {y} {}", z(x, y))).collect::<Vec<_>>().join(";")
}

#[test]
fn a_mapped_field_colours_the_measured_points_by_kernel_bins() {
    let base = temp_dir("viewer-colour");
    new_project(&base);
    let composition = Composition::workspace().unwrap();
    let displays = composition.free_parts().displays.clone();
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let namespace = host.project_namespace().unwrap();
    let mut port = host.into_port();
    let set = |port: &mut _, name: &str, z: &dyn Fn(i32, i32) -> f64| {
        let made = call(
            port,
            "geo.create_point_set@1",
            &[("name", text(name)), ("coordinates", text(&grid(z))), ("unit", text("mm"))],
        );
        text_at(&made, &["element"]).unwrap()
    };
    let nominal = set(&mut port, "nominal", &|_, _| 0.);
    let actual = set(&mut port, "actual", &|x, _| f64::from(x) * 0.1 - 0.55);
    let normals = output(&call(&mut port, "cloud.estimate_normals@1", &[("cloud", text(&nominal)), ("k", V::Num(8.))]));
    let oriented = output(&call(
        &mut port,
        "cloud.orient_normals@1",
        &[("cloud", text(&normals)), ("mode", text("propagate")), ("axis", text("z"))],
    ));
    let field = output(&call(
        &mut port,
        "compare.surface_actual@1",
        &[
            ("actual", text(&actual)),
            ("reference", text(&oriented)),
            ("method", text("normal")),
            ("max_distance", V::Num(0.002)),
        ],
    ));
    let shown = |port: &mut _| {
        call(port, "view.highlight@1", &[("viewport", text("main")), ("mode", text("clear"))]);
        displays.frame(namespace, "main").unwrap().unwrap()
    };
    let id = Uuid::parse(&actual).unwrap();
    let colours = |frame: &fid_compose::DisplayFrame| {
        let (_, points) = frame.scene.points.iter().find(|(e, _)| *e == id).unwrap();
        points.iter().map(|p| p.colour.map(f32::to_bits)).collect::<Vec<_>>()
    };
    let distinct = |c: &[[u32; 3]]| c.iter().collect::<std::collections::BTreeSet<_>>().len();
    assert_eq!(distinct(&colours(&shown(&mut port))), 1);

    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    call(&mut port, "view.set_colormap@1", &[("field", text(&field)), ("spec", spec)]);
    let frame = shown(&mut port);
    let legend = &frame.fields[0];
    assert_eq!((legend.element, legend.field.to_string()), (id, field.clone()));
    assert_eq!((legend.swatches.len(), legend.no_data), (5, 0));
    assert_eq!(legend.counts, [12, 36, 48, 36, 12]);
    let mapped = colours(&frame);
    // The deviations run from -0.55 mm to +0.55 mm in steps of 0.1 mm, one step per column.
    let bin = |x: usize| mapped[x];
    assert_eq!(distinct(&mapped), 5);
    for row in mapped.chunks(12) {
        assert_eq!(row, &mapped[..12]);
    }
    assert_eq!([bin(0), bin(1), bin(3)].iter().collect::<std::collections::BTreeSet<_>>().len(), 2);
    assert_ne!(bin(0), bin(11));
    assert_eq!(bin(5), bin(6));

    // Undo takes the map away, and the colours with it.
    call(&mut port, "journal.undo@1", &[]);
    assert_eq!(distinct(&colours(&shown(&mut port))), 1);
    drop(port);
    std::fs::remove_dir_all(base).unwrap();
}
