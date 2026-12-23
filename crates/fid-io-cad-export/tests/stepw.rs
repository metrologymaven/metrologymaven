#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
use fid_canon::CValue::{self, Arr, Num, Obj, Str};
use fid_geo_frame::{FrameId, FrameTree};
use fid_geo_nurbs::{
    AnalyticSurface, Circle, Cone, Cylinder, Line, NurbsCurve, NurbsCurveParts, Placement, Plane, Sphere,
};
use fid_io_cad_export::{stepw::*, *};
use fid_io_reg::{env::export::ExportEnv, Principal, Registry, RootAccess, RootId, RootSet};
use fid_io_step::{
    geom::{CurveRef, SurfaceRef},
    map_geometry, parse, resolve_header, Param,
};
use std::{collections::BTreeMap, fs};

const T: &str = "2026-12-19T18:05:57Z";
fn id(i: usize) -> ElementId {
    ElementId::parse(&format!("018ee362-73fa-7000-8000-{i:012}")).unwrap()
}
fn options(unit: Unit) -> Options<'static> {
    Options {
        frame: FrameId::WORLD,
        margin_m: 0.,
        unit,
        journal_timestamp: T,
        program_version: env!("CARGO_PKG_VERSION"),
        skip_unsupported: false,
    }
}
fn select<'a>(id: usize, name: &'a str, geom: &'a Geometry, extent: Option<Extent>) -> ElementInput<'a> {
    ElementInput { element: self::id(id), name, frame: FrameId::WORLD, geom, extent, points: None }
}
fn n(v: &CValue) -> f64 {
    let Num(x) = v else { unreachable!() };
    *x
}
fn nums(v: &CValue) -> Vec<f64> {
    let Arr(items) = v else { unreachable!() };
    items.iter().map(n).collect()
}
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a}/{b}")
}
fn fixture() -> Vec<(String, Geometry, Option<Extent>)> {
    let Arr(features) =
        fid_canon::parse(include_bytes!("../../../fixtures/io/cad/export/stepw/features.json")).unwrap()
    else {
        unreachable!()
    };
    features
        .into_iter()
        .map(|raw| {
            let Obj(v) = raw else { unreachable!() };
            let (Str(name), Str(kind)) = (&v["name"], &v["kind"]) else { unreachable!() };
            let p: [f64; 3] = nums(&v["origin"]).try_into().unwrap();
            let pl = Placement::new(p, [0., 0., 1.], [1., 0., 0.]).unwrap();
            let x = v.get("interval").map(nums).unwrap_or_default();
            let (geom, ext) = match kind.as_str() {
                "point" => (Geometry::Point(p), None),
                "line" => (Geometry::Line(Line::new(pl)), Some(Extent::Line(x[0], x[1]))),
                "plane" => (Geometry::Plane(Plane::new(pl)), Some(Extent::Rect(x[0], x[1], x[2], x[3]))),
                "circle" => (Geometry::Circle(Circle::new(pl, n(&v["radius"])).unwrap()), None),
                "cylinder" => {
                    (Geometry::Cylinder(Cylinder::new(pl, n(&v["radius"])).unwrap()), Some(Extent::Axial(x[0], x[1])))
                }
                _ => unreachable!(),
            };
            (name.clone(), geom, ext)
        })
        .collect()
}

#[test]
fn planned_step() {
    let data = fixture();
    let mut items =
        data.iter().enumerate().map(|(i, (name, g, e))| Selected::Element(select(i, name, g, *e))).collect::<Vec<_>>();
    let tree = FrameTree::new();
    for (unit, scale) in [(Unit::Mm, 0.001), (Unit::M, 1.), (Unit::Inch, 0.0254)] {
        let opts = options(unit);
        let doc = render(&tree, &items, &opts).unwrap();
        assert_eq!(doc.bytes, render(&tree, &items, &opts).unwrap().bytes);
        let file = parse(&doc.bytes).unwrap();
        assert!(file.report.dangling.is_empty());
        let header = resolve_header(&file, &Default::default()).unwrap();
        assert_eq!(header.contexts.values().next().unwrap().length_factor_m, scale);
        let geom = map_geometry(&file, &header, &Default::default()).unwrap();
        let set = file.data.values().find(|x| x.parts[0].0.as_str() == "GEOMETRIC_SET").unwrap();
        let Param::List(entries) = &set.parts[0].1[1] else { unreachable!() };
        assert_eq!(entries.len(), 5);
        for (entry, (name, g, e)) in entries.iter().zip(&data) {
            let Param::Ref(idx) = entry else { unreachable!() };
            let params = &file.data[idx].parts[0].1;
            assert_eq!(params[0], Param::Str(fid_io_step::StepText::new(name)));
            match g {
                Geometry::Point(p) => {
                    for (a, b) in geom.points[idx].iter().zip(p) {
                        close(*a, *b)
                    }
                }
                Geometry::Line(l) => {
                    let CurveRef::Trimmed(t) = &geom.curves[idx] else { unreachable!() };
                    close(t.trim_1.param.unwrap(), -0.001);
                    close(t.trim_2.param.unwrap(), 0.004);
                    let CurveRef::Line { line, .. } = &geom.curves[&t.basis] else { unreachable!() };
                    assert_eq!(line.placement().ref_dir(), l.placement().ref_dir());
                }
                Geometry::Circle(c) => {
                    let CurveRef::Circle(read) = &geom.curves[idx] else { unreachable!() };
                    close(read.radius(), c.radius());
                    for (a, b) in read.placement().origin().into_iter().zip(c.placement().origin()) {
                        close(a, b)
                    }
                }
                _ => {
                    let Param::Ref(basis) = params[1] else { unreachable!() };
                    let SurfaceRef::Analytic(s) = &geom.surfaces[&basis] else { unreachable!() };
                    let offset = match (g, s) {
                        (Geometry::Plane(p), AnalyticSurface::Plane(r)) => {
                            close(p.placement().origin()[2], r.placement().origin()[2]);
                            2
                        }
                        (Geometry::Cylinder(c), AnalyticSurface::Cylinder(r)) => {
                            close(c.radius(), r.radius());
                            close(c.placement().origin()[2], r.placement().origin()[2]);
                            4
                        }
                        _ => unreachable!(),
                    };
                    for (i, (a, b)) in e.unwrap().intervals().into_iter().enumerate() {
                        let Param::Real(low, _) = params[offset + 2 * i] else { unreachable!() };
                        let Param::Real(high, _) = params[offset + 2 * i + 1] else { unreachable!() };
                        close(low * scale, a);
                        close(high * scale, b);
                    }
                }
            }
        }
    }
    let temp = std::env::temp_dir().join(format!("fid-step-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let mut reg = Registry::new();
    register(&mut reg).unwrap();
    command_defs().unwrap();
    let mut roots = RootSet::new();
    roots.insert(RootId::new("out").unwrap(), RootAccess::Export, &temp);
    let env = ExportEnv::new(&reg, &roots, Principal::Agent);
    items.push(Selected::Unsupported(id(5)));
    let mut args = BTreeMap::from([
        ("elements".into(), Arr((0..6).map(|i| Str(id(i).to_string())).collect())),
        ("target".into(), Str("root://out/out.step".into())),
        ("unit".into(), Str("mm".into())),
    ]);
    let err = run(&env, &tree, &items, T, env!("CARGO_PKG_VERSION"), &Obj(args.clone())).err().unwrap();
    assert_eq!((err.code, err.element), ("element_unsupported", Some(id(5))));
    assert!(!temp.join("out.step").exists());
    args.insert("skip_unsupported".into(), CValue::Bool(true));
    let result = run(&env, &tree, &items, T, env!("CARGO_PKG_VERSION"), &Obj(args)).unwrap();
    assert!(result.report.warnings_total() >= 6);
    parse(&fs::read(temp.join("out.step")).unwrap()).unwrap();
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn arcs_and_rational_curve() {
    let pl = Placement::new([0.; 3], [0., 0., 1.], [1., 0., 0.]).unwrap();
    let circle = Geometry::Circle(Circle::new(pl, 1.).unwrap());
    let cone = Geometry::Cone(Cone::new(pl, 0.005, 0.2).unwrap());
    let sphere = Geometry::Sphere(Sphere::new(pl, 0.002).unwrap());
    let curve = Geometry::NurbsCurve(
        NurbsCurve::new(NurbsCurveParts {
            degree: 1,
            knots: vec![0., 0., 1., 1.],
            ctrl: vec![[0.; 3], [0.1, 0., 0.]],
            weights: Some(vec![1., 0.5]),
            periodic: false,
        })
        .unwrap(),
    );
    let items = [
        Selected::Arc { circle: select(1, "arc", &circle, None), start: 0.1, end: 2.0 },
        Selected::Element(select(2, "cone", &cone, Some(Extent::Axial(0., 0.001)))),
        Selected::Element(select(3, "sphere", &sphere, None)),
        Selected::Element(select(4, "spline", &curve, None)),
    ];
    let doc = render(&FrameTree::new(), &items, &options(Unit::Mm)).unwrap();
    let file = parse(&doc.bytes).unwrap();
    let header = resolve_header(&file, &Default::default()).unwrap();
    let geom = map_geometry(&file, &header, &Default::default()).unwrap();
    assert!(geom.curves.values().any(|c| matches!(c,CurveRef::Nurbs(r) if r.is_rational())));
    assert!(geom.curves.values().any(|c| matches!(c,CurveRef::Trimmed(r) if r.trim_1.param==Some(0.1))));
    assert!(geom
        .surfaces
        .values()
        .any(|s| matches!(s,SurfaceRef::Analytic(AnalyticSurface::Cone(c)) if (c.half_angle()-0.2).abs()<1e-9)));
}
