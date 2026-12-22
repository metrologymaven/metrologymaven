//! Typed geometry supplied by the host, keyed by stable element IDs.
//! Formulas are validated, authorised IR objects, never source-code strings.
use super::*;
use fid_construct::{
    auto_face::{AutoFace, FaceId, PairingSummary, Reason, Report},
    auto_pair::PairParams,
    compound::Geometry,
    contract::{ConstructParams, Construction, ElementGeom, ElementId, InputKind},
    deriv_sys::{System, SystemKind},
    elem_set::{Policy, Set},
    formula::{Formula, FormulaIr},
};
use fid_types::CommandId;
#[derive(Default)]
pub struct GeometryInputs {
    pub elements: BTreeMap<ElementId, ElementGeom<'static>>,
    pub formulas: BTreeMap<String, FormulaIr>,
    pub pairing: Option<PairParams>,
}
fn number(p: &V, name: &str, default: f64) -> Result<f64, BusError> {
    match field(p, name) {
        Ok(V::Num(n)) if n.is_finite() => Ok(*n),
        Err(_) => Ok(default),
        _ => Err(bad(name)),
    }
}
// The canonical compound contains the digest of the full point assignment.
// Expose the per-face decision and counts without copying point indices into the reply.
fn face_report(report: &Report) -> Result<V, BusError> {
    let face_id = |id: FaceId| V::Str(format!("{:032x}", u128::from_be_bytes(id)));
    let mut rows = Vec::with_capacity(report.faces.len());
    for &(id, reason) in &report.faces {
        let mut row = BTreeMap::from([("face_id".into(), face_id(id))]);
        let outcome = match reason {
            Reason::NotRecognised => "not_recognised",
            Reason::KindNotRequested => "kind_not_requested",
            Reason::BelowMinArea => "below_min_area",
            Reason::MergedInto(parent) => {
                row.insert("merged_into".into(), face_id(parent));
                "merged_into"
            }
            Reason::Created(index) => {
                let counted = |status: &str, count: u32| {
                    obj([("status", V::Str(status.into())), ("count", V::Num(f64::from(count)))])
                };
                let pairing = match report.pairing_summary(index).ok_or_else(|| bad("missing pairing"))? {
                    PairingSummary::Paired { count } => counted("paired", count),
                    PairingSummary::Unpaired { count } => counted("unpaired", count),
                    PairingSummary::NoActualData => obj([("status", V::Str("no_actual_data".into()))]),
                };
                row.insert("element_index".into(), V::Num(index as f64));
                row.insert("pairing".into(), pairing);
                "created"
            }
        };
        row.insert("outcome".into(), V::Str(outcome.into()));
        rows.push(V::Obj(row));
    }
    Ok(V::Arr(rows))
}
pub(super) fn dispatch(a: &Adapter, _: &dyn StateView, p: &V, _: &HandlerCtx, _: bool) -> Reply {
    let cmd = a.command.as_str();
    let command = CommandId::parse(cmd).map_err(invalid)?;
    let data = &a.inputs.geometry;
    let V::Arr(list) = field(p, "inputs")? else { return Err(bad("inputs")) };
    let mut ids = vec![];
    let mut inputs = vec![];
    for name in list {
        let V::Str(key) = name else { return Err(bad("input id")) };
        let id = ElementId::parse(key).map_err(invalid)?;
        inputs.push(data.elements.get(&id).ok_or_else(|| bad("missing input"))?.clone());
        ids.push(id);
    }
    let run = |algo: &dyn Construction, params: &ConstructParams| {
        let mut log = vec![];
        let evaluation =
            fid_construct_cmd::compound::execute(&command, algo, &inputs, params, false, &mut log).map_err(invalid)?;
        if !evaluation.decl().inputs().iter().map(|i| i.id()).eq(ids.iter().copied()) {
            return Err(bad("input order"));
        }
        let receipt = log.first().ok_or_else(|| bad("missing construction"))?;
        let mut result = parse(&receipt.payload_bytes()).map_err(invalid)?;
        let V::Obj(fields) = &mut result else { return Err(bad("invalid construction receipt")) };
        let mut output = parse(&evaluation.output().canonical_bytes()).map_err(invalid)?;
        if let Some(Geometry::Report(report)) = evaluation.output().as_compound() {
            let V::Obj(body) = &mut output else { return Err(bad("invalid face report")) };
            body.insert("faces".into(), face_report(report)?);
        }
        fields.insert("result".into(), output);
        Ok((
            vec![event(
                "ProjectOperation",
                "construction",
                obj([("command", V::Str(cmd.into())), ("params", p.clone()), ("result", result.clone())]),
            )?],
            result,
        ))
    };
    match cmd {
        "construct.create_system_element@1" => {
            let [id] = ids.as_slice() else { return Err(bad("frame")) };
            if text(p, "frame").is_some_and(|s| s != id.to_text()) {
                return Err(bad("frame"));
            }
            let kind = match text(p, "kind").unwrap_or("csys") {
                "origin" => SystemKind::Origin,
                "axis_x" => SystemKind::AxisX,
                "axis_y" => SystemKind::AxisY,
                "axis_z" => SystemKind::AxisZ,
                "plane_xy" => SystemKind::PlaneXy,
                "plane_yz" => SystemKind::PlaneYz,
                "plane_zx" => SystemKind::PlaneZx,
                "csys" => SystemKind::Csys,
                _ => return Err(bad("kind")),
            };
            run(
                &System::new(*id).map_err(invalid)?,
                &System::params(kind, number(p, "orthonormality", 1e-9)?).map_err(invalid)?,
            )
        }
        "construct.make_set@1" => {
            let policy = match text(p, "kind") {
                None | Some("mixed") => Policy::Mixed,
                Some(name) => match inputs.first().map(ElementGeom::kind) {
                    Some(InputKind::Feature(kind)) if kind.slug() == name => Policy::Homogeneous(kind),
                    _ => return Err(bad("set kind")),
                },
            };
            let set = Set::new(&ids, policy).map_err(invalid)?;
            run(&set, &set.params().map_err(invalid)?)
        }
        "expr.evaluate_formula@1" => {
            let ir =
                data.formulas.get(text(p, "ir").ok_or_else(|| bad("ir"))?).ok_or_else(|| bad("unknown formula"))?;
            if !ir.slots.iter().map(|s| s.input.id()).eq(ids.iter().copied()) {
                return Err(bad("formula inputs"));
            }
            let algo = Formula::new(ir.clone()).map_err(|e| bad(e.code()))?;
            run(&algo, algo.params())
        }
        "construct.auto_from_cad@1" => {
            let [cad, cloud] = ids.as_slice() else { return Err(bad("cad and cloud")) };
            let V::Arr(kinds) = field(p, "kinds")? else { return Err(bad("kinds")) };
            let selected = kinds
                .iter()
                .map(|k| if let V::Str(s) = k { Ok(s.as_str()) } else { Err(bad("kind")) })
                .collect::<Result<Vec<_>, _>>()?;
            let pairing = data.pairing.clone().ok_or_else(|| bad("missing pairing tolerances"))?;
            let algo =
                AutoFace::new(*cad, *cloud, &selected, number(p, "min_area_m2", 0.)?, pairing).map_err(invalid)?;
            run(&algo, algo.params())
        }
        _ => Err(bad("unknown construction")),
    }
}
