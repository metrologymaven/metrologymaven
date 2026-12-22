//! STEP both ways. Our writer exports loose geometry only, so the solids it cannot write are
//! made here: every point, curve, surface, unit and context is the writer's own, and this file
//! adds only the topology entities that tie them together (vertices to shell to B-rep). When
//! IO.CAD.STEP.BREP or a solid writer lands, replace [`compose`] and extend [`from_springrep`].

use std::collections::{BTreeMap, BTreeSet};

use fid_geo_cad::Sense;
use fid_geo_frame::{FrameId, FrameTree, LengthUnit};
use fid_geo_nurbs::{AnalyticCurve, AnalyticSurface};
use fid_io_cad_export::{
    stepw::{render, Options, Selected, Unit},
    ElementId, ElementInput, Extent, Geometry,
};
use fid_io_step::{
    geom::{CurveRef, GeomOptions, SurfaceRef},
    map_geometry, parse, print, resolve_header, HeaderOptions, Ident, Instance, P21File, Param, StepText,
};
use springrep::{
    geom::Curve as SCurve,
    measure,
    step::{self, ReadOptions},
    topo::Brep,
};

use crate::{
    err,
    parts::{Ours, Part, Shape, Span, P3},
    report::{dist, Report, Rng, Who, T_EVAL, T_LIN, T_REL},
    Res,
};

const STAMP: &str = "2026-12-22T00:00:00Z";

/// Whether faces and edges refer to the unbounded basis geometry or to the writer's bounded
/// entities (`RECTANGULAR_TRIMMED_SURFACE`, `TRIMMED_CURVE`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refer {
    Basis,
    Bounded,
}

pub struct Composite {
    pub bytes: Vec<u8>,
    /// The `ADVANCED_FACE` of each face of our body, in our order.
    pub faces: Vec<u64>,
}

fn id(i: usize) -> Res<ElementId> {
    ElementId::parse(&format!("018ee362-73fa-7000-8000-{i:012}")).map_err(err)
}

/// Name, geometry, extent of an unbounded one, and the range of an arc.
type Item = (String, Geometry, Option<Extent>, Option<(f64, f64)>);

/// Every vertex, edge curve and face surface of the body as elements for our writer.
fn elements(o: &Ours) -> Res<Vec<Item>> {
    let mut out = Vec::new();
    for (i, v) in o.body.vertices().iter().enumerate() {
        out.push((format!("v{i}"), Geometry::Point(v.point()), None, None));
    }
    for (i, e) in o.body.edges().iter().enumerate() {
        let c = e.curve().ok_or("edge without a curve")?;
        let [a, b] = e.param_range();
        let (g, x, arc) = match (c.as_analytic(), c.as_nurbs()) {
            (Some(AnalyticCurve::Line(l)), _) => (Geometry::Line(*l), Some(Extent::Line(a, b)), None),
            (Some(AnalyticCurve::Circle(c)), _) => (Geometry::Circle(*c), None, Some((a, b))),
            (Some(AnalyticCurve::Ellipse(c)), _) => (Geometry::Ellipse(*c), None, None),
            (_, Some(n)) => (Geometry::NurbsCurve(n.clone()), None, None),
            _ => return Err("unknown curve".into()),
        };
        out.push((format!("e{i}"), g, x, arc));
    }
    for (i, f) in o.body.faces().iter().enumerate() {
        let s = f.surface();
        let g = match (s.as_analytic(), s.as_nurbs()) {
            (Some(AnalyticSurface::Plane(p)), _) => Geometry::Plane(*p),
            (Some(AnalyticSurface::Cylinder(p)), _) => Geometry::Cylinder(*p),
            (Some(AnalyticSurface::Cone(p)), _) => Geometry::Cone(*p),
            (Some(AnalyticSurface::Sphere(p)), _) => Geometry::Sphere(*p),
            (Some(AnalyticSurface::Torus(p)), _) => Geometry::Torus(*p),
            (_, Some(n)) => Geometry::NurbsSurface(n.clone()),
            _ => return Err("unknown surface".into()),
        };
        // Bodies keep canonical order; the extents were recorded by label.
        let label = f.id().to_string();
        let k: usize = label.trim_matches(|c: char| !c.is_ascii_digit()).parse().map_err(err)?;
        let extent = o.extents.get(k).copied().flatten().map(|s| match s {
            Span::Rect(a, b, c, d) => Extent::Rect(a, b, c, d),
            Span::Axial(a, b) => Extent::Axial(a, b),
        });
        out.push((format!("f{i}"), g, extent, None));
    }
    Ok(out)
}

/// The writer's file for the body's loose geometry, exactly as a user would get it.
pub fn loose(o: &Ours, unit: Unit, arcs: bool) -> Res<Vec<u8>> {
    let items = elements(o)?;
    let selected: Vec<Selected<'_>> = items
        .iter()
        .enumerate()
        .map(|(i, (name, geom, extent, arc))| {
            let e = ElementInput { element: id(i)?, name, frame: FrameId::WORLD, geom, extent: *extent, points: None };
            Ok(match arc {
                Some((a, b)) if arcs && b - a < 6.0 => Selected::Arc { circle: e, start: *a, end: *b },
                _ => Selected::Element(e),
            })
        })
        .collect::<Res<_>>()?;
    let options =
        Options { frame: FrameId::WORLD, unit, journal_timestamp: STAMP, margin_m: 0.0, skip_unsupported: false };
    Ok(render(&FrameTree::new(), &selected, &options).map_err(|e| e.code.to_string())?.bytes)
}

struct Adder {
    file: P21File,
}

impl Adder {
    fn put(&mut self, name: &str, params: Vec<Param>) -> Res<Param> {
        let number = self.file.data.keys().next_back().copied().unwrap_or(0) + 1;
        let name = Ident::new(name).ok_or("bad entity name")?;
        self.file.data.insert(number, Instance { number, parts: vec![(name, params)], offset: 0 });
        Ok(Param::Ref(number))
    }
}

fn find<'a>(f: &'a P21File, name: &str) -> Res<&'a [Param]> {
    f.data
        .values()
        .flat_map(|i| i.parts.iter())
        .find(|(n, _)| n.as_str() == name)
        .map(|(_, p)| p.as_slice())
        .ok_or_else(|| format!("no {name}"))
}

/// A solid from the writer's geometry and this file's topology.
pub fn compose(o: &Ours, unit: Unit, refer: Refer) -> Res<Composite> {
    let file = parse(&loose(o, unit, refer == Refer::Bounded)?).map_err(err)?;
    let Some(Param::List(items)) = find(&file, "GEOMETRIC_SET")?.get(1).cloned() else {
        return Err("no geometric set".into());
    };
    let context = find(&file, "SHAPE_REPRESENTATION")?.get(2).cloned().ok_or("no context")?;
    let basis = |p: &Param| -> Res<Param> {
        let Param::Ref(n) = p else { return Err("element is not a reference".into()) };
        let inst = file.data.get(n).ok_or("dangling element")?;
        let (name, params) = inst.parts.first().ok_or("empty instance")?;
        let bounded = matches!(name.as_str(), "TRIMMED_CURVE" | "RECTANGULAR_TRIMMED_SURFACE");
        Ok(if bounded && refer == Refer::Basis { params.get(1).cloned().ok_or("no basis")? } else { p.clone() })
    };
    let items: Vec<Param> = items.iter().map(basis).collect::<Res<_>>()?;
    let b = &o.body;
    let (nv, ne) = (b.vertices().len(), b.edges().len());
    let t = || Param::Str(StepText::new(""));
    let flag = |same: bool| -> Res<Param> { Ok(Param::Enum(Ident::new(if same { "T" } else { "F" }).ok_or("flag")?)) };
    let get = |v: &[Param], i: usize| v.get(i).cloned().ok_or_else(|| "missing item".to_string());
    let mut a = Adder { file: file.clone() };
    let mut verts = Vec::new();
    for i in 0..nv {
        verts.push(a.put("VERTEX_POINT", vec![t(), get(&items, i)?])?);
    }
    let mut edges = Vec::new();
    for (i, e) in b.edges().iter().enumerate() {
        let (s, z) = (get(&verts, e.start().index())?, get(&verts, e.end().index())?);
        edges.push(a.put("EDGE_CURVE", vec![t(), s, z, get(&items, nv + i)?, flag(true)?])?);
    }
    let mut faces = Vec::new();
    for (i, f) in b.faces().iter().enumerate() {
        let mut bounds = Vec::new();
        for &l in f.loops() {
            let l = b.r#loop(l).ok_or("loop")?;
            let mut uses = Vec::new();
            for &c in l.coedges() {
                let c = b.coedge(c).ok_or("coedge")?;
                let e = get(&edges, c.edge().index())?;
                let p = vec![t(), Param::Derived, Param::Derived, e, flag(c.sense() == Sense::Same)?];
                uses.push(a.put("ORIENTED_EDGE", p)?);
            }
            let ring = a.put("EDGE_LOOP", vec![t(), Param::List(uses)])?;
            let kind = if l.outer() { "FACE_OUTER_BOUND" } else { "FACE_BOUND" };
            bounds.push(a.put(kind, vec![t(), ring, flag(true)?])?);
        }
        let p = vec![t(), Param::List(bounds), get(&items, nv + ne + i)?, flag(f.sense() == Sense::Same)?];
        faces.push(a.put("ADVANCED_FACE", p)?);
    }
    let numbers = faces.iter().filter_map(|p| if let Param::Ref(n) = p { Some(*n) } else { None }).collect();
    let shell = a.put("CLOSED_SHELL", vec![t(), Param::List(faces)])?;
    let solid = a.put("MANIFOLD_SOLID_BREP", vec![t(), shell])?;
    a.put("ADVANCED_BREP_SHAPE_REPRESENTATION", vec![t(), Param::List(vec![solid]), context])?;
    Ok(Composite { bytes: print(&a.file).map_err(err)?.into_bytes(), faces: numbers })
}

/// Faces, edges that are not poles, and the vertices some edge uses, of a springrep body.
/// (Its revolved bodies also keep the profile's corners on the axis as vertices nothing uses.)
pub fn counts(b: &Brep) -> [usize; 3] {
    let edges = b.edge_ids().filter(|&e| !b.edge(e).is_degenerate()).count();
    let used: BTreeSet<P3Bits> = b
        .edge_ids()
        .flat_map(|e| [b.edge(e).start, b.edge(e).end])
        .map(|v| b.vertex(v).point.to_array().map(f64::to_bits))
        .collect();
    [b.face_count(), edges, used.len()]
}

type P3Bits = [u64; 3];

fn measure_against(r: &mut Report, id: &str, part: &Part, b: &Brep, expect: Option<[usize; 3]>, tag: &str) {
    let x = part.exact();
    let at = || format!("{} {tag}", part.label());
    let (area, volume) = measure::area_and_volume(b);
    r.diff(&format!("{id}: volume"), Who::Springrep, volume / x.volume - 1.0, T_REL, "rel", at);
    r.diff(&format!("{id}: area"), Who::Springrep, area / x.area - 1.0, T_REL, "rel", at);
    let bb = measure::bbox(b);
    for (got, want) in [(bb.min.to_array(), part.bbox()[0]), (bb.max.to_array(), part.bbox()[1])] {
        for k in 0..3 {
            r.diff(&format!("{id}: bounding box"), Who::Springrep, got[k] - want[k], T_LIN, "mm", at);
        }
    }
    if let Some(want) = expect {
        let got = counts(b);
        r.yes(&format!("{id}: face, edge, vertex counts"), Who::Springrep, got == want, || {
            format!("{} {tag}: {got:?}, expected {want:?}", part.label())
        });
    }
}

/// Check 1: our writer to springrep's reader.
pub fn to_springrep(r: &mut Report, part: &Part) -> Res<()> {
    let o = part.body()?;
    let c = part.exact().counts;
    let own = [o.body.faces().len(), o.body.edges().len(), o.body.vertices().len()];
    r.yes("1 our body: face, edge, vertex counts", Who::Ours, own == c, || format!("{} {own:?}", part.label()));
    // What a user gets today: syntax springrep reads, but no solid in it.
    let raw = loose(&o, Unit::Mm, true)?;
    let said = step::read(&raw, "x").map(|_| String::new()).unwrap_or_else(|e| e.to_string());
    r.yes(
        "1 writer file as is: parsed, refused only for holding no solid",
        Who::Ours,
        said.contains("holds no solids"),
        || format!("{}: {said:?}", part.label()),
    );
    for (unit, u) in [(Unit::Mm, "mm"), (Unit::M, "m"), (Unit::Inch, "inch")] {
        for refer in [Refer::Basis, Refer::Bounded] {
            let tag = format!("({u}, {refer:?})");
            let file = compose(&o, unit, refer)?;
            for strict in [true, false] {
                let id = "1 writer geometry + harness topology: accepted by springrep";
                let got = step::read_with(&file.bytes, "x", &ReadOptions::default().strict(strict));
                let (ok, why) = match &got {
                    Ok(i) => (
                        i.rejected.is_empty()
                            && i.healed.is_empty()
                            && i.tolerant.is_empty()
                            && i.crossed.is_empty()
                            && i.turned_bounds.is_empty()
                            && i.brep.solid_ids().count() == 1,
                        format!(
                            "rejected {:?} healed {:?} tolerant {:?} crossed {} turned {}",
                            i.rejected,
                            i.healed.iter().map(|h| (h.moved, h.what.clone())).collect::<Vec<_>>(),
                            i.tolerant.iter().map(|t| t.largest).collect::<Vec<_>>(),
                            i.crossed.len(),
                            i.turned_bounds.len()
                        ),
                    ),
                    Err(e) => (false, e.to_string()),
                };
                r.yes(id, Who::Springrep, ok, || format!("{} {tag} strict={strict}: {why}", part.label()));
                if let (Ok(i), true) = (got, strict) {
                    if i.brep.solid_ids().count() == 1 {
                        measure_against(r, "1 our STEP geometry read by springrep", part, &i.brep, Some(c), &tag);
                    }
                }
            }
        }
    }
    Ok(())
}

/// The point of a mapped surface of ours nearest a point, metres in and out.
fn foot(s: &SurfaceRef, p: P3) -> Res<P3> {
    match s {
        SurfaceRef::Analytic(a) => Ok(a.invert(p).map_err(err)?.foot),
        SurfaceRef::Nurbs(n)
        | SurfaceRef::Extrusion { nurbs: n, .. }
        | SurfaceRef::Revolution { nurbs: n, .. }
        | SurfaceRef::Approximated(n) => Ok(fid_geo_nurbs::invert_surface(n, p).map_err(err)?.foot),
    }
}

/// The 3D curve behind trims and surface curves.
fn curve_of(curves: &BTreeMap<u64, CurveRef>, mut n: u64) -> Res<&CurveRef> {
    for _ in 0..8 {
        match curves.get(&n).ok_or_else(|| format!("curve #{n} not mapped"))? {
            CurveRef::Trimmed(t) => n = t.basis,
            CurveRef::Surface { curve_3d, .. } => n = *curve_3d,
            c => return Ok(c),
        }
    }
    Err("curve nesting".into())
}

fn curve_foot(c: &CurveRef, p: P3) -> Res<P3> {
    Ok(match c {
        CurveRef::Line { line, .. } => line.invert(p).map_err(err)?.foot,
        CurveRef::Circle(c) => c.invert(p).map_err(err)?.foot,
        CurveRef::Ellipse(c) => c.invert(p).map_err(err)?.foot,
        CurveRef::Nurbs(c) | CurveRef::Polyline(c) => fid_geo_nurbs::invert_curve(c, p).map_err(err)?.foot,
        _ => return Err("not a 3D curve".into()),
    })
}

fn refs(p: Option<&Param>) -> Vec<u64> {
    match p {
        Some(Param::Ref(n)) => vec![*n],
        Some(Param::List(v)) => v.iter().filter_map(|x| if let Param::Ref(n) = x { Some(*n) } else { None }).collect(),
        _ => Vec::new(),
    }
}

/// Check 2: springrep's construction and writer to our parser and geometry mapping.
pub fn from_springrep(r: &mut Report, part: &Part) -> Res<()> {
    let b = part.springrep()?;
    let label = part.label();
    // It turns the dome's profile about the axis, so the dome gains a seam and a vertex at its top.
    let want = if matches!(part.shape, Shape::Dome(..)) { [3, 4, 3] } else { part.exact().counts };
    measure_against(r, "2 springrep's own construction", part, &b, Some(want), "");
    let (text, order) = step::write_faces(&b, "part").map_err(err)?;
    let file = parse(text.as_bytes()).map_err(err)?;
    let header = match resolve_header(&file, &HeaderOptions::default()) {
        Ok(h) => h,
        Err(e) => {
            r.yes("2 springrep's STEP: our header reader finds the file's units [O3]", Who::Ours, false, || {
                format!("{label}: {e:?}")
            });
            let unit = Some(LengthUnit::Mm);
            resolve_header(&file, &HeaderOptions { unit, ..HeaderOptions::default() }).map_err(err)?
        }
    };
    let map = map_geometry(&file, &header, &GeomOptions::default()).map_err(err)?;
    r.yes("2 springrep's STEP parsed and mapped by us, nothing skipped", Who::Ours, map.skipped.is_empty(), || {
        format!("{label}: {:?}", map.skipped)
    });
    let named = |name: &str| -> Vec<(u64, &[Param])> {
        file.data
            .iter()
            .filter_map(|(n, i)| i.parts.iter().find(|(k, _)| k.as_str() == name).map(|(_, p)| (*n, p.as_slice())))
            .collect()
    };
    let faces = named("ADVANCED_FACE");
    let raw = [faces.len(), named("EDGE_CURVE").len(), named("VERTEX_POINT").len()];
    r.yes("2 entity counts in springrep's file", Who::Ours, raw == counts(&b), || {
        format!("{label}: {raw:?} against {:?}", counts(&b))
    });
    let mut rng = Rng::new(&label);
    for ((_, params), f) in faces.iter().zip(&order) {
        let n = *refs(params.get(2)).first().ok_or("face without a surface")?;
        let Some(ours) = map.surfaces.get(&n) else { continue };
        let theirs = &b.face(*f).surface;
        let (lo, hi) = measure::face_uv_bounds(&b, *f);
        for _ in 0..25 {
            let p = theirs.eval(rng.within(lo.x, hi.x), rng.within(lo.y, hi.y)).to_array();
            let q = foot(ours, p.map(|x| x / 1000.0))?.map(|x| x * 1000.0);
            // A search on a B-spline converges to its own tolerance, a closed form to rounding.
            let (id, tol) = match ours {
                SurfaceRef::Analytic(_) => ("2 analytic faces: springrep's points on our mapped surface", T_EVAL),
                _ => ("2 spline and revolved faces: springrep's points on our mapped surface", T_LIN),
            };
            r.diff(id, Who::Between, dist(p, q), tol, "mm", || format!("{label} {} at {p:?}", theirs.kind()));
        }
    }
    // Edges in file order are springrep's non-degenerate edges in arena order.
    let edges: Vec<_> = b.edge_ids().filter(|&e| !b.edge(e).is_degenerate()).collect();
    let mut matched = 0;
    for (_, params) in named("EDGE_CURVE") {
        let ends: Vec<P3> = [1, 2]
            .iter()
            .filter_map(|&k| refs(params.get(k)).first().copied())
            .filter_map(|v| file.data.get(&v))
            .filter_map(|v| refs(v.parts.first()?.1.get(1)).first().copied())
            .filter_map(|p| map.points.get(&p).map(|x| x.map(|c| c * 1000.0)))
            .collect();
        let [s, z] = ends.as_slice() else { return Err("edge without mapped ends".into()) };
        let c = curve_of(&map.curves, *refs(params.get(3)).first().ok_or("edge without a curve")?)?;
        // The edge of springrep's with these ends whose middle is on our curve.
        let mut best = f64::INFINITY;
        for &e in &edges {
            let e = b.edge(e);
            let (vs, vz) = (b.vertex(e.start).point.to_array(), b.vertex(e.end).point.to_array());
            if dist(vs, *s).max(dist(vz, *z)).min(dist(vs, *z).max(dist(vz, *s))) > T_LIN {
                continue;
            }
            let Some(curve) = &e.curve else { continue };
            let mut worst = 0.0f64;
            for k in 0..=10 {
                let t = e.range.0 + (e.range.1 - e.range.0) * f64::from(k) / 10.0;
                let p = SCurve::eval(curve, t).to_array();
                worst = worst.max(dist(p, curve_foot(c, p.map(|x| x / 1000.0))?.map(|x| x * 1000.0)));
            }
            best = best.min(worst);
        }
        matched += 1;
        r.diff("2 edges: springrep's points on our mapped curve", Who::Between, best, T_LIN, "mm", || label.clone());
    }
    r.yes("2 every edge matched", Who::Ours, matched == edges.len(), || label.clone());
    // Our parser and printer lose nothing springrep needs.
    let again = print(&file).map_err(err)?;
    match step::read_with(again.as_bytes(), "x", &ReadOptions::default().strict(true)) {
        Ok(i) if i.rejected.is_empty() => {
            measure_against(r, "2 springrep's file, reprinted by us, read back by springrep", part, &i.brep, None, "")
        }
        Ok(i) => r.yes("2 reprinted file accepted", Who::Ours, false, || format!("{label}: {:?}", i.rejected)),
        Err(e) => r.yes("2 reprinted file accepted", Who::Ours, false, || format!("{label}: {e}")),
    }
    Ok(())
}
