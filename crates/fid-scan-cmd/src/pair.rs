//! Registering one scan onto another (spec node `SCAN.CLOUD.REG.PAIR`).
use super::*;
use fid_scan_cloud::reg::global::filled;
use fid_scan_cloud::reg::pair::{self, Dof, DofLocks, Metric};
use fid_scan_cloud::{rigid_from_matrix4, Bitmask, ScanInput};

pub const SPEC: Spec = Spec {
    id: "cloud.register_pair",
    title: "Register one scan onto another by best fit",
    fields: &[
        ("moving", "id"),
        ("fixed", "id"),
        ("rotation?", "numbers"),
        ("translation?", "numbers"),
        ("alignment?", "id"),
        ("metric?", "point_to_plane|point_to_point"),
        ("max_corr_distance?", "number"),
        ("max_samples?", "integer"),
        ("overlap_distance?", "number"),
        ("max_iterations?", "integer"),
        ("translation_tol?", "number"),
        ("rotation_tol?", "number"),
        ("dof_locks?", "string"),
        ("accept_not_converged?", "boolean"),
    ],
};

/// The locks of a list such as `tz,rx,ry`.
fn locks(names: &str) -> Result<DofLocks> {
    names.split(',').try_fold(DofLocks::NONE, |locks, name| {
        Dof::ALL
            .into_iter()
            .find(|d| d.name() == name)
            .map(|d| locks.with(d))
            .ok_or_else(|| wrong(format!("--dof-locks: {name} is not one of tx, ty, tz, rx, ry, rz")))
    })
}

pub(super) fn run(p: &Project, a: &Args) -> Result<Pending> {
    let placed = a.has("rotation") || a.has("translation");
    let ids = [a.id("moving")?, a.id("fixed")?];
    if ids[0] == ids[1] {
        return Err(wrong("--moving and --fixed are the same cloud"));
    }
    if placed && a.has("alignment") {
        return Err(wrong("--alignment does not go with --rotation or --translation"));
    }
    let [moving, fixed] = [p.cloud(ids[0])?, p.cloud(ids[1])?];
    let mut inputs = ids.to_vec();
    let mut opts = pair::Params::default();
    if placed {
        // The one that is not given moves nothing.
        let list = |key: &str, none: &[f64]| if a.has(key) { a.numbers(key) } else { Ok(none.to_vec()) };
        let r: [f64; 9] = list("rotation", &[1., 0., 0., 0., 1., 0., 0., 0., 1.])?.try_into().map_err(|_| bad())?;
        let t: [f64; 3] = list("translation", &[0.; 3])?.try_into().map_err(|_| bad())?;
        let row = |k: usize| [r[3 * k], r[3 * k + 1], r[3 * k + 2], t[k]];
        let rows = [row(0), row(1), row(2), [0., 0., 0., 1.]];
        opts.start = Some(rigid_from_matrix4(&rows).map_err(|e| Error::with(e.code(), e.to_string()))?);
    } else if a.has("alignment") {
        let key = a.id("alignment")?;
        let Some(Element::Alignment { from, to, pose }) = p.elements.get(&key) else { return Err(bad()) };
        if (*from, *to) != (moving.data.frame(), fixed.data.frame()) {
            return Err(Error::new("geo.frame.mismatch"));
        }
        inputs.push(key);
        opts.start = Some(*pose);
    }
    if a.string("metric") == Ok("point_to_point") {
        opts.metric = Metric::PointToPoint;
    }
    if a.has("dof_locks") {
        opts.locks = locks(a.string("dof_locks")?)?;
    }
    opts.max_corr_distance = a.num("max_corr_distance").ok();
    opts.overlap_distance = a.num("overlap_distance").ok();
    opts.max_samples = a.int("max_samples").unwrap_or(opts.max_samples);
    opts.stop.max_iterations = a.int("max_iterations").unwrap_or(opts.stop.max_iterations);
    opts.stop.translation_tol = a.num("translation_tol").unwrap_or(opts.stop.translation_tol);
    opts.stop.rotation_tol = a.num("rotation_tol").unwrap_or(opts.stop.rotation_tol);
    opts.accept_not_converged = a.flag("accept_not_converged");

    // Partial normals: a dense copy and the mask of the valid ones.
    let dense = |c: &Cloud| -> Result<Option<(PointCloud, Bitmask)>> {
        let Some(n) = &c.sparse else { return Ok(None) };
        Ok(Some((filled(&c.data, n).map_err(|_| bad())?, n.valid.clone())))
    };
    let (moving_dense, fixed_dense) = (dense(moving)?, dense(fixed)?);
    let all = |c: &Cloud| Bitmask::filled(c.data.len(), true).map_err(|e| Error::new(e.code()));
    let masks = [all(moving)?, all(fixed)?];
    let m = match &moving_dense {
        Some((cloud, valid)) => ScanInput { cloud, valid },
        None => ScanInput { cloud: &moving.data, valid: &masks[0] },
    };
    let f = match &fixed_dense {
        Some((cloud, valid)) => ScanInput { cloud, valid },
        None => ScanInput { cloud: &fixed.data, valid: &masks[1] },
    };
    let out = pair::register_pair(&m, &f, Some([&moving.data, &fixed.data]), &opts, &|| p.cancel.is_cancelled())
        .map_err(|e| Error::with(e.code(), e.to_string()))?;
    let registration = fid_canon::parse_with_limits(out.report.canonical_json(), 64 << 20, 16).map_err(|_| bad())?;
    let report = obj([
        ("condition_number", out.condition_number.map_or(CValue::Null, CValue::Num)),
        ("group_id", text(&out.report.group_id_string())),
        ("max_corr_distance", CValue::Num(out.max_corr_distance)),
        ("leverage", out.leverage.map_or(CValue::Null, CValue::Num)),
        ("overlap_distance", CValue::Num(out.overlap_distance)),
        ("pose_uncertainty_at_least", out.pose_uncertainty_at_least.map_or(CValue::Null, CValue::Num)),
        ("fit", cloud::fit(&out.report)),
        ("registration", registration),
        ("weakness", out.weakness.as_deref().map_or(CValue::Null, text)),
        ("first_run_warnings", CValue::Arr(out.first_run_warnings.iter().map(|w| text(w)).collect())),
        ("warnings", CValue::Arr(out.warnings.iter().map(|w| text(w)).collect())),
    ]);
    let fit = PairFit {
        warnings: out.warnings.into_iter().map(str::to_owned).collect(),
        condition_number: out.condition_number,
        pose_uncertainty_at_least: out.pose_uncertainty_at_least,
        weakness: out.weakness,
    };
    let outputs = match out.versions {
        Some([m, f]) => {
            vec![cloud::registered(moving, m, Some(fit.clone()))?, cloud::registered(fixed, f, Some(fit))?]
        }
        None => Vec::new(),
    };
    Ok(Pending { inputs, outputs, report, effect: None })
}
