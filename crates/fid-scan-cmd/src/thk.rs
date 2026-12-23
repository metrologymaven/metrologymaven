//! Thickness commands (spec nodes `SCAN.THK.RAY`, `SPHERE`, `MAT` and `TFIELD`).
use super::*;
use fid_geo_dist::BatchConfig;
use fid_geo_types::PointSource;
use fid_scan_thk::{
    material::material_thickness, ray::ray_thickness, sphere::sphere_thickness, stats, Definition, Limits, RegionStats,
    SurfaceView, ThicknessFieldBuilder, ThicknessProvenance, ThkError, WallParams,
};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "compare.thickness_wall",
        title: "Measure wall thickness by rays or inscribed spheres",
        fields: &[
            ("source", "id"),
            ("method?", "ray|sphere"),
            ("max_thickness", "number"),
            ("max_angle?", "number"),
            ("epsilon?", "number"),
            ("corridor?", "number"),
            ("selection?", "id"),
        ],
    },
    Spec {
        id: "compare.thickness_material",
        title: "Measure material thickness to the nominal opposite side",
        fields: &[
            ("source", "id"),
            ("opposite_faces", "id"),
            ("alignment", "id"),
            ("method?", "normal|shortest"),
            ("max_thickness", "number"),
            ("max_angle?", "number"),
            ("selection?", "id"),
        ],
    },
    Spec {
        id: "compare.thickness_stats",
        title: "Classify thickness under limits, per region",
        fields: &[("field", "id"), ("min", "number"), ("max", "number"), ("regions?", "ids")],
    },
];
const STALE: &str = "geo.selection.stale";

impl From<ThkError> for Error {
    fn from(e: ThkError) -> Self {
        Error::with(e.code(), e.to_string())
    }
}

pub(super) fn run(p: &Project, id: &str, a: &Args, stream: Option<&mut dyn PointSource>) -> Result<Pending> {
    match id {
        "compare.thickness_wall" => wall(p, a),
        "compare.thickness_material" => material(p, a, stream),
        "compare.thickness_stats" => statistics(p, a),
        _ => Err(bad()),
    }
}

fn source(p: &Project, role: &'static str, id: Uuid) -> Result<(&'static str, String, Digest)> {
    let el = p.elements.get(&id).ok_or_else(|| Error::new("scan.thk.bad_source"))?;
    Ok((role, id.to_string(), el.digest()))
}
fn selected(role: &'static str, id: Uuid, mask: &[bool]) -> (&'static str, String, Digest) {
    let bytes: Vec<u8> = mask.iter().copied().map(u8::from).collect();
    (role, id.to_string(), Digest::from_bytes(digest_bytes(&bytes).0))
}
fn or(a: &Args, key: &str, default: f64) -> Result<f64> {
    if a.has(key) {
        a.num(key)
    } else {
        Ok(default)
    }
}
fn decimal(name: &'static str, v: f64) -> Result<(&'static str, String)> {
    let bytes = to_canonical_bytes(&CValue::Num(v)).map_err(|_| ThkError::BadParameter(name))?;
    Ok((name, String::from_utf8(bytes).map_err(|_| ThkError::BadParameter(name))?))
}

fn publish(source: Uuid, inputs: Vec<Uuid>, out: ThicknessFieldBuilder) -> Result<Pending> {
    let field = out.finish()?;
    let all = stats(&field, &Limits::new(0., f64::MAX)?, None)?;
    let report = obj([
        ("definition", text(field.provenance().definition.id())),
        ("valid", CValue::Num(all.within as f64)),
        ("no_match", CValue::Num(all.no_match as f64)),
        ("excluded", CValue::Num(all.excluded as f64)),
        ("edge_limited", CValue::Num(all.edge_limited as f64)),
        ("min_with_edges", sect::optional(all.min_with_edges)),
        ("min", sect::optional(all.min)),
        ("max", sect::optional(all.max)),
        ("mean", sect::optional(all.mean)),
    ]);
    let report = sect::told_of(report, all.within, all.no_match);
    Ok(Pending { inputs, outputs: vec![Element::Thickness { source, field: Box::new(field) }], report, effect: None })
}

fn wall(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("source")?;
    let mask = p.selection(a, "selection", id, STALE, Rows::Points)?;
    let sphere = a.string("method") == Ok("sphere");
    // The ball tests no angle and has no corridor; accepting them would promise what is not done.
    if sphere {
        for (key, name) in [("max_angle", "max_angle"), ("corridor", "corridor")] {
            if a.has(key) {
                return Err(ThkError::BadParameter(name).into());
            }
        }
    }
    let params = WallParams {
        max_angle: or(a, "max_angle", WallParams::DEFAULT_MAX_ANGLE)?,
        epsilon: or(a, "epsilon", WallParams::DEFAULT_EPSILON)?,
        corridor: if a.has("corridor") { Some(a.num("corridor")?) } else { None },
        ..WallParams::new(a.num("max_thickness")?)
    };
    let view;
    let surface = match p.elements.get(&id) {
        Some(Element::Cloud(c)) => {
            let normal = |i: u64| match &c.sparse {
                Some(n) => n.vectors.get(i as usize).copied().flatten(),
                None => c.data.attributes().normal_at(i),
            };
            SurfaceView::cloud(&c.data, &normal)?
        }
        Some(Element::Mesh(_) | Element::DerivedMesh(_)) => {
            view = p.mesh(id)?;
            SurfaceView::mesh(view.mesh(), &|t| view.synthesized(t) == Some(true))?
        }
        _ => return Err(Error::new("scan.thk.bad_source")),
    };
    let mut recorded = vec![decimal("max_thickness_m", params.max_thickness)?, decimal("epsilon_m", params.epsilon)?];
    if sphere {
        recorded.push(decimal("tolerance_m", params.tolerance)?);
    } else {
        recorded.push(decimal("max_angle_rad", params.max_angle)?);
        if let Some(r) = params.corridor {
            recorded.push(decimal("corridor_m", r)?);
        }
    }
    let mut sources = vec![source(p, "source", id)?];
    if let Some(m) = mask {
        sources.push(selected("selection", a.id("selection")?, m));
    }
    let provenance = ThicknessProvenance {
        definition: if sphere { Definition::Sphere } else { Definition::Ray },
        params: recorded,
        sources,
        alignment: None,
    };
    let mut out = ThicknessFieldBuilder::new(surface.len(), provenance);
    let method = if sphere { sphere_thickness } else { ray_thickness };
    let config = BatchConfig { threads: p.threads, ..BatchConfig::default() };
    method(&surface, &params, mask, &config, &|| p.cancel.is_cancelled(), &mut out)?;
    publish(id, a.inputs(id)?, out)
}

fn material(p: &Project, a: &Args, stream: Option<&mut dyn PointSource>) -> Result<Pending> {
    let (id, faces, alignment) = (a.id("source")?, a.id("opposite_faces")?, a.id("alignment")?);
    let (target, _, mask) = p.chosen(faces, Rows::Faces).ok_or_else(|| Error::new(STALE))?;
    if !matches!(p.elements.get(&target), Some(Element::Cad { .. })) {
        return Err(Error::new("scan.thk.bad_source"));
    }
    let max_thickness = a.num("max_thickness")?;
    let method = if a.has("method") { a.string("method")? } else { "normal" };
    // The deviation of the measured points from the opposite faces is compare.surface_cad's own.
    let mut call = BTreeMap::from([
        ("actual".to_string(), text(&id.to_string())),
        ("nominal".to_string(), text(&target.to_string())),
        ("nominal_selection".to_string(), text(&faces.to_string())),
        ("alignment".to_string(), text(&alignment.to_string())),
        ("method".to_string(), text(method)),
        ("max_distance".to_string(), CValue::Num(max_thickness)),
        ("max_angle".to_string(), CValue::Num(or(a, "max_angle", WallParams::DEFAULT_MAX_ANGLE)?)),
    ]);
    if a.has("selection") {
        call.insert("actual_selection".to_string(), a.get("selection")?.clone());
    }
    let spec = compare::SPECS.iter().find(|s| s.id == "compare.surface_cad").ok_or_else(bad)?;
    let call = CValue::Obj(call);
    let pending = compare::surface_field(p, spec.id, &Args::new(spec, &call)?, stream, true).map_err(|e| {
        if e.code == "scan.cmp.stale_selection" {
            Error::new(STALE)
        } else {
            e
        }
    })?;
    let Some(Element::Field { field, .. }) = pending.outputs.first() else { return Err(bad()) };
    let mut sources = vec![source(p, "source", id)?, source(p, "nominal", target)?];
    sources.push(selected("opposite_faces", faces, mask));
    if a.has("selection") {
        if let Some(m) = p.selection(a, "selection", id, STALE, Rows::Points)? {
            sources.push(selected("selection", a.id("selection")?, m));
        }
    }
    let provenance = ThicknessProvenance {
        definition: Definition::Material,
        params: vec![
            ("deviation_algorithm", field.provenance().algorithm_id.to_string()),
            decimal("max_angle_rad", field.provenance().max_angle_rad)?,
            decimal("max_thickness_m", max_thickness)?,
        ],
        sources,
        alignment: Some((alignment.to_string(), source(p, "alignment", alignment)?.2)),
    };
    let mut out = ThicknessFieldBuilder::new(field.len(), provenance);
    material_thickness(field, max_thickness, &mut out)?;
    let mut inputs = pending.inputs;
    if !inputs.contains(&target) {
        inputs.push(target);
    }
    publish(id, inputs, out)
}

fn region(name: CValue, s: &RegionStats) -> CValue {
    let count = |n: u64| CValue::Num(n as f64);
    obj([
        ("region", name),
        ("below", count(s.below)),
        ("within", count(s.within)),
        ("above", count(s.above)),
        ("no_match", count(s.no_match)),
        ("excluded", count(s.excluded)),
        ("edge_limited", count(s.edge_limited)),
        ("min_with_edges", sect::optional(s.min_with_edges)),
        ("min", sect::optional(s.min)),
        ("max", sect::optional(s.max)),
        ("mean", sect::optional(s.mean)),
    ])
}

fn statistics(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("field")?;
    let Some(Element::Thickness { source, field }) = p.elements.get(&id) else {
        return Err(Error::new("scan.thk.field_not_found"));
    };
    let limits = Limits::new(a.num("min")?, a.num("max")?)?;
    let mut inputs = vec![id];
    // The first row is always the whole field.
    let all = stats(field, &limits, None)?;
    let mut rows = vec![region(CValue::Null, &all)];
    let judged = |s: &RegionStats| (s.below + s.within + s.above, s.no_match);
    let mut counts = vec![judged(&all)];
    for key in if a.has("regions") { a.ids("regions")? } else { Vec::new() } {
        let (target, digest, mask) = p.chosen(key, Rows::Points).ok_or_else(|| Error::new(STALE))?;
        if target != *source || p.elements.get(source).is_none_or(|e| e.digest() != digest) {
            return Err(Error::new(STALE));
        }
        let found = stats(field, &limits, Some(mask))?;
        rows.push(region(text(&key.to_string()), &found));
        counts.push(judged(&found));
        if !inputs.contains(&key) {
            inputs.push(key);
        }
    }
    let value = obj([
        ("field_digest", text(field.digest().as_str())),
        ("limits", sect::numbers(&[limits.min(), limits.max()])),
        ("regions", CValue::Arr(rows.clone())),
    ]);
    let mut report = value.clone();
    if let CValue::Obj(all) = &mut report {
        let told = rows.into_iter().zip(counts).map(|(row, (valid, without))| sect::told_of(row, valid, without));
        all.insert("regions".into(), CValue::Arr(told.collect()));
    }
    Ok(Pending { inputs, outputs: vec![Record::element("thickness_stats", id, value)?], report, effect: None })
}
