//! Frozen values are immutable. Preserve signed zero in all six coefficients,
//! retain the recorded groups and bind the reconstruction to its algorithm,
//! kernel version and table provenance by round-tripping the entire event.
use super::*;
use fid_stats::{
    constants, ControlLimits, LimitValues, LimitsOrInsufficient, Lines, SubgroupExclusion, TableRef,
    DEFAULT_MIN_SUBGROUPS, LIMITS_ALGORITHM_ID,
};

pub(super) fn write(limits: &ControlLimits) -> Result<CValue, DispatchError> {
    let CValue::Obj(mut value) = response(limits) else { return Err(mismatch()) };
    let LimitsOrInsufficient::Values(v) = &limits.values else { return Err(mismatch()) };
    let lines = |l: Lines| CValue::Arr([l.centre, l.lcl, l.ucl].map(|n| text(&format!("{:016x}", n.to_bits()))).into());
    value.insert("values".into(), obj([("location", lines(v.location)), ("dispersion", lines(v.dispersion))]));
    Ok(CValue::Obj(value))
}

fn array<'a>(p: &'a Params, key: &str) -> Result<&'a [CValue], DispatchError> {
    match p.get(key) {
        Some(CValue::Arr(a)) => Ok(a),
        _ => Err(mismatch()),
    }
}

fn lines(a: &[CValue]) -> Result<Lines, DispatchError> {
    let [centre, lcl, ucl] = a else { return Err(mismatch()) };
    let read = |value: &CValue| {
        let CValue::Str(s) = value else { return Err(mismatch()) };
        let v = f64::from_bits(u64::from_str_radix(s, 16).map_err(|_| mismatch())?);
        v.is_finite().then_some(v).ok_or_else(mismatch)
    };
    Ok(Lines { centre: read(centre)?, lcl: read(lcl)?, ucl: read(ucl)? })
}

fn indices(a: &[CValue]) -> Result<Vec<u32>, DispatchError> {
    a.iter()
        .map(|v| match v {
            CValue::Num(n) if (0.0..=f64::from(u32::MAX)).contains(n) && n.fract() == 0. => Ok(*n as u32),
            _ => Err(mismatch()),
        })
        .collect()
}

pub(super) fn read(v: &CValue, request: &ComputeLimits<'_>) -> Result<ControlLimits, DispatchError> {
    let p = fields(v)?;
    let n = request.subgrouping.size()?;
    let table = constants(request.chart.constants_n(n)?)?;
    let used = array(p, "subgroups_used")?;
    let k_used = u32::try_from(used.len()).map_err(|_| mismatch())?;
    if k_used < request.min_subgroups.unwrap_or(DEFAULT_MIN_SUBGROUPS) || (n == 1 && k_used < 2) {
        return Err(mismatch());
    }
    let mut subgroups_used = Vec::with_capacity(used.len());
    for group in used {
        let CValue::Arr(a) = group else { return Err(mismatch()) };
        if a.len() != usize::from(n) {
            return Err(mismatch());
        }
        subgroups_used.push(indices(a)?);
    }
    let mut subgroups_excluded = Vec::new();
    for group in array(p, "subgroups_excluded")? {
        let o = fields(group)?;
        let reason = match string(o, "reason")? {
            "INCOMPLETE_SUBGROUP" => SubgroupExclusion::IncompleteSubgroup,
            "OVERSIZED_SUBGROUP" => SubgroupExclusion::OversizedSubgroup,
            _ => return Err(mismatch()),
        };
        subgroups_excluded.push((indices(array(o, "indices")?)?, reason));
    }
    let v = fields(p.get("values").ok_or_else(mismatch)?)?;
    let values = LimitValues { location: lines(array(v, "location")?)?, dispersion: lines(array(v, "dispersion")?)? };
    let Some(CValue::Str(unit)) = p.get("unit") else { return Err(mismatch()) };
    Ok(ControlLimits {
        characteristic: request.characteristic.into(),
        unit: unit.clone(),
        chart: request.chart,
        n,
        k_used,
        values: LimitsOrInsufficient::Values(values),
        constants: TableRef::from(&table),
        algorithm: LIMITS_ALGORITHM_ID,
        kernel_version: env!("CARGO_PKG_VERSION"),
        dataset_digest: Digest::parse(string(p, "dataset_digest")?).map_err(|_| mismatch())?,
        subgroups_used,
        subgroups_excluded,
    })
}
