//! The tangential fits, a plane laid on a face and a line laid on a profile (`KRN.ENV.TAN.PLANE`,
//! `.LINE`): commands as those of [`crate::more`], whose values say more about the contact:
//!
//! | member | what |
//! |---|---|
//! | `tangent` | `variant`; `objective`, the largest depth or the sum of the depths in metres or of their squares in square metres; `outward`, the unit normal of the result out of the material; `optimality`; and `sets`, the contact sets whose objectives are equal within `rock_tol`: with more than one of them the plane or the line rocks |
//! | `params.tangent` | `variant`, `outward`, `side_tol`, `rock_tol`, and for the plane `starts` |

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, PointsView, Primitive};
use fid_fit::ls_lin::projection_frame;
use fid_fit::tan_line::{fit_tan_line, TanLineParams};
use fid_fit::tan_plane::{fit_tan_plane, Optimality, TanPlaneParams, DEFAULT_STARTS};
use fid_fit::tan_rock::{MaterialSide, RockReport, TanVariant};
use fid_project::TreeError;

use crate::defs::{described, length, limited, object, ratio, saying, strs, three};
use crate::more::{given, within};
use crate::shape::{exactly, number, text, vector, wrong, Members};
use crate::{num, nums, obj, schema};

/// `side_tol` and `rock_tol` of a call that names none.
pub const DEFAULT_SIDE_TOL: f64 = 1e-12;
pub const DEFAULT_ROCK_TOL: f64 = 1e-9;

/// The options of a tangential fit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tangent {
    primitive: Primitive,
    variant: TanVariant,
    outward: [f64; 3],
    side_tol: f64,
    rock_tol: f64,
}

/// What a tangential fit says beside the result.
pub(crate) struct Touch {
    variant: TanVariant,
    objective: f64,
    outward: [f64; 3],
    optimality: Optimality,
    rock: RockReport,
}

fn slugs() -> Vec<&'static str> {
    TanVariant::ALL.iter().map(|v| v.slug()).collect()
}

impl Tangent {
    pub(crate) fn read(p: Primitive, o: &BTreeMap<String, CValue>) -> Result<Tangent, BusError> {
        let variant = match o.get("variant") {
            Some(CValue::Str(s)) => TanVariant::parse(s),
            _ => None,
        };
        let variant = variant.ok_or_else(|| schema(&format!("variant must be one of {}", slugs().join(", "))))?;
        let outward = crate::vector(o, "outward")?.ok_or_else(|| schema("outward must be given"))?;
        Ok(Tangent {
            primitive: p,
            variant,
            outward,
            side_tol: given(o, "side_tol")?.unwrap_or(DEFAULT_SIDE_TOL),
            rock_tol: given(o, "rock_tol")?.unwrap_or(DEFAULT_ROCK_TOL),
        })
    }

    /// The result, whether it may be a local optimum only, and the rest.
    pub(crate) fn run(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool, Touch), FitError> {
        if self.primitive == Primitive::Plane {
            let side = MaterialSide::outward(self.outward)?;
            let tp = TanPlaneParams::new(Some(self.variant), side, self.side_tol, self.rock_tol);
            let r = fit_tan_plane(pts, params, &tp, seed)?;
            let flag = r.certificate.as_ref().is_some_and(|c| c.flags().local_optimum_only);
            let FittedFeature::Plane { n: outward, .. } = r.feature else {
                return Err(FitError::InvalidParams { field: "feature" });
            };
            let (variant, objective, optimality) = (r.variant, r.objective, r.optimality);
            let touch = Touch { variant, objective, outward, optimality, rock: r.rock.clone() };
            return Ok((r.summary(pts)?, flag, touch));
        }
        let (outward, side_tol, rock_tol) = (self.outward, self.side_tol, self.rock_tol);
        let r = fit_tan_line(pts, params, &TanLineParams { variant: Some(self.variant), outward, side_tol, rock_tol })?;
        let (_, u, v) = projection_frame(params)?;
        let outward = core::array::from_fn(|k| r.outward[0] * u[k] + r.outward[1] * v[k]);
        let (variant, objective, optimality) = (r.variant, r.objective, r.optimality);
        let touch = Touch { variant, objective, outward, optimality, rock: r.rock.clone() };
        Ok((r.summary()?, false, touch))
    }

    /// `params.tangent`.
    pub(crate) fn value(&self) -> CValue {
        let mut v = obj([
            ("outward", nums(&self.outward)),
            ("rock_tol", num(self.rock_tol)),
            ("side_tol", num(self.side_tol)),
            ("variant", crate::text(self.variant.slug())),
        ]);
        if let (CValue::Obj(o), Primitive::Plane) = (&mut v, self.primitive) {
            o.insert("starts".to_string(), CValue::Num(f64::from(DEFAULT_STARTS)));
        }
        v
    }
}

/// The member `tangent` of a value.
pub(crate) fn member(t: &Touch) -> CValue {
    let sets = t.rock.candidates.iter().map(|c| nums(&c.contacts.iter().map(|i| f64::from(*i)).collect::<Vec<_>>()));
    obj([
        ("objective", num(t.objective)),
        ("optimality", crate::text(t.optimality.as_str())),
        ("outward", nums(&t.outward)),
        ("sets", CValue::Arr(sets.collect())),
        ("variant", crate::text(t.variant.slug())),
    ])
}

const OPTIMALITY: [Optimality; 3] = [Optimality::ClosedForm, Optimality::Global, Optimality::StrictLocal];

/// Checks `tangent` and `params.tangent` of a stored value of `n` points by the algorithm with the method
/// segment `method`.
pub(crate) fn check(p: Primitive, method: &str, o: &Members, params: &Members, n: usize) -> Result<(), TreeError> {
    let t = exactly(o.get("tangent"), "tangent", &["objective", "optimality", "outward", "sets", "variant"])?;
    let mut keys = vec!["outward", "rock_tol", "side_tol", "variant"];
    if p == Primitive::Plane {
        keys.push("starts");
    }
    let given = exactly(params.get("tangent"), "params.tangent", &keys)?;
    let variant = TanVariant::parse(text(t, "variant")?).ok_or_else(|| wrong("the variant is unknown"))?;
    if variant.method_segment() != method || text(given, "variant")? != variant.slug() {
        return Err(wrong("the variant is not that of the algorithm"));
    }
    if number(t, "objective")? < 0.0 || number(given, "side_tol")? < 0.0 || number(given, "rock_tol")? < 0.0 {
        return Err(wrong("the objective or a tolerance is negative"));
    }
    let optimality = text(t, "optimality")?;
    if !OPTIMALITY.iter().any(|x| x.as_str() == optimality) {
        return Err(wrong("optimality is not one of a tangential fit"));
    }
    for v in [vector::<3>(t, "outward")?, vector::<3>(given, "outward")?] {
        if v == [0.0; 3] {
            return Err(wrong("outward has no direction"));
        }
    }
    let Some(CValue::Arr(sets)) = t.get("sets") else { return Err(wrong("sets is not a list")) };
    let is_point = |x: &CValue| matches!(x, CValue::Num(x) if *x >= 0.0 && *x < n as f64 && x.fract() == 0.0);
    let is_set = |s: &CValue| matches!(s, CValue::Arr(s) if !s.is_empty() && s.iter().all(is_point));
    if sets.is_empty() || !sets.iter().all(is_set) {
        return Err(wrong("sets does not name points"));
    }
    Ok(())
}

/// Title and description of a command.
pub(crate) fn words(p: Primitive) -> (&'static str, &'static str) {
    if p == Primitive::Plane {
        (
            "Tangential plane",
            "Lays a plane on a point set from its material-free side, as a surface plate on a face, and says whether it rocks.",
        )
    } else {
        (
            "Tangential line in a plane",
            "Projects a point set onto a plane and lays a line on it from its material-free side, as a straight edge on a profile, and says whether it rocks.",
        )
    }
}

/// The parameters of a tangential command, and whether they are required.
pub(crate) fn params() -> Vec<(&'static str, CValue, bool)> {
    let CValue::Obj(mut variant) = described(
        "string",
        "What is smallest: the largest depth of a point below the result (`external_minimax`), the sum of the depths (`constrained_l1`) or of their squares (`constrained_l2`). A standard says which one a datum takes; there is no default.",
    ) else {
        return Vec::new();
    };
    variant.insert("enum".to_string(), strs(&slugs()));
    let outward = "A direction [x, y, z] out of the material, for example the nominal normal of the face. Its length does not count, its sign does.";
    let side = "How far a point may stand out of the result by rounding; 1 pm if omitted.";
    let rock = "Contact sets whose objectives differ by no more than this part count as equal: the result rocks between them. 1e-9 if omitted.";
    vec![
        ("variant", CValue::Obj(variant), true),
        ("outward", three(limited(ratio()), outward), true),
        ("side_tol", saying(within(length(), 0.0, 1.0), side), false),
        ("rock_tol", saying(within(ratio(), 0.0, 1.0), rock), false),
    ]
}

/// The schema of the member `tangent` of the result.
pub(crate) fn result() -> (&'static str, CValue) {
    let set = obj([("type", crate::text("array")), ("items", described("integer", "Number of a point, from 0."))]);
    let sets = obj([("type", crate::text("array")), ("items", set)]);
    let CValue::Obj(mut optimality) = described(
        "string",
        "`global`: no other orientation is better. `closed_form`: the orientation was given. `strict_local`: proven against orientations near it, and every start ended there unless `local_optimum_only`.",
    ) else {
        return ("tangent", CValue::Null);
    };
    optimality.insert("enum".to_string(), strs(&OPTIMALITY.map(Optimality::as_str)));
    let t = object(
        &["objective", "optimality", "outward", "sets", "variant"],
        vec![
            (
                "objective",
                saying(length(), "The largest depth, or the sum of the depths; for `constrained_l2` the sum of their squares, in square metres."),
            ),
            ("optimality", CValue::Obj(optimality)),
            ("outward", three(ratio(), "Unit normal of the result, out of the material.")),
            ("sets", saying(sets, "The contact sets that are equally good, the result's first; with two or more the result rocks.")),
            ("variant", described("string", "The variant.")),
        ],
    );
    ("tangent", saying(t, "How the result rests on the points."))
}
