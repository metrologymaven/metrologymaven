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
    // Nobody has given a map yet: the field shows itself on the usual scale, to 1 mm in nine colours.
    let usual = shown(&mut port);
    let edges = &usual.fields[0].spec.input().edges_m;
    assert_eq!((edges.len(), edges[0].as_str(), edges[7].as_str()), (8, "-0.001", "0.001"));
    let usual = colours(&usual);
    assert!(distinct(&usual) > 1);

    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    call(&mut port, "view.set_colormap@1", &[("field", text(&field)), ("spec", spec)]);
    let frame = shown(&mut port);
    let legend = &frame.fields[0];
    assert_eq!((legend.element, legend.field.to_string()), (id, field.clone()));
    assert_eq!(legend.no_data, 0);
    let counts: Vec<_> = legend.bands.iter().filter_map(|b| b.count).collect();
    assert_eq!(counts, [12, 36, 48, 36, 12]);
    let mapped = colours(&frame);
    // All of one size, so that no mark covers a worse one; and no limits were given.
    let points = &frame.scene.points.iter().find(|(e, _)| *e == id).unwrap().1;
    assert!(points.iter().all(|p| p.size_px == points[0].size_px));
    assert!(!legend.limits.are_known() && legend.limits().unwrap().is_none());
    // The deviations run from -0.55 mm to +0.55 mm in steps of 0.1 mm, one step per column.
    let bin = |x: usize| mapped[x];
    assert_eq!(distinct(&mapped), 5);
    for row in mapped.chunks(12) {
        assert_eq!(row, &mapped[..12]);
    }
    assert_eq!([bin(0), bin(1), bin(3)].iter().collect::<std::collections::BTreeSet<_>>().len(), 2);
    assert_ne!(bin(0), bin(11));
    assert_eq!(bin(5), bin(6));

    // Undo takes the map away, and the usual scale is back.
    assert!(mapped != usual);
    call(&mut port, "journal.undo@1", &[]);
    assert!(colours(&shown(&mut port)) == usual);
    drop(port);
    std::fs::remove_dir_all(base).unwrap();
}

/// What a reader could take for a good part must not be one: samples without a value, the field
/// that is shown when two measure one element, and values beyond a continuous map.
#[test]
fn missing_and_extreme_values_look_like_nothing_else() {
    use fid_view::draw::Paint;
    let base = temp_dir("viewer-colour-worst");
    new_project(&base);
    let composition = Composition::workspace().unwrap();
    let displays = composition.free_parts().displays.clone();
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let namespace = host.project_namespace().unwrap();
    let mut port = host.into_port();
    let oriented = |port: &mut _, name: &str, z: &dyn Fn(i32, i32) -> f64| {
        let at = [("name", text(name)), ("coordinates", text(&grid(z))), ("unit", text("mm"))];
        let made = text_at(&call(port, "geo.create_point_set@1", &at), &["element"]).unwrap();
        let normals = output(&call(port, "cloud.estimate_normals@1", &[("cloud", text(&made)), ("k", V::Num(8.))]));
        let toward = [("cloud", text(&normals)), ("mode", text("propagate")), ("axis", text("z"))];
        output(&call(port, "cloud.orient_normals@1", &toward))
    };
    let nominal = oriented(&mut port, "nominal", &|_, _| 0.);
    let scan = oriented(&mut port, "scan", &|x, _| f64::from(x) * 0.1 - 0.55);
    let polygonize = [("cloud", text(&scan)), ("resolution", V::Num(0.001)), ("max_gap", V::Num(0.003))];
    let mesh = output(&call(&mut port, "mesh.polygonize_cloud@1", &polygonize));
    // The search distance of the second field leaves the outer columns without a value.
    let mut fields: Vec<String> = Vec::new();
    for reach in [0.002, 0.0004] {
        let params = [("actual", text(&mesh)), ("reference", text(&nominal)), ("method", text("normal"))];
        let params = [&params[..], &[("max_distance", V::Num(reach))]].concat();
        fields.push(output(&call(&mut port, "compare.surface_actual@1", &params)));
    }
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    let shown = |port: &mut _| {
        call(port, "view.highlight@1", &[("viewport", text("main")), ("mode", text("clear"))]);
        displays.frame(namespace, "main").unwrap().unwrap()
    };
    let is_none = |c: [f32; 3]| c == [0.; 3];
    // The field mapped last is shown, whichever of the two IDs is the higher one.
    for (first, second) in [(0, 1), (1, 0)] {
        for field in [first, second] {
            call(&mut port, "view.set_colormap@1", &[("field", text(&fields[field])), ("spec", spec.clone())]);
        }
        let frame = shown(&mut port);
        assert_eq!(frame.fields.len(), 1);
        assert_eq!(frame.fields[0].field.to_string(), fields[second]);
        let missing = frame.scene.meshes[0].triangles.iter().filter(|t| is_none(t.colour)).count();
        assert_eq!(missing > 0, second == 1, "{missing}");
        assert_eq!(frame.fields[0].no_data > 0, second == 1);
        // No data has a pattern besides its colour, for every colour vision.
        let paint = |t: &fid_view::draw::Triangle| if is_none(t.colour) { Paint::NoData } else { Paint::Flat };
        assert!(frame.scene.meshes[0].triangles.iter().all(|t| t.paint == paint(t)));
        if second == 1 {
            // One corner without a value is enough: more triangles than those with three.
            let far = |i: u32| frame.scene.meshes[0].vertices[i as usize].position[2].abs() > 0.0004;
            let any = frame.scene.meshes[0].triangles.iter().filter(|t| t.corners.iter().any(|&c| far(c))).count();
            assert_eq!(missing, any);
        }
    }
    let ramp = format!(
        r#"{{"mode":"continuous","edges_m":["-0.0002","0.0002"],"display_unit":"mm","palette":{{"id":"{}","version":1}},"out_of_range":"clamp_hatch"}}"#,
        "pal.cont.seq-cvd"
    );
    let ramp = fid_canon::parse(ramp.as_bytes()).unwrap();
    call(&mut port, "view.set_colormap@1", &[("field", text(&fields[0])), ("spec", ramp)]);
    let frame = shown(&mut port);
    let hatched = frame.scene.meshes[0].triangles.iter().filter(|t| t.paint == Paint::Hatched).count();
    assert!(hatched > 0 && hatched < frame.scene.meshes[0].triangles.len());
    let key = frame.fields[0].key().unwrap();
    assert_eq!(key.iter().map(|r| r.hatched).collect::<Vec<_>>(), [true, false, false, false, false, false, true]);
    assert!(key[0].count.unwrap() > 0 && key[6].count.unwrap() > 0);
    drop(port);
    std::fs::remove_dir_all(base).unwrap();
}
