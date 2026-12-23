//! `unc.derive_place_model@1`: the Uncertainty Model of a deviation along the surface normal at one place of a scan.
//! Spec node `UNC.XFM.PLACE`.
//!
//! A small shift `s` and turn `r` of the part about a centre change the deviation by `n . s + (q x n) . r`, with the
//! place `q` from that centre. A scan is placed by an alignment and often by a registration before it, each with a
//! centre of its own. What nobody stated is not zero: an alignment without shift and turn is refused, whether there was a
//! registration has to be said, and the answer names every other error that is not in the model.

use crate::pair::{numeric, uncertainty, Answer};
use crate::sum::{self, Named, Part};
use crate::{member, schema, unmet, DEFAULT_SEMVER};
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit_cmd::{num, nums, obj, text};
use fid_kunc::contrib::pair::{reach, turn_is_small, Reach};
use fid_kunc::dist::UnitCode;
use fid_num::red;

/// The command.
pub const DERIVE_PLACE_MODEL: &str = "unc.derive_place_model@1";
/// The input for the noise of the scan, which gets the measured deviation.
pub const NOISE: &str = "noise";
/// The kinds of the inputs for how a scan was placed. Whoever evaluates a model with one is told that it belongs to one
/// scan and one alignment (`fid_unc::inputs::POSE_KINDS`).
pub const POSE_KINDS: [&str; 2] = ["pose_shift", "pose_turn"];
const ALIGNMENT: [[&str; 3]; 2] = [["shift_x", "shift_y", "shift_z"], ["turn_x", "turn_y", "turn_z"]];
const REGISTRATION: [[&str; 3]; 2] = [
    ["registration_shift_x", "registration_shift_y", "registration_shift_z"],
    ["registration_turn_x", "registration_turn_y", "registration_turn_z"],
];
/// A part of a unit vector that is only a rounding.
const NO_PART: f64 = 1e-12;
/// Largest standard uncertainty that is a length, in metres. Beyond is a slip in the unit.
const MOST_METRES: f64 = 0.01;

/// Said always.
pub const POSE: &str = "The shift and the turn and their parts about the three axes are taken as independent at the given centre, and a registration as independent of the alignment. For a best fit that is about the centre of the points that were aligned; for datums it need not be.";
/// Said always.
pub const LOCAL: &str = "The deviation is along the normal at this one place. Errors that neighbouring points of the scan share, the temperature and the curvature of the surface are not in this model.";
/// Said always.
pub const MADE_FOR: &str = "The model is for this scan and this alignment only. After a new scan or a new alignment it is out of date: make a new one.";
/// Said if there was no registration.
pub const NO_REGISTRATION: &str = "Stated: the scan is one view and was not registered with others.";
/// Said without `u_scanner`.
pub const NO_SCANNER: &str = "Not stated and not in the model: the error of the scanner over its volume (u_scanner).";
/// Said without `u_surface`.
pub const NO_SURFACE: &str =
    "Not stated and not in the model: what the surface does to the scan, such as a layer of spray or gloss (u_surface).";

/// What a person can do about a missing noise.
const HOW_NOISE: &str = "noise_not_stated: give u_noise, the standard uncertainty of the deviation at the place from the scan alone, for example --u-noise 0.01mm. The scatter of the points about a flat piece of the scan is one. A datasheet has it as noise or as probing form error; an error limit there is not a standard uncertainty: divide it by 1.73";
/// What a person can do about a missing alignment.
const HOW_ALIGNMENT: &str = "alignment_not_stated: the uncertainty of the alignment is part of every deviation of a scan, and nobody stated it. It is not zero. Give shift and turn, the standard uncertainties about the three axes at centre, for example --shift 0.005mm --shift 0.005mm --shift 0.005mm --turn 0.003deg --turn 0.003deg --turn 0.003deg. No datasheet has them: align the same part some times from the start and take the standard deviations. The residual of a fit is not an uncertainty";
/// What a person can do about a registration that is not stated.
const HOW_REGISTRATION: &str = "registration_not_stated: say registration none if the scan is one view, or stated, with registration_centre, registration_shift and registration_turn, the same three as for the alignment. It is not zero, and the residual of a fit is not an uncertainty";

fn three(params: &CValue, key: &str) -> Result<Option<[f64; 3]>, BusError> {
    let bad = || schema(&format!("{key} must be three numbers"));
    match member(params, &[key]) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Arr(a)) => match a.as_slice() {
            [CValue::Num(x), CValue::Num(y), CValue::Num(z)] if [x, y, z].iter().all(|v| v.is_finite()) => {
                Ok(Some([*x, *y, *z]))
            }
            _ => Err(bad()),
        },
        Some(_) => Err(bad()),
    }
}

fn at_most(key: &str, u: f64) -> Result<f64, BusError> {
    if u > MOST_METRES {
        return Err(schema(&format!("bad_uncertainty: {key} is more than 10 mm; check its unit")));
    }
    Ok(u)
}

/// One step that placed the scan.
struct Step {
    what: &'static str,
    ids: [[&'static str; 3]; 2],
    centre: [f64; 3],
    shift: [f64; 3],
    turn: [f64; 3],
}

impl Step {
    /// The step with the parameters `keys`: centre, shift and turn.
    fn read(
        params: &CValue,
        what: &'static str,
        ids: [[&'static str; 3]; 2],
        keys: [&str; 3],
        how: &str,
    ) -> Result<Step, BusError> {
        let [centre, shift, turn] = keys;
        let (Some(s), Some(t)) = (three(params, shift)?, three(params, turn)?) else { return Err(schema(how)) };
        let centre = three(params, centre)?.ok_or_else(|| schema(&format!("{centre} must be given")))?;
        let all = [s, t].concat();
        if all.iter().any(|u| *u < 0.0) || all.iter().all(|u| *u == 0.0) {
            return Err(schema(&format!(
                "bad_uncertainty: no part of {shift} and {turn} can be negative, and not all of them zero"
            )));
        }
        s.iter().try_for_each(|u| at_most(shift, *u).map(|_| ()))?;
        Ok(Step { what, ids, centre, shift: s, turn: t })
    }

    /// Those stated to be zero.
    fn exact(&self) -> impl Iterator<Item = &'static str> + '_ {
        let all = self.ids.iter().flatten().zip(self.shift.iter().chain(&self.turn));
        all.filter(|(_, u)| **u == 0.0).map(|(id, _)| *id)
    }

    fn to_value(&self) -> CValue {
        obj([("centre", nums(&self.centre)), ("shift", nums(&self.shift)), ("turn", nums(&self.turn))])
    }
}

/// The size of some parts together.
fn together<'a>(parts: impl Iterator<Item = &'a Part>) -> Result<f64, BusError> {
    red::norm2(&parts.map(|p| p.factor * p.u).collect::<Vec<_>>()).map_err(numeric)
}

/// The model for what `params` names, made for a caller of the kind `author`.
pub fn derive_place_model(params: &CValue, author: &str) -> Result<Answer, BusError> {
    let said = |key: &str| match member(params, &[key]) {
        Some(CValue::Str(s)) => Ok(Some(s.clone())),
        None | Some(CValue::Null) => Ok(None),
        Some(_) => Err(schema(&format!("{key} must be a text"))),
    };
    let must = |key: &str| said(key)?.ok_or_else(|| schema(&format!("{key} must be given")));
    let point = |key: &str| three(params, key)?.ok_or_else(|| schema(&format!("{key} must be given")));
    let length = |key: &str| uncertainty(params, key)?.map(|u| at_most(key, u)).transpose();

    let u_noise = length("u_noise")?.ok_or_else(|| schema(HOW_NOISE))?;
    let (scanner, surface) = (length("u_scanner")?, length("u_surface")?);
    let mut steps = vec![Step::read(params, "the alignment", ALIGNMENT, ["centre", "shift", "turn"], HOW_ALIGNMENT)?];
    let keys = ["registration_centre", "registration_shift", "registration_turn"];
    match said("registration")?.as_deref() {
        Some("stated") => {
            steps.push(Step::read(params, "the registration", REGISTRATION, keys, HOW_REGISTRATION)?);
        }
        Some("none") => {
            if keys.iter().any(|k| !matches!(member(params, &[k]), None | Some(CValue::Null))) {
                return Err(schema("registration_unclear: registration is none, and there are values for one"));
            }
        }
        None => return Err(schema(HOW_REGISTRATION)),
        Some(_) => return Err(schema("registration is none or stated")),
    }

    let part = |id, kind, u| Part { id, kind, u, unit: UnitCode::Metre, factor: 1.0 };
    let mut parts = vec![part(NOISE, "length", u_noise)];
    parts.extend(scanner.map(|u| part("scanner", "length", u)));
    parts.extend(surface.map(|u| part("surface", "length", u)));
    let (place, along) = (point("place")?, point("normal")?);
    let mut levers = Vec::new();
    let mut unit_normal = along;
    for step in &steps {
        let Some(Reach { normal, turns, lever }) = reach(place, step.centre, along).map_err(numeric)? else {
            return Err(schema("bad_normal: the normal has the length zero"));
        };
        let ([shifts, turned], [shift, turn]) = (step.ids, POSE_KINDS);
        for (ids, kind, unit, factors, us, least) in [
            (shifts, shift, UnitCode::Metre, normal, step.shift, NO_PART),
            (turned, turn, UnitCode::Radian, turns, step.turn, NO_PART * (1.0 + lever)),
        ] {
            let rows = ids.into_iter().zip(factors).zip(us).filter(|((_, f), u)| f.abs() > least && *u > 0.0);
            parts.extend(rows.map(|((id, factor), u)| Part { id, kind, u, unit, factor }));
        }
        levers.push(lever);
        unit_normal = normal;
    }
    let u_deviation = together(parts.iter())?;
    for (step, lever) in steps.iter().zip(&levers) {
        let turn = red::norm2(&step.turn).map_err(numeric)?;
        if !turn_is_small(*lever, turn, u_deviation) {
            return Err(unmet(&format!(
                "not_linear: with the turns of {} the deviation no longer follows them in a straight line {lever:.3e} m \
                 away from its centre; check their unit, or align the part better",
                step.what
            )));
        }
    }

    let (name, semver) = (must("name")?, said("semver")?.unwrap_or_else(|| DEFAULT_SEMVER.to_owned()));
    let source = obj([
        ("alignment", text(&must("alignment")?)),
        ("command", text(DERIVE_PLACE_MODEL)),
        ("normal", nums(&unit_normal)),
        ("place", nums(&place)),
        ("scan", text(&must("scan")?)),
        ("steps", CValue::Arr(steps.iter().map(Step::to_value).collect())),
        ("u_noise", num(u_noise)),
        ("u_scanner", scanner.map_or(CValue::Null, num)),
        ("u_surface", surface.map_or(CValue::Null, num)),
    ]);
    let named = Named { name: &name, semver: &semver, author, source: &source, operator: "deviation" };
    let model = sum::model(&named, &parts, UnitCode::Metre, 0.0)?;

    let exact: Vec<&str> = steps.iter().flat_map(Step::exact).collect();
    let doubts = if exact.is_empty() {
        Vec::new()
    } else {
        vec![format!("{}: stated to be known exactly, which no measured alignment is.", exact.join(", "))]
    };
    let mut assumptions = vec![MADE_FOR, POSE, LOCAL];
    assumptions.extend(steps.get(1).is_none().then_some(NO_REGISTRATION));
    assumptions.extend(scanner.is_none().then_some(NO_SCANNER));
    assumptions.extend(surface.is_none().then_some(NO_SURFACE));
    let of =
        |ids: [[&'static str; 3]; 2]| together(parts.iter().filter(move |p| ids.iter().flatten().any(|i| *i == p.id)));
    let mut numbers = vec![
        ("lever", levers.first().copied().unwrap_or(0.0)),
        ("u_alignment", of(ALIGNMENT)?),
        ("u_deviation", u_deviation),
        ("u_noise", u_noise),
    ];
    numbers.extend(scanner.map(|u| ("u_scanner", u)));
    numbers.extend(surface.map(|u| ("u_surface", u)));
    if let Some(lever) = levers.get(1) {
        numbers.extend([("registration_lever", *lever), ("u_registration", of(REGISTRATION)?)]);
    }
    let map = parts.iter().map(|p| format!("{}:{}", p.id, if p.id == NOISE { "value" } else { "model" })).collect();
    Ok(Answer { map, model, assumptions, doubts, numbers })
}
