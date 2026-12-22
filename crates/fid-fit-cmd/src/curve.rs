//! The minimum zone of a planar profile about a given curve (`KRN.MZ.EXT.CURVE`), the command
//! `fit.mz_curve2d@1`. It is one of [`crate::more`] whose value says more:
//!
//! | member | what |
//! |---|---|
//! | `place` | `shift` (two coordinates in `frame`) and `turn` (radians) that take the given curve to its place; `covered`, the part of its length that is near a point; and `loose`, whether the curve can move along itself, so that the place is one of many (values from before that have no `loose`) |
//! | `params.curve` | `nominal`, the point set whose points in their order are the corners of the curve, with its digest; `closed`; `placement`, `free` or `fixed`; `gate` and `min_covered` |
//!
//! The corners are projected onto the plane of the fit. The feature is the placed curve, corner by corner.

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;
use std::f64::consts::PI;

use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, PointsView};
use fid_fit::ls_lin;
use fid_fit::mz_curve::{fit_mz_curve, with_flag, CurveOptions, Nominal, Placement, DEFAULT_MIN_COVERAGE};
use fid_geo_cmd::given::{points_of, POINT_SET_TYPE};
use fid_geo_cmd::valued;
use fid_project::{TreeError, Uuid};
use fid_types::Digest;

use fid_project::container::ID_PATTERN;

use crate::defs::{angle, coordinates, described, length, object, ratio, saying, strs};
use crate::more::{given, within};
use crate::shape::{digest, exactly, number, text, vector, wrong, Members};
use crate::{internal, num, nums, obj, schema};

/// Largest gate of a call, metres.
const MAX_GATE: f64 = 1e3;
const PLACES: [&str; 2] = ["free", "fixed"];

/// The curve of a call and its options.
#[derive(Debug, Clone)]
pub(crate) struct Profile {
    nominal: Uuid,
    digest: Digest,
    corners: Vec<[f64; 3]>,
    closed: bool,
    options: CurveOptions,
}

/// Where the curve is placed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    shift: [f64; 2],
    turn: f64,
    covered: f64,
    loose: bool,
}

impl Profile {
    pub(crate) fn read(view: &dyn StateView, o: &BTreeMap<String, CValue>, stage: &Uuid) -> Result<Profile, BusError> {
        let Some(CValue::Str(nominal)) = o.get("nominal") else { return Err(schema("nominal must be a UUID")) };
        let nominal = Uuid::parse(nominal).map_err(|_| schema("nominal must be a UUID"))?;
        let Some(CValue::Bool(closed)) = o.get("closed") else { return Err(schema("closed must be true or false")) };
        let placement = match o.get("placement") {
            None | Some(CValue::Null) => Placement::Free,
            Some(CValue::Str(s)) if s == "free" => Placement::Free,
            Some(CValue::Str(s)) if s == "fixed" => Placement::Fixed,
            Some(_) => return Err(schema("placement must be free or fixed")),
        };
        let gate = given(o, "gate")?.ok_or_else(|| schema("gate must be given"))?;
        let min_coverage = given(o, "min_covered")?.unwrap_or(DEFAULT_MIN_COVERAGE);
        let options = CurveOptions { placement, min_coverage, ..CurveOptions::new(gate) };
        let (digest, value) = valued::current_value(view, &nominal, POINT_SET_TYPE, stage)?;
        let corners = points_of(value).map_err(|e| internal(&e.to_string()))?;
        Ok(Profile { nominal, digest, corners, closed: *closed, options })
    }

    /// The result, whether it may be a local optimum only, and the place.
    pub(crate) fn run(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool, Place), FitError> {
        let (p, u, v) = ls_lin::projection_frame(params)?;
        let flat = |c: &[f64; 3]| {
            let w = [c[0] - p[0], c[1] - p[1], c[2] - p[2]];
            [u, v].map(|e| w[0] * e[0] + w[1] * e[1] + w[2] * e[2])
        };
        let nominal = Nominal { corners: self.corners.iter().map(flat).collect(), closed: self.closed };
        let m = fit_mz_curve(pts, params, &nominal, &self.options, seed)?;
        let place = Place { shift: m.shift, turn: m.turn, covered: m.coverage, loose: m.loose };
        let (result, flag) = with_flag(m)?;
        Ok((result, flag, place))
    }

    /// `params.curve`.
    pub(crate) fn value(&self) -> CValue {
        let place = if self.options.placement == Placement::Free { "free" } else { "fixed" };
        let nominal =
            obj([("digest", crate::text(self.digest.as_str())), ("element", crate::text(&self.nominal.to_string()))]);
        obj([
            ("closed", CValue::Bool(self.closed)),
            ("gate", num(self.options.gate)),
            ("min_covered", num(self.options.min_coverage)),
            ("nominal", nominal),
            ("placement", crate::text(place)),
        ])
    }
}

/// The member `place`.
pub(crate) fn member(p: &Place) -> CValue {
    obj([
        ("covered", num(p.covered)),
        ("loose", CValue::Bool(p.loose)),
        ("shift", nums(&p.shift)),
        ("turn", num(p.turn)),
    ])
}

/// Checks `place` of a stored value whose feature is `f`, and `params.curve`.
pub(crate) fn check(f: &FittedFeature, o: &Members, params: &Members) -> Result<(), TreeError> {
    let FittedFeature::Polyline { vertices } = f else { return Err(wrong("the feature is no curve")) };
    let mut keys = vec!["covered", "shift", "turn"];
    let loose = match o.get("place") {
        // Such curves were refused before there was this member.
        Some(CValue::Obj(p)) if !p.contains_key("loose") => false,
        Some(CValue::Obj(p)) => {
            keys.push("loose");
            let Some(CValue::Bool(loose)) = p.get("loose") else { return Err(wrong("loose is not true or false")) };
            *loose
        }
        _ => return Err(wrong("place is not an object")),
    };
    let place = exactly(o.get("place"), "place", &keys)?;
    let (shift, turn) = (vector::<2>(place, "shift")?, number(place, "turn")?);
    let keys = ["closed", "gate", "min_covered", "nominal", "placement"];
    let given = exactly(params.get("curve"), "params.curve", &keys)?;
    let nominal = exactly(given.get("nominal"), "nominal", &["digest", "element"])?;
    digest(nominal, "digest")?;
    Uuid::parse(text(nominal, "element")?).map_err(|_| wrong("the nominal is not a UUID"))?;
    let least = number(given, "min_covered")?;
    if number(given, "gate")? <= 0.0
        || !(0.0..=1.0).contains(&least)
        || !(least..=1.0 + 1e-9).contains(&number(place, "covered")?)
    {
        return Err(wrong("the curve is not covered as asked for"));
    }
    match given.get("closed") {
        Some(CValue::Bool(false)) => {}
        Some(CValue::Bool(true)) if vertices.len() > 3 && vertices.first() == vertices.last() => {}
        _ => return Err(wrong("the curve does not end where it begins")),
    }
    match text(given, "placement")? {
        "free" if (-PI..=PI).contains(&turn) => Ok(()),
        "fixed" if (shift, turn, loose) == ([0.0; 2], 0.0, false) => Ok(()),
        _ => Err(wrong("the curve is not where it was given")),
    }
}

/// The parameters of the command, and whether they are required.
pub(crate) fn params() -> Vec<(&'static str, CValue, bool)> {
    let nominal = obj([
        ("type", crate::text("string")),
        ("pattern", crate::text(ID_PATTERN)),
        ("x-ref", crate::text("element")),
        (
            "description",
            crate::text("The nominal curve: a point set whose points, in their order, are its corners, projected onto the plane. It is straight between them: cut a smooth curve into pieces much closer to it than the tolerance."),
        ),
    ]);
    let CValue::Obj(mut place) = described(
        "string",
        "`free`: the curve is shifted and turned in the plane so that the zone is narrowest. `fixed`: it stays, and the zone about it is measured. `free` if omitted.",
    ) else {
        return Vec::new();
    };
    place.insert("enum".to_string(), strs(&PLACES));
    let gate =
        "A place of the curve within this distance of a point is covered: about the distance of neighbouring points.";
    let least = "Least part of the length of the curve that must be covered, from 0 to 1; 0.5 if omitted. With less the fit is refused.";
    vec![
        ("nominal", nominal, true),
        ("closed", described("boolean", "The last corner is joined with the first, which is not repeated."), true),
        ("placement", CValue::Obj(place), false),
        ("gate", saying(within(length(), 0.0, MAX_GATE), gate), true),
        ("min_covered", saying(within(ratio(), 0.0, 1.0), least), false),
    ]
}

/// The schema of the member `place`.
pub(crate) fn result() -> (&'static str, CValue) {
    let shift = "Shift of the curve in `frame`, after the turn about its origin.";
    let all = vec![
        ("covered", saying(ratio(), "Part of the length of the curve that is within `gate` of a point.")),
        ("loose", described("boolean", "The curve can move along itself, such as a line or a circle: the place is one of many that are as good, so do not use it. `zone_width` can be used as `optimum` and `local_optimum_only` say.")),
        ("shift", coordinates(2.0, length(), shift)),
        ("turn", saying(angle(), "Turn of the curve from u to v.")),
    ];
    ("place", saying(object(&["covered", "shift", "turn"], all), "What takes the given curve to its place."))
}

pub(crate) fn words() -> (&'static str, &'static str) {
    (
        "Minimum zone of a profile in a plane",
        "Projects a point set onto a plane and finds the place of a nominal curve in it at which the narrowest even band about the curve holds the points: `zone_width`. Form alone, without datums; with `placement` fixed the curve stays and the band about it is measured. A curve and points in the ten thousands, or a curve of many alike parts, can take minutes; the call can be cancelled.",
    )
}
