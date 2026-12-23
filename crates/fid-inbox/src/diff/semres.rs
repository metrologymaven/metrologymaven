//! Journal order is preserved for semantics. Values pass through the kernel
//! formatter once, from the original ResultRecord bits. All object opening,
//! digest checks, interpretation and classification remain in CORE.AGENT.
use crate::{journal_error, obj, validation};
use fid_agent::handlers::impact_bus_error;
use fid_agent::impact::{compute_impact_at_head, row_of, ImpactError, ImpactProject, ImpactRow, RecordFacts};
use fid_bus::error::BusError;
use fid_canon::CValue as V;
use fid_journal::diff::{diff_rows, BranchDiff, DiffOptions};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};

pub struct Layers {
    pub semantic: BranchDiff,
    pub results: Vec<V>,
}

/// Display policy independent of the stored comparison. The ResultRecord
/// always names SI units and contains the source binary64 value.
pub fn display_spec(unit: &str) -> Result<FormatSpec, BusError> {
    let (formatter, unit) = match unit {
        "si:m" | "m" => (FormatterId::LENGTH_V1, Unit::Mm),
        "si:rad" | "rad" => (FormatterId::ANGLE_V1, Unit::Rad),
        "si:1" | "1" => (FormatterId::SCALAR_V1, Unit::One),
        _ => return Err(validation("UnsupportedResultUnit")),
    };
    Ok(FormatSpec { formatter, unit, precision: Precision::Decimals(5), limits: None })
}

fn value(facts: Option<&RecordFacts>) -> Result<V, BusError> {
    let Some(f) = facts else { return Ok(V::Null) };
    let spec = display_spec(&f.value.unit)?;
    let reported = format(f64::from_bits(f.value.bits), &spec).map_err(|_| validation("ResultFormat"))?;
    Ok(obj([
        ("digest", V::Str(f.digest.to_string())),
        ("outcome", V::Str(f.outcome.as_str().into())),
        ("uec", V::Str(f.uec.as_str().into())),
        ("interpretation", V::Str(f.interpretation.as_str().into())),
        ("value", V::Str(reported.value)),
        ("unit", V::Str(reported.unit.to_string())),
        ("formatter", V::Str(reported.formatter.to_string())),
        ("provenance", V::Str("Computed".into())),
    ]))
}

fn render(r: ImpactRow) -> Result<(bool, String, V), BusError> {
    let decision_change = matches!((&r.old,&r.new),(Some(a),Some(b)) if a.outcome!=b.outcome);
    let fields = obj([
        ("id", V::Str(r.id.clone())),
        ("name", obj([("untrusted", V::Str(r.characteristic))])),
        ("decision_changed", V::Bool(decision_change)),
        ("interpretation_changed", V::Bool(r.interpretation_changed)),
        ("old", value(r.old.as_ref())?),
        ("new", value(r.new.as_ref())?),
        ("status", V::Str("available".into())),
    ]);
    Ok((!decision_change, r.id, fields))
}

pub fn build(project: &ImpactProject<'_>, branch: &str, target: &str) -> Result<Layers, BusError> {
    let options = DiffOptions::default();
    let semantic =
        diff_rows(project.stream, project.rows.iter().cloned().map(Ok), project.branches, branch, target, &options)
            .map_err(|_| journal_error())?;
    let mut rows = Vec::new();
    match compute_impact_at_head(project, branch, &options) {
        Ok(impact) if impact.source_head == semantic.source.head && impact.target_head == semantic.target.head => {
            for r in impact.characteristics {
                rows.push(render(r)?);
            }
        }
        Err(ImpactError::RecordMissing { .. }) => {
            // A missing digest invalidates only its own comparison. Reuse
            // the same per-delta reader as agent.compute_impact.
            for d in semantic.added.iter().chain(&semantic.changed).chain(&semantic.removed) {
                match row_of(project, d) {
                    Ok(Some(r)) => rows.push(render(r)?),
                    Ok(None) => {}
                    Err(ImpactError::RecordMissing { .. }) => rows.push((
                        true,
                        d.id.clone(),
                        obj([("id", V::Str(d.id.clone())), ("status", V::Str("record_missing".into()))]),
                    )),
                    Err(e) => return Err(impact_bus_error(&e)),
                }
            }
        }
        Err(e) => return Err(impact_bus_error(&e)),
        Ok(_) => return Err(journal_error()),
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(Layers { semantic, results: rows.into_iter().map(|(_, _, v)| v).collect() })
}
