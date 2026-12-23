//! Trim and normal deviation of a measured edge (spec node `SCAN.EDGE.EDEV`).
use super::*;
use fid_geo_cad::TopologyId;
use fid_geo_frame::{transform_element, Transform};
use fid_geo_types::{GeometryElement, Mesh};
use fid_scan_edge::dev::{deviations, EdgeStats};
use fid_scan_edge::est::defaults::{resolve_method, ActualKind, MethodSource, MethodSpec};
use fid_scan_edge::est::silh::SLAB_HALF_WIDTH_M;
use fid_scan_edge::est::tang::{PERSISTENCE, THETA_RAD};
use fid_scan_edge::{
    extract_edge, stations, ActualView, MethodParams, NominalEdge, PROJECTED_SILHOUETTE, TANGENCY_BREAK,
};

pub const SPEC: Spec = Spec {
    id: "compare.edge_trim",
    title: "Compare a measured edge with nominal CAD edges",
    fields: &[
        ("nominal", "id"),
        ("face", "string"),
        ("edges", "string"),
        ("actual", "id"),
        ("alignment?", "alignment|active"),
        ("spacing", "number"),
        ("search", "number"),
        ("method?", "string"),
        ("theta?", "number"),
        ("persistence?", "integer"),
        ("slab_half_width?", "number"),
    ],
};

/// The entity called `name`, which is an imported label or an ID as this program prints it.
pub(super) fn entity<'a>(mut ids: impl Iterator<Item = &'a TopologyId>, name: &str) -> Result<TopologyId> {
    let called = |id: &TopologyId| matches!(id, TopologyId::Imported(l) if l.as_str() == name);
    ids.find(|id| called(id) || id.to_string() == name)
        .cloned()
        .ok_or_else(|| Error::with("scan.edge.unknown_entity", format!("{name:?} is not in the nominal body")))
}

/// The actual data in the nominal frame.
enum Actual {
    Mesh(Mesh),
    Cloud(PointCloud),
}

pub(super) fn run(p: &Project, a: &Args) -> Result<Pending> {
    let (nominal, handle) = (a.id("nominal")?, a.id("actual")?);
    let Some(Element::Cad { body, frame }) = p.elements.get(&nominal) else {
        return Err(Error::with("scan.edge.unknown_entity", "the nominal is not a CAD body".to_string()));
    };
    let face = entity(body.faces().iter().map(|f| f.id()), a.string("face")?)?;
    let names = a.string("edges")?.split(',');
    let edges = names.map(|n| entity(body.edges().iter().map(|e| e.id()), n)).collect::<Result<_>>()?;
    let spacing = a.num("spacing")?;
    let placed = stations(&NominalEdge::CadEdges { face, edges }, spacing, body.as_ref())
        .map_err(|e| Error::with(e.code(), e.to_string()))?;

    let source = p.elements.get(&handle);
    let (actual, kind) = match source {
        Some(Element::Cloud(c)) => (GeometryElement::PointCloud(c.data.as_ref().clone()), ActualKind::Cloud),
        Some(Element::Mesh(_) | Element::DerivedMesh(_)) => {
            (GeometryElement::Mesh(p.mesh(handle)?.mesh().clone()), ActualKind::Mesh)
        }
        _ => return Err(Error::new("scan.edge.unsupported_actual")),
    };
    let named: Vec<(&str, f64)> =
        [("theta", THETA_RAD), ("persistence", PERSISTENCE), ("slab_half_width", SLAB_HALF_WIDTH_M)]
            .into_iter()
            .filter_map(|(key, name)| a.num(key).ok().map(|v| (name, v)))
            .collect();
    let explicit = a.string("method").ok().map(|id| MethodSpec { id: id.to_string(), params: Vec::new() });
    let mut choice = resolve_method(explicit, kind, None).map_err(|e| Error::with(e.code(), e.to_string()))?;
    let slab =
        choice.method.id == TANGENCY_BREAK || (choice.method.id == PROJECTED_SILHOUETTE && kind == ActualKind::Cloud);
    for (name, value) in named {
        choice.method.params.retain(|(n, _)| n != name);
        choice.method.params.push((name.to_string(), value));
    }
    if slab && !a.has("slab_half_width") {
        // Half the station spacing: the slabs cover the edge once.
        choice.method.params.push((SLAB_HALF_WIDTH_M.to_string(), 0.5 * spacing));
    }
    let refused = |e: fid_scan_edge::ExtractError| Error::with(e.code(), e.to_string());
    let mut params = MethodParams::new(a.num("search")?).map_err(refused)?;
    for (name, value) in &choice.method.params {
        params = params.with_param(name, *value).map_err(refused)?;
    }

    // With partial normals only the points that have one can show a break.
    let actual = match (source, actual) {
        (Some(Element::Cloud(c)), _) if c.sparse.is_some() && choice.method.id == TANGENCY_BREAK => {
            let n = c.sparse.as_ref().ok_or_else(bad)?;
            let rows: Vec<u64> = (0..c.data.len()).filter(|&i| n.valid.get(i)).collect();
            let part = group::cut(c, &rows)?;
            let n = part.sparse.as_ref().ok_or_else(bad)?;
            GeometryElement::PointCloud(n.dense(&part.data)?)
        }
        (_, g) => g,
    };
    let mut inputs = vec![nominal, handle];
    let (mut from, mut pose, mut alignment) = (frame_of(&actual)?, None, CValue::Null);
    if let Some(key) = a.alignment()? {
        let Some(el @ Element::Alignment { from: f, to, pose: rigid }) = p.elements.get(&key) else {
            return Err(bad());
        };
        if *f != from {
            return Err(Error::new("geo.frame.mismatch"));
        }
        inputs.push(key);
        alignment = obj([("digest", text(el.digest().as_str())), ("element", text(&key.to_string()))]);
        from = *to;
        pose = Some(Transform::Rigid(*rigid));
    }
    if from != *frame {
        return Err(Error::new("geo.frame.mismatch"));
    }
    let moved = match pose {
        Some(t) => transform_element(&actual, &t, *frame).map_err(|e| Error::new(e.code()))?,
        None => actual,
    };
    let moved = match moved {
        GeometryElement::Mesh(m) => Actual::Mesh(m),
        GeometryElement::PointCloud(c) => Actual::Cloud(c),
        _ => return Err(bad()),
    };
    let view = match &moved {
        Actual::Mesh(m) => ActualView::Mesh(m),
        Actual::Cloud(c) => ActualView::Cloud(c),
    };
    let hits = extract_edge(&view, placed.stations(), &choice.method.id, &params).map_err(refused)?;
    let dev = deviations(placed.stations(), &hits).map_err(|_| Error::new("scan.edge.non_finite"))?;

    let vector = |v: [f64; 3]| sect::numbers(&v);
    let rows = placed.stations().iter().zip(&hits).zip(&dev.stations).map(|((s, hit), d)| {
        let mut row = vec![
            ("b", vector(s.b())),
            ("n", vector(s.n())),
            ("point", vector(s.point())),
            ("s_arc", CValue::Num(s.s_arc())),
            ("status", text(hit.status().as_str())),
            ("t", vector(s.t())),
        ];
        if let (Some(d), Some(q)) = (d, hit.point()) {
            row.extend([("actual", vector(q)), ("normal", CValue::Num(d.normal)), ("trim", CValue::Num(d.trim))]);
        } else if let Some(why) = hit.no_match() {
            row.push(("reason", text(why.code())));
        }
        CValue::Obj(row.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    });
    let rows = CValue::Arr(rows.collect());
    let stats = |s: &Option<EdgeStats>| match s {
        None => CValue::Null,
        Some(s) => obj([
            ("max", CValue::Num(s.max)),
            ("mean", CValue::Num(s.mean)),
            ("min", CValue::Num(s.min)),
            ("rms", CValue::Num(s.rms)),
        ]),
    };
    let recorded = hits.first().map(|h| h.params().named().to_vec()).unwrap_or_default();
    let mut method = vec![
        ("id", text(&choice.method.id)),
        ("params", CValue::Obj(recorded.into_iter().map(|(k, v)| (k, CValue::Num(v))).collect())),
        ("search", CValue::Num(params.search())),
        ("source", text(choice.source.as_str())),
    ];
    match &choice.source {
        MethodSource::Builtin(table) => method.push(("table", text(table))),
        MethodSource::Profile(reference) => method.push(("profile", text(reference))),
        MethodSource::Explicit => {}
    }
    let digest = |id: Uuid| p.elements.get(&id).map_or(CValue::Null, |e| text(e.digest().as_str()));
    let value = obj([
        ("actual", obj([("digest", digest(handle)), ("element", text(&handle.to_string()))])),
        ("alignment", alignment),
        ("edges", text(a.string("edges")?)),
        ("face", text(a.string("face")?)),
        ("method", CValue::Obj(method.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
        ("no_match", CValue::Num(dev.no_match as f64)),
        ("nominal", obj([("digest", digest(nominal)), ("element", text(&nominal.to_string()))])),
        ("normal", stats(&dev.normal)),
        ("spacing", CValue::Num(spacing)),
        ("stations", rows),
        ("trim", stats(&dev.trim)),
    ]);
    let outputs = vec![Record::element("edge_comparison", handle, value.clone())?];
    let without = dev.no_match as u64;
    let report = sect::told_of(value, (hits.len() as u64).saturating_sub(without), without);
    Ok(Pending { inputs, outputs, report, effect: None })
}

fn frame_of(g: &GeometryElement) -> Result<fid_geo_types::FrameRef> {
    match g {
        GeometryElement::Mesh(m) => Ok(m.frame()),
        GeometryElement::PointCloud(c) => Ok(c.frame()),
        _ => Err(bad()),
    }
}
