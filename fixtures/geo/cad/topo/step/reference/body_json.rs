//! Writes the bodies of STEP files in the fixture format of GEO.CAD.TOPO (metres), one JSON file
//! per body: how `fixtures/geo/cad/topo/step/` was made. It needs the STEP reader of
//! IO.CAD.STEP.BREP, so it is an example of `fid-io-step`:
//!
//! `cargo run --release -p fid-io-step --example body_json -- OUT_DIR FILE...`

use std::fmt::Write as _;

use fid_geo_cad::{Body, Coedge, Curve2, CurveDef, CurveParams, Edge, Face, Frame, Loop, Sense, Shell, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::NurbsCurve;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{build_bodies, parse_with, resolve_header, BrepOptions, HeaderOptions, ParseOptions};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() -> Res<()> {
    let mut args = std::env::args().skip(1);
    let out = args.next().ok_or("no output directory")?;
    for path in args {
        let bytes = std::fs::read(&path)?;
        let mut budget = Budget::new(Principal::Script, &LimitRequest::default())?;
        let file = parse_with(&bytes, &mut budget, &ParseOptions::default())?;
        let header = resolve_header(&file, &HeaderOptions::default())?;
        let id = |n: u64| {
            let mut b = [0x57; 16];
            b[..8].copy_from_slice(&n.to_le_bytes());
            b
        };
        let built = build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false)?;
        let stem = std::path::Path::new(&path).file_stem().and_then(|s| s.to_str()).ok_or("no file name")?;
        for (k, b) in built.bodies.iter().enumerate() {
            let name = if built.bodies.len() == 1 { stem.to_string() } else { format!("{stem}_{k}") };
            std::fs::write(format!("{out}/{name}.json"), json(stem, &b.body, b.tolerance_m)?)?;
        }
    }
    Ok(())
}

fn sense(s: Sense) -> &'static str {
    if s == Sense::Same {
        "same"
    } else {
        "reversed"
    }
}

fn frame(f: &Frame) -> String {
    format!("\"origin\": {:?}, \"axis\": {:?}, \"ref_dir\": {:?}", f.origin, f.axis, f.ref_dir)
}

fn weights(w: Option<&[f64]>) -> String {
    w.map_or("null".into(), |w| format!("{w:?}"))
}

fn nurbs(c: NurbsCurve) -> String {
    let c = c.into_parts();
    format!(
        "{{\"type\": \"nurbs\", \"degree\": {}, \"periodic\": {}, \"knots\": {:?}, \"ctrl\": {:?}, \"weights\": {}}}",
        c.degree,
        c.periodic,
        c.knots,
        c.ctrl,
        weights(c.weights.as_deref())
    )
}

fn curve(c: &CurveDef) -> Res<String> {
    if let Some(n) = c.as_nurbs() {
        return Ok(nurbs(n.clone()));
    }
    Ok(match c.params().ok_or("no curve")? {
        CurveParams::Line { frame: f } => format!("{{\"type\": \"line\", {}}}", frame(f)),
        CurveParams::Circle { frame: f, radius } => {
            format!("{{\"type\": \"circle\", \"radius\": {radius:?}, {}}}", frame(f))
        }
        CurveParams::Ellipse { frame: f, semi_axis_1, semi_axis_2 } => format!(
            "{{\"type\": \"ellipse\", \"semi_axis_1\": {semi_axis_1:?}, \"semi_axis_2\": {semi_axis_2:?}, {}}}",
            frame(f)
        ),
    })
}

fn pcurve(c: Option<&Curve2>) -> Res<String> {
    let Some(c) = c else { return Ok("null".into()) };
    if let Some((o, d)) = c.as_line() {
        return Ok(format!("{{\"type\": \"line2\", \"origin\": {o:?}, \"dir\": {d:?}}}"));
    }
    Ok(nurbs(c.as_nurbs().ok_or("no pcurve")?.clone()))
}

fn surface(s: &SurfaceDef) -> Res<String> {
    if let Some(n) = s.as_nurbs() {
        let n = n.clone().into_parts();
        return Ok(format!(
            "{{\"type\": \"nurbs\", \"degree_u\": {}, \"degree_v\": {}, \"n_u\": {}, \"n_v\": {}, \"periodic_u\": {}, \
             \"periodic_v\": {}, \"knots_u\": {:?}, \"knots_v\": {:?}, \"ctrl\": {:?}, \"weights\": {}}}",
            n.degree_u,
            n.degree_v,
            n.n_u,
            n.n_v,
            n.periodic_u,
            n.periodic_v,
            n.knots_u,
            n.knots_v,
            n.ctrl,
            weights(n.weights.as_deref())
        ));
    }
    Ok(match s.params().ok_or("no surface")? {
        SurfaceParams::Plane { frame: f } => format!("{{\"type\": \"plane\", {}}}", frame(f)),
        SurfaceParams::Cylinder { frame: f, radius } => {
            format!("{{\"type\": \"cylinder\", \"radius\": {radius:?}, {}}}", frame(f))
        }
        SurfaceParams::Cone { frame: f, radius, half_angle } => {
            format!("{{\"type\": \"cone\", \"radius\": {radius:?}, \"half_angle\": {half_angle:?}, {}}}", frame(f))
        }
        SurfaceParams::Sphere { frame: f, radius } => {
            format!("{{\"type\": \"sphere\", \"radius\": {radius:?}, {}}}", frame(f))
        }
        SurfaceParams::Torus { frame: f, major_radius, minor_radius } => format!(
            "{{\"type\": \"torus\", \"major_radius\": {major_radius:?}, \"minor_radius\": {minor_radius:?}, {}}}",
            frame(f)
        ),
    })
}

/// One line per entity.
fn json(stem: &str, b: &Body, tol: f64) -> Res<String> {
    let ix = |v: Vec<usize>| format!("{v:?}");
    let mut s = String::new();
    writeln!(s, "{{\n \"description\": \"the body of {stem}.stp of IO.CAD.STEP.BREP, in metres\",")?;
    writeln!(s, " \"license\": \"CC-BY-4.0\",\n \"tolerance_m\": {tol:?},")?;
    writeln!(s, " \"body_id\": \"{}\",", b.id().iter().map(|x| format!("{x:02x}")).collect::<String>())?;
    let mut list = |name: &str, rows: Vec<String>, last: bool| {
        writeln!(s, " \"{name}\": [\n  {}\n ]{}", rows.join(",\n  "), if last { "" } else { "," })
    };
    list("vertices", b.vertices().iter().map(|v| format!("{{\"point\": {:?}}}", v.point())).collect(), false)?;
    let edge = |e: &Edge| -> Res<String> {
        Ok(format!(
            "{{\"start\": {}, \"end\": {}, \"range\": {:?}, \"curve\": {}}}",
            e.start().index(),
            e.end().index(),
            e.param_range(),
            e.curve().map_or(Ok("null".into()), curve)?
        ))
    };
    list("edges", b.edges().iter().map(edge).collect::<Res<_>>()?, false)?;
    let coedge = |c: &Coedge| -> Res<String> {
        let (e, s) = (c.edge().index(), sense(c.sense()));
        Ok(format!("{{\"edge\": {e}, \"sense\": \"{s}\", \"pcurve\": {}}}", pcurve(c.pcurve())?))
    };
    list("coedges", b.coedges().iter().map(coedge).collect::<Res<_>>()?, false)?;
    let l = |l: &Loop| {
        format!("{{\"coedges\": {}, \"outer\": {}}}", ix(l.coedges().iter().map(|c| c.index()).collect()), l.outer())
    };
    list("loops", b.loops().iter().map(l).collect(), false)?;
    let face = |f: &Face| -> Res<String> {
        let ls = ix(f.loops().iter().map(|l| l.index()).collect());
        Ok(format!("{{\"sense\": \"{}\", \"loops\": {ls}, \"surface\": {}}}", sense(f.sense()), surface(f.surface())?))
    };
    list("faces", b.faces().iter().map(face).collect::<Res<_>>()?, false)?;
    let shell = |s: &Shell| {
        format!("{{\"faces\": {}, \"closed\": {}}}", ix(s.faces().iter().map(|f| f.index()).collect()), s.closed())
    };
    list("shells", b.shells().iter().map(shell).collect(), true)?;
    s.push_str("}\n");
    Ok(s)
}
