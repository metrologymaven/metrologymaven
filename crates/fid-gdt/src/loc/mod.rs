//! Checks in a datum reference frame (`GDT.LOC`): parallelism, perpendicularity and angularity
//! (`GDT.LOC.ORIENT.CMDS`) and the position of one feature (`GDT.LOC.POS.CMD`), each W2 with a dry
//! run as `check.eval_parallelism@1`, `check.eval_perpendicularity@1`, `check.eval_angularity@1`
//! and `check.eval_position@1`.
//!
//! One evaluation, in this order:
//!
//! 1. The tolerance frame of the characteristic is read ([`crate::requirement`]). What it asks for
//!    and nobody evaluates is refused by name.
//! 2. The governing spec and the operator chain of the characteristic at its material condition.
//! 3. The datum reference frame, built from the datums that the tolerance frame names, in their
//!    order, by [`crate::drf::build`].
//! 4. The toleranced element: the points of a surface, or the axis when the chain has a reduction.
//!    A surface needs three places that are not on one line, and an axis six that are not in one
//!    plane ([`crate::evidence`]).
//! 5. The zone at its nominal place. The direction of an orientation zone is at the basic angle to
//!    the primary datum; its heading about that datum is the one the caller gives. A position zone
//!    stands at the true position that the caller gives in the coordinates of the frame. An axis is
//!    judged between the ends of the feature when the caller gives them, and otherwise between the
//!    outermost measured points, which `check.decide_result@1` never takes for a pass.
//! 6. The value by `fid_gps::loc`, with the moves the datums leave free.
//! 7. At a material condition, the bonus from the size of the feature, apart from the stated
//!    tolerance.
//!
//! **Bonus.** The size is measured from the axis the position is taken of: the circle about it that
//! touches the nearest point of the surface, or the furthest, whichever of the two gives the
//! smaller bonus. An envelope that is free to move off that axis never departs less from the
//! material limit, so the bonus here is never too large.
//!
//! GDT never decides conformance: the record holds the value, and stated and bonus tolerance stand
//! apart in the payload.

pub mod command;
pub mod event;

pub use command::{command_defs, invoke_mcp};
pub use event::{replay, Replayed};

use crate::chars::dprof::{Branch, CharId};
use crate::chars::interp::{PROVISIONAL_LABEL_TEXT, SIGNED_OFF_LINE};
use crate::chars::model::{Characteristic, CharacteristicKind, QifKind};
use crate::chars::record::{
    AlgorithmRef, EvaluationBasis, InputDigests, KernelVersion, Measurand, Quantity, RecordError, ResultRecord,
    ResultRecordBuilder, ResultStore, RunId, Uncertainty,
};
use crate::chars::spec::SpecError;
use crate::decide::{readable, DecideError};
use crate::dim::linear::{echo, hex, is_id, obj, LinearStore};
use crate::dmt_flow::status::Purpose;
use crate::drf::build::{axes_said, build_for, rounded, vector_said, BuildError, BuildInputs, BuildRequest, DrfStore};
use crate::evidence::{enough, Spread, TooFew, SAME_PLACE};
use crate::requirement::{located, material_sizes, Located, Zone};
use crate::resolve::{resolve_chain, CharacteristicRef, CommandError, CHAR_SCHEMA};
use fid_canon::CValue;
use fid_gps::dmt::{DmtRow, OperatorChain, OperatorKind, Param};
use fid_gps::drf::build::{Dof, DofSet};
use fid_gps::drf::check::{datum_mobility, CheckError, Envelope, Frame};
use fid_gps::drf::plane_sim::equal_planes;
use fid_gps::loc::derive::axis::AXIS_REDUCTION_ALG;
use fid_gps::loc::derive::{
    Axis, DerivationReason, DeriveError, DeriveFlag, DeriveRegistry, DeriveRequest, DerivedElement,
    FeatureKind as Shape,
};
use fid_gps::loc::orient::{orientation_value, FreeRotationPolicy, OrientZoneKind, Toleranced};
use fid_gps::loc::payload::{direction_deviation, DrfView, LocElement, LocError, LocPayload, V3};
use fid_gps::loc::pose::{ExactPose, PoseError};
use fid_gps::loc::position::{ends, position_rfs, PosError, PosZone, TruePosition};
use fid_gps::resolve::Resolution;
use fid_gps::zone::matl::{bonus, ActualSize, BonusRecord, FeatureKind, MaterialCondition, MatlError};
use fid_io_reg::Principal;
use fid_kunc::Uec0Reason;
use fid_num::f::{cos, sin, sqrt};
use fid_types::Digest;
use std::fmt;

/// Registry command ID of the parallelism check.
pub const EVAL_PARALLELISM_COMMAND: &str = "check.eval_parallelism@1";
/// Registry command ID of the perpendicularity check.
pub const EVAL_PERPENDICULARITY_COMMAND: &str = "check.eval_perpendicularity@1";
/// Registry command ID of the angularity check.
pub const EVAL_ANGULARITY_COMMAND: &str = "check.eval_angularity@1";
/// Registry command ID of the position check.
pub const EVAL_POSITION_COMMAND: &str = "check.eval_position@1";
/// Schema of the command result JSON object.
pub const RESULT_SCHEMA: &str = "fid.check-loc-result/1";
/// Unit of every value here.
pub const UNIT: &str = "si:m";
/// The evaluation step of an orientation chain. Its parameter `free_rotation` is `optimize` or
/// `unsupported`, which is also what an absent one means.
pub const ORIENT_ALG: &str = "gdt.loc.orient@1.0.0";
/// The evaluation step of a position chain.
pub const POSITION_ALG: &str = "gdt.loc.position@1.0.0";
/// How far a stated direction may be from the basic angle: it says which way, not how much.
pub const LEAN_TOL_RAD: f64 = std::f64::consts::PI / 180.0;

/// The checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    Parallelism,
    Perpendicularity,
    Angularity,
    Position,
}

impl Check {
    pub(crate) const ALL: [Check; 4] =
        [Check::Parallelism, Check::Perpendicularity, Check::Angularity, Check::Position];

    pub(crate) const fn command(self) -> &'static str {
        match self {
            Check::Parallelism => EVAL_PARALLELISM_COMMAND,
            Check::Perpendicularity => EVAL_PERPENDICULARITY_COMMAND,
            Check::Angularity => EVAL_ANGULARITY_COMMAND,
            Check::Position => EVAL_POSITION_COMMAND,
        }
    }

    /// The name of the characteristic in the rows.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Check::Parallelism => "parallelism",
            Check::Perpendicularity => "perpendicularity",
            Check::Angularity => "angularity",
            Check::Position => "position",
        }
    }

    const fn kind(self) -> QifKind {
        match self {
            Check::Parallelism => QifKind::Parallelism,
            Check::Perpendicularity => QifKind::Perpendicularity,
            Check::Angularity => QifKind::Angularity,
            Check::Position => QifKind::Position,
        }
    }

    const fn evaluation(self) -> &'static str {
        match self {
            Check::Position => POSITION_ALG,
            _ => ORIENT_ALG,
        }
    }
}

/// Errors of the checks here. [`EvalError::code`] is stable.
#[derive(Debug, Clone, PartialEq)]
pub enum EvalError {
    /// `bad_params{reason}`.
    BadParams {
        /// What is wrong.
        reason: &'static str,
    },
    /// `unsupported_requirement{what}`: the characteristic asks for something nobody evaluates.
    Unsupported {
        /// The member of the tolerance frame or of the definition.
        what: String,
    },
    /// `zone_shape_mismatch{..}`: the zone is not one for the element that the chain evaluates.
    ZoneShape {
        /// What to do.
        hint: &'static str,
    },
    /// `unsupported_step{alg}`: a step or a parameter of the chain that is not carried out.
    UnsupportedStep {
        /// The step.
        alg: String,
    },
    /// `point_set_missing{..}`.
    PointSetMissing {
        /// Its name.
        point_set: String,
    },
    /// The points fit the feature whatever the part is like.
    TooFew(TooFew),
    /// `ends_leave_out_points{..}`: measured points are beyond the ends given.
    EndsLeaveOutPoints {
        /// Where the measured points begin and end, in millimetres along the direction of the zone.
        measured_mm: [f64; 2],
    },
    /// The governing spec or the resolver.
    Chain(CommandError),
    /// `chain_not_resolved{outcome}`.
    ChainNotResolved {
        /// The outcome.
        outcome: &'static str,
    },
    /// The datum reference frame.
    Frame(BuildError),
    /// The axis.
    Derive(DeriveError),
    /// The zone.
    Pose(PoseError),
    /// The position.
    Position(PosError),
    /// The payload.
    Loc(LocError),
    /// The frame fields.
    Mobility(CheckError),
    /// The limits of size.
    Size(DecideError),
    /// The bonus.
    Bonus(MatlError),
    /// The record.
    Record(RecordError),
}

impl EvalError {
    /// The stable code.
    pub fn code(&self) -> &'static str {
        match self {
            EvalError::BadParams { .. } => "bad_params",
            EvalError::Unsupported { .. } => "unsupported_requirement",
            EvalError::ZoneShape { .. } => "zone_shape_mismatch",
            EvalError::UnsupportedStep { .. } => "unsupported_step",
            EvalError::PointSetMissing { .. } => "point_set_missing",
            EvalError::TooFew(e) => e.code,
            EvalError::EndsLeaveOutPoints { .. } => "ends_leave_out_points",
            EvalError::Chain(e) => e.code(),
            EvalError::ChainNotResolved { .. } => "chain_not_resolved",
            EvalError::Frame(e) => e.code(),
            EvalError::Derive(e) => e.code(),
            EvalError::Pose(e) => e.code(),
            EvalError::Position(e) => e.code(),
            EvalError::Loc(e) => e.code(),
            EvalError::Mobility(e) => e.code(),
            EvalError::Size(e) => e.code(),
            EvalError::Bonus(e) => e.code(),
            EvalError::Record(e) => e.code(),
        }
    }
}

/// What to do when no axis was found along the nominal direction.
const ACROSS: &str = ": no cylinder along the nominal direction of the feature was found in the points; with few \
                      points a cylinder across the feature can fit them as well. Measure more points, all around the \
                      feature and at three or more heights, and check that the points are aligned to the part";

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = self.code();
        match self {
            EvalError::BadParams { reason } => write!(f, "{c}{{{reason}}}"),
            EvalError::Unsupported { what } => write!(f, "{c}{{{what}}}"),
            EvalError::ZoneShape { hint } => write!(f, "{c}{{{hint}}}"),
            EvalError::UnsupportedStep { alg } => write!(f, "{c}{{{alg}}}"),
            EvalError::PointSetMissing { point_set } => write!(f, "{c}{{{point_set}}}"),
            EvalError::ChainNotResolved { outcome } => write!(f, "{c}{{{outcome}}}"),
            EvalError::TooFew(e) => e.fmt(f),
            EvalError::EndsLeaveOutPoints { measured_mm: [from, to] } => {
                write!(
                    f,
                    "{c}{{the measured points reach from {from:.4} to {to:.4} mm along the direction of the zone}}"
                )
            }
            EvalError::Chain(e) => e.fmt(f),
            EvalError::Frame(e) => e.fmt(f),
            EvalError::Derive(e) => {
                e.fmt(f)?;
                // The nominal direction is always given here, so this is also an axis that lies across it.
                if let DeriveError::DerivationFailed { reason: DerivationReason::FitFailed } = e {
                    f.write_str(ACROSS)?;
                }
                Ok(())
            }
            EvalError::Pose(e) => e.fmt(f),
            EvalError::Position(e) => e.fmt(f),
            EvalError::Loc(e) => e.fmt(f),
            EvalError::Mobility(e) => e.fmt(f),
            EvalError::Size(e) => e.fmt(f),
            EvalError::Bonus(e) => e.fmt(f),
            EvalError::Record(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for EvalError {}

macro_rules! from {
    ($($variant:ident($error:ty)),* $(,)?) => {$(
        impl From<$error> for EvalError {
            fn from(e: $error) -> Self {
                EvalError::$variant(e)
            }
        }
    )*};
}
from!(
    TooFew(TooFew),
    Chain(CommandError),
    Frame(BuildError),
    Derive(DeriveError),
    Pose(PoseError),
    Position(PosError),
    Loc(LocError),
    Mobility(CheckError),
    Size(DecideError),
    Bonus(MatlError),
    Record(RecordError),
);

fn bad(reason: &'static str) -> EvalError {
    EvalError::BadParams { reason }
}

/// What an evaluation reads.
#[derive(Clone, Copy)]
pub struct EvalInputs<'a> {
    /// The rules, the declared datums and the measured points of their features.
    pub frame: BuildInputs<'a>,
    /// The characteristic that is evaluated.
    pub characteristic: &'a Characteristic,
    /// The characteristic that limits the size of the feature, for a material condition.
    pub size: Option<&'a Characteristic>,
    /// The measured points of the toleranced feature.
    pub store: &'a LinearStore,
}

/// Parameters of one check.
#[derive(Debug, Clone, PartialEq)]
pub struct LocRequest<'a> {
    /// The inspection run.
    pub run: &'a str,
    /// The characteristic.
    pub char: &'a str,
    /// The point set of the toleranced feature.
    pub points: &'a str,
    /// The true position in the coordinates of the frame, in millimetres (position only).
    pub true_position_mm: Option<V3>,
    /// The nominal direction in the coordinates of the frame: the normal of a surface or the
    /// direction of an axis. It need not have length 1.
    pub direction: Option<V3>,
    /// The basic angle in degrees (angularity only).
    pub basic_angle_deg: Option<f64>,
    /// Where the feature begins and ends, in millimetres along the direction of the zone from the
    /// origin of the frame (an axis only).
    pub ends_mm: Option<[f64; 2]>,
    /// Whether the material is outside or inside the feature (material condition only).
    pub side: Option<FeatureKind>,
    /// A variant of the row in place of its default.
    pub variant: Option<&'a str>,
}

/// What was computed.
#[derive(Debug, Clone, PartialEq)]
pub struct Computed {
    /// The payload of the record (`GDT.LOC.LRES`).
    pub payload: LocPayload,
    /// The frame, and the pose used in it.
    pub frame: Frame,
    /// Where the zone stood: a point (position only) and its direction, in the coordinates of the
    /// frame, and whether it was moved there over what the datums leave free.
    pub zone: (Option<V3>, V3, bool),
    /// The bonus with its working.
    pub bonus: Option<BonusRecord>,
    /// Caveats.
    pub flags: Vec<&'static str>,
    /// Several planes fit the points of the only datum equally well: the least and the greatest value in metres
    /// over them. The value of the payload is that of one of them.
    pub other_datums: Option<[f64; 2]>,
    /// The middle of the axis in the coordinates of the frame, across from the true position (position only).
    pub axis_at: Option<V3>,
    /// Which sign of the true position to look at again ([`sign_hint`]).
    pub sign_hint: Option<String>,
}

/// Values that are no further apart (m) are not worth a word.
const ONE_DATUM: f64 = 1e-7;

/// The least and the greatest `value` over the planes that fit the points of the only datum as well as the plane that
/// the frame has ([`equal_planes`]): `value` of the way that the plane found turns into another. Nothing if they are
/// the same to [`ONE_DATUM`], or if the frame does not stand on one plane.
fn over_equal_datums(
    inp: &EvalInputs<'_>,
    asked: &Located,
    built: &Built,
    flags: &mut Vec<&'static str>,
    found: f64,
    value: impl Fn(&dyn Fn(V3) -> V3) -> Result<f64, EvalError>,
) -> Result<Option<[f64; 2]>, EvalError> {
    let ([label], true) = (asked.datums.as_slice(), built.planar) else { return Ok(None) };
    let datum = inp.frame.datums.datum(Principal::Human, label);
    let xyz = datum.and_then(|d| inp.frame.points.coordinates(d.feature_ref().as_str()));
    let Some(xyz) = xyz else { return Ok(None) };
    let drf = &built.view;
    let planes = equal_planes(xyz, drf.direction_out([0.0, 0.0, 1.0]));
    let Some(planes) = planes else {
        flags.push("other_datum_planes_not_searched");
        return Ok(None);
    };
    let mut range = [found, found];
    for n in planes {
        // Turns `n` into the axis z of the frame.
        let n = drf.direction(n);
        let turn = move |v: V3| {
            let w = [n[1], -n[0], 0.0];
            let a = cross(w, v);
            let b = cross(w, a);
            [0, 1, 2].map(|i| (v[i] + a[i]) + b[i] / (1.0 + n[2]))
        };
        let x = value(&turn)?;
        range = [if x < range[0] { x } else { range[0] }, if x > range[1] { x } else { range[1] }];
    }
    Ok((range[1] - range[0] > ONE_DATUM).then_some(range))
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A validated evaluation ready to commit. Its fields are private, so the event and the record
/// always say the same.
#[derive(Debug, Clone)]
pub struct Evaluated {
    pub(crate) principal: Principal,
    run: RunId,
    char: CharId,
    check: Check,
    points: String,
    computed: Computed,
    payload: CValue,
    dry_run: bool,
    trial: ResultRecord,
    chain_variant: String,
    builder: ResultRecordBuilder<crate::chars::interp::Interpreted>,
    /// The parameters as the event keeps them.
    request: CValue,
}

fn canonical(v: &CValue) -> Result<Vec<u8>, EvalError> {
    fid_canon::to_canonical_bytes(v).map_err(|_| bad("canonical_encode_failed"))
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

impl Evaluated {
    /// What was computed.
    pub fn computed(&self) -> &Computed {
        &self.computed
    }

    /// Finishes the `ResultRecord` naming `journal_entry`.
    pub fn record(&self, journal_entry: Digest) -> Result<ResultRecord, EvalError> {
        if self.dry_run {
            return Err(bad("cannot commit dry_run"));
        }
        Ok(self.builder.clone().journal_entry(journal_entry).finish()?)
    }

    /// The fields the result and the journal event share.
    fn shared(&self) -> Vec<(&'static str, CValue)> {
        let digest = |d: Option<Digest>| d.map_or(CValue::Null, |d| text(d.as_str()));
        let r = &self.trial;
        let (point, direction, moved) = &self.computed.zone;
        let place = |v: V3| CValue::Arr(v.map(|x| CValue::Str(hex(x + 0.0))).to_vec());
        let mut fields = vec![
            ("branch", text(Branch::for_principal(self.principal).as_str())),
            (
                "chain",
                obj([
                    ("chain_digest", digest(r.operator_chain_digest())),
                    ("dmt_digest", digest(r.dmt_digest())),
                    ("row", r.dmt_row().map_or(CValue::Null, |k| text(k.as_str()))),
                    ("variant", text(&self.chain_variant)),
                ]),
            ),
            ("char", text(self.char.as_str())),
            ("command", text(self.check.command())),
            ("evaluation_basis", text(r.evaluation_basis().wire())),
            ("flags", CValue::Arr(self.computed.flags.iter().map(|f| text(f)).collect())),
            ("input_digests", CValue::Arr(r.input_digests().iter().map(|d| text(d.as_str())).collect())),
            ("interpretation", text(r.interpretation().as_str())),
            ("loc", self.payload.clone()),
            ("points", text(&self.points)),
            ("run", text(self.run.as_str())),
            ("unit", text(UNIT)),
            ("value_si", CValue::Str(hex(self.computed.payload.value_si))),
            (
                "zone",
                obj([
                    ("direction", place(*direction)),
                    ("moved", CValue::Bool(*moved)),
                    ("point", point.map_or(CValue::Null, place)),
                ]),
            ),
        ];
        fields.extend(self.computed.frame.members());
        fields
    }

    /// Canonical JSON result payload (`fid.check-loc-result/1`).
    pub fn to_value(&self) -> CValue {
        let label =
            if crate::requires_provisional_label(&self.trial) { PROVISIONAL_LABEL_TEXT } else { SIGNED_OFF_LINE };
        let p = &self.computed.payload;
        let readable_mm = |v: f64| readable(v, UNIT);
        let mut fields = self.shared();
        fields.extend([
            ("dry_run", CValue::Bool(self.dry_run)),
            ("label", text(label)),
            ("schema", text(RESULT_SCHEMA)),
            ("tolerance", readable_mm(p.stated + p.bonus.unwrap_or(0.0))),
        ]);
        fields.extend(p.bonus.map(|b| ("bonus", readable_mm(b))));
        let mm = |v: V3| obj([("mm", CValue::Arr(v.map(|x| CValue::Num(x * 1e3 + 0.0)).to_vec()))]);
        if let Frame::Drf(m) = &self.computed.frame {
            let drf = &m.transform_used;
            fields.push(("frame_axes", CValue::Str(axes_said(drf.axes(), drf.origin(), drf.free()))));
        }
        fields.extend(self.computed.axis_at.map(|v| ("axis_at", mm(v))));
        fields.extend(self.computed.sign_hint.as_deref().map(|h| ("sign_hint", text(h))));
        if let Some(d) = p.dev_drf {
            fields.push(("deviation", mm(d)));
        }
        CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }
}

/// What is said if the true position has the sign of a coordinate the other way round than the frame: the value
/// `found` is over the tolerance, and with other signs of the coordinates it would be a tenth of it or less. This
/// changes nothing. `value` gives the value at a true position in millimetres.
fn sign_hint(at_mm: V3, found: f64, limit: f64, axes: [V3; 3], value: impl Fn(V3) -> Option<f64>) -> Option<String> {
    if found <= limit {
        return None;
    }
    let mut best: Option<(f64, [bool; 3])> = None;
    // Those that turn one sign come first, and one that turns more has to be better by more than rounding, which a
    // coordinate along the axis never is.
    for turned in [0b001u8, 0b010, 0b100, 0b011, 0b101, 0b110, 0b111] {
        let turned = [0, 1, 2].map(|i| turned & (1 << i) != 0);
        if (0..3).any(|i| turned[i] && at_mm[i] == 0.0) {
            continue;
        }
        let Some(v) = value([0, 1, 2].map(|i| if turned[i] { -at_mm[i] } else { at_mm[i] })) else { continue };
        if v <= 0.1 * found && best.is_none_or(|(b, _)| v < b - ONE_DATUM) {
            best = Some((v, turned));
        }
    }
    let (v, turned) = best?;
    let of = |i: usize| ["x", "y", "z"][i];
    let which: Vec<usize> = (0..3).filter(|i| turned[*i]).collect();
    let instead: Vec<String> = which.iter().map(|&i| format!("{} = {} mm", of(i), rounded(-at_mm[i]))).collect();
    let points: Vec<String> = which
        .iter()
        .map(|&i| format!("the axis {} of the frame points along {}", of(i), vector_said(axes[i])))
        .collect();
    Some(format!(
        "With {} the value would be {} mm: in the coordinates of the project {}. Nothing was changed. Compare the signs \
         of the true position with the drawing, and the directions that the datums were defined with.",
        instead.join(" and "),
        rounded(v * 1e3),
        points.join(" and ")
    ))
}

/// `1/|v| v`.
fn unit(v: V3) -> Result<V3, EvalError> {
    let n = sqrt((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).map_err(|_| bad("direction"))?;
    if !n.is_finite() || n <= 0.0 {
        return Err(bad("direction"));
    }
    Ok(v.map(|x| x / n))
}

/// The unit direction at `angle` to the axis `z` of the frame that leans the way `stated` does.
/// Exactly along `z` at 0 and exactly across it at a right angle.
fn at_angle(angle: f64, stated: Option<V3>, turns: bool) -> Result<V3, EvalError> {
    let (sine, cosine) = if angle == 0.0 {
        (0.0, 1.0)
    } else if (angle - std::f64::consts::FRAC_PI_2).abs() < 1e-15 {
        (1.0, 0.0)
    } else {
        let failed = |_| bad("basic_angle");
        (sin(angle).map_err(failed)?, cos(angle).map_err(failed)?)
    };
    let stated = match stated {
        Some(d) => unit(d)?,
        // Nothing to say: along the axis there is one direction, and a zone that is free to turn
        // about it finds its own.
        None if sine == 0.0 => return Ok([0.0, 0.0, 1.0]),
        None if turns => [sine, 0.0, cosine],
        None => return Err(bad("direction is needed: which way does the feature face?")),
    };
    let up = if stated[2] < 0.0 { -cosine } else { cosine };
    let want = if sine == 0.0 {
        [0.0, 0.0, up]
    } else {
        let across = [stated[0], stated[1], 0.0];
        let across = if across == [0.0; 3] { [1.0, 0.0, 0.0] } else { unit(across)? };
        [across[0] * sine, across[1] * sine, up]
    };
    if direction_deviation(want, stated)? > LEAN_TOL_RAD {
        return Err(bad("direction is not at the basic angle to the primary datum"));
    }
    Ok(want)
}

/// `axis` between the planes across `direction` at the two places `ends`, in millimetres. It never
/// gets shorter: ends that leave out a measured point are not those of the feature, but for as much
/// as a machine scatters.
fn between(axis: &Axis, ends: [f64; 2], direction: V3, drf: &DrfView) -> Result<Axis, EvalError> {
    let dot = |a: V3, b: V3| (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
    let (p, d) = (axis.point(), axis.direction());
    let along = dot(drf.direction(d), direction);
    if along.abs() < 0.5 {
        return Err(bad("the axis is more than 60 degrees off the direction that ends is given along"));
    }
    let middle = dot(drf.point(p), direction);
    let half = 0.5 * axis.extent();
    let [a, b] = ends.map(|e| (e * 1e-3 - middle) / along);
    let (from, to) = if a <= b { (a, b) } else { (b, a) };
    if !(from.is_finite() && to.is_finite()) || from > -half + SAME_PLACE || to < half - SAME_PLACE {
        let [a, b] = [-half, half].map(|t| (middle + t * along) * 1e3);
        return Err(EvalError::EndsLeaveOutPoints { measured_mm: if a <= b { [a, b] } else { [b, a] } });
    }
    let from = if from < -half { from } else { -half };
    let to = if to > half { to } else { half };
    let shift = 0.5 * (from + to);
    Axis::new([0, 1, 2].map(|k| p[k] + shift * d[k]), d, to - from).map_err(|_| bad("ends"))
}

/// What the chain asks for.
struct Steps {
    /// The element is the axis of a cylinder.
    axis: bool,
    free_rotation: FreeRotationPolicy,
}

/// Reads the chain. Every step and parameter in it is carried out or refused.
fn steps(check: Check, chain: &OperatorChain) -> Result<Steps, EvalError> {
    let unsupported = |alg: &str| EvalError::UnsupportedStep { alg: alg.to_owned() };
    let mut out = Steps { axis: false, free_rotation: FreeRotationPolicy::Unsupported };
    let (mut fits, mut evaluations) = (0, 0);
    for step in chain.steps() {
        let alg = step.alg().as_str();
        match step.kind() {
            // Which fit it may be, `derive` knows.
            OperatorKind::Association => fits += 1,
            OperatorKind::Reduction if alg == AXIS_REDUCTION_ALG => out.axis = true,
            OperatorKind::Evaluation if alg == check.evaluation() => {
                evaluations += 1;
                for (name, value) in step.params() {
                    match (name.as_str(), value) {
                        ("free_rotation", Param::Token(t)) if check != Check::Position && t == "optimize" => {
                            out.free_rotation = FreeRotationPolicy::Optimize;
                        }
                        ("free_rotation", Param::Token(t)) if check != Check::Position && t == "unsupported" => {}
                        // Read by the bonus.
                        ("actual_size_def", Param::Token(t)) if t == ACTUAL_SIZE => {}
                        ("bonus_cap", Param::Token(_)) => {}
                        _ => return Err(unsupported(alg)),
                    }
                }
            }
            _ => return Err(unsupported(alg)),
        }
    }
    if evaluations != 1 || fits != usize::from(out.axis) {
        return Err(unsupported(check.evaluation()));
    }
    Ok(out)
}

/// The commands of this module.
pub const COMMANDS: [&str; 4] =
    [EVAL_PARALLELISM_COMMAND, EVAL_PERPENDICULARITY_COMMAND, EVAL_ANGULARITY_COMMAND, EVAL_POSITION_COMMAND];

/// The bonus in a result of this module, in metres.
pub fn bonus_of(result: &CValue) -> Option<f64> {
    let CValue::Obj(o) = result else { return None };
    let CValue::Obj(loc) = o.get("loc")? else { return None };
    let CValue::Str(bits) = loc.get("bonus_m")? else { return None };
    u64::from_str_radix(bits.strip_prefix("0x")?, 16).ok().map(f64::from_bits)
}

/// The only size that a bonus is taken from (module docs).
pub const ACTUAL_SIZE: &str = "about_the_axis_smaller_bonus";

/// Twice the distance of the nearest or of the furthest point from the axis.
fn size_about(points: &[V3], point: V3, direction: V3, nearest: bool) -> Result<f64, EvalError> {
    let mut best: Option<f64> = None;
    for p in points {
        let w = [p[0] - point[0], p[1] - point[1], p[2] - point[2]];
        let t = (w[0] * direction[0] + w[1] * direction[1]) + w[2] * direction[2];
        let q = [0, 1, 2].map(|k| w[k] - t * direction[k]);
        let r = sqrt((q[0] * q[0] + q[1] * q[1]) + q[2] * q[2]).map_err(|_| EvalError::Loc(LocError::NanInput))?;
        if best.is_none_or(|b| if nearest { r < b } else { r > b }) {
            best = Some(r);
        }
    }
    best.map(|r| 2.0 * r).ok_or(EvalError::Pose(PoseError::EmptyPoints))
}

/// The frame that [`build_for`] made, as the evaluators take it.
struct Built {
    view: DrfView,
    id: Digest,
    /// Whether the primary datum is a plane.
    planar: bool,
    row: String,
    /// The digests of the measured points of the datum features.
    digests: Vec<Digest>,
}

fn read_frame(bytes: &[u8], id: Digest) -> Option<Built> {
    let member = |v: &CValue, k: &str| if let CValue::Obj(o) = v { o.get(k).cloned() } else { None };
    let string = |v: CValue| if let CValue::Str(s) = v { Some(s) } else { None };
    let list = |v: CValue| if let CValue::Arr(a) = v { Some(a) } else { None };
    let vector = |v: CValue| -> Option<V3> {
        let mut out = [0.0; 3];
        let a = list(v)?;
        if a.len() != 3 {
            return None;
        }
        for (o, x) in out.iter_mut().zip(a) {
            *o = f64::from_bits(u64::from_str_radix(string(x)?.strip_prefix("0x")?, 16).ok()?);
        }
        Some(out)
    };
    let doc = fid_canon::parse_with_limits(bytes, bytes.len(), 16).ok()?;
    let axes = member(&doc, "axes")?;
    let axes = [vector(member(&axes, "x")?)?, vector(member(&axes, "y")?)?, vector(member(&axes, "z")?)?];
    let mut free = Vec::new();
    for d in list(member(&doc, "free")?)? {
        free.push(Dof::parse(&string(d)?)?);
    }
    let datums = list(member(&doc, "datums")?)?;
    let digest = |d: &CValue| Digest::parse(&string(member(&member(d, "measurement")?, "digest")?)?).ok();
    Some(Built {
        view: DrfView::new(vector(member(&doc, "origin")?)?, axes, DofSet::of(&free)).ok()?,
        id,
        planar: member(datums.first()?, "plane").is_some(),
        row: string(member(&member(&doc, "chain")?, "row")?)?,
        digests: datums.iter().map(digest).collect::<Option<_>>()?,
    })
}

/// Evaluates one of the checks (module docs).
pub(crate) fn eval_for(
    check: Check,
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &LocRequest<'_>,
    dry_run: bool,
    purpose: Purpose,
) -> Result<Evaluated, EvalError> {
    let run = RunId::parse(req.run).map_err(|_| bad("bad_run_id"))?;
    let char = CharId::parse(req.char).ok_or(bad("bad_char_id"))?;
    if !is_id(req.points) {
        return Err(bad("bad_point_set_id"));
    }
    if req.variant.is_some_and(|v| !is_id(v)) {
        return Err(bad("bad_variant"));
    }
    let parts = inp.characteristic.parts();
    if parts.id != char || parts.kind != CharacteristicKind::Qif(check.kind()) {
        return Err(bad("the characteristic is not one of this check"));
    }
    let asked = located(inp.characteristic).map_err(|what| EvalError::Unsupported { what })?;
    only_what_applies(check, req, &asked)?;

    // Governing spec and operator chain.
    let (spec, dprof) = (inp.frame.spec, inp.frame.dprof);
    let spec_err = |e: SpecError| EvalError::Chain(CommandError::Spec(e));
    let gs = spec.require_governing_spec(principal, char.as_str(), dprof).map_err(spec_err)?;
    let modifiers: Vec<&str> = asked.material.iter().map(|m| m.as_str()).collect();
    let char_ref = obj([
        ("char", text(char.as_str())),
        ("characteristic", text(check.name())),
        ("modifiers", CValue::Arr(modifiers.iter().map(|m| text(m)).collect())),
        ("override", req.variant.map_or(CValue::Null, text)),
        ("schema", text(CHAR_SCHEMA)),
    ]);
    let char_ref = CharacteristicRef::parse(&canonical(&char_ref)?)?;
    let res = match resolve_chain(spec, dprof, principal, &char_ref, inp.frame.table)? {
        Resolution::Resolved(r) => r,
        other => return Err(EvalError::ChainNotResolved { outcome: other.outcome() }),
    };
    let table = inp.frame.table.ok_or(CommandError::DmtNotLoaded)?;
    let of_check = |row: &&DmtRow| row.characteristic() == check.name() && row.modifiers() == modifiers.as_slice();
    let row =
        table.get(res.row().as_str()).filter(of_check).ok_or(EvalError::ChainNotResolved { outcome: "UNRESOLVED" })?;
    let steps = steps(check, res.chain())?;

    if results.is_taken(principal, &run, &char, None) {
        return Err(EvalError::Record(RecordError::DuplicateResult));
    }
    let set =
        inp.store.point_set(req.points).ok_or_else(|| EvalError::PointSetMissing { point_set: echo(req.points) })?;

    // The datum reference frame, only for this evaluation.
    let datums: Vec<&str> = asked.datums.iter().map(String::as_str).collect();
    let build = BuildRequest { char: char.as_str(), datums: &datums };
    let built = build_for(&mut DrfStore::new(), &inp.frame, principal, &build, true, purpose)?;
    let built = read_frame(built.drf_bytes(), built.id()).ok_or(BuildError::Encode)?;
    let frame_row = table.get(&built.row).ok_or(EvalError::ChainNotResolved { outcome: "UNRESOLVED" })?;

    let computed = compute(check, inp, req, &asked, &steps, res.chain(), &set.points, &built)?;
    let payload = computed.payload.to_cvalue()?;

    let mut measurand = format!("{}({}, {}", check.name(), req.points, computed.payload.element.as_str());
    for part in asked.datums.iter().map(String::as_str).chain(computed.flags.iter().copied()) {
        measurand.push_str(", ");
        measurand.push_str(part);
    }
    measurand.push(')');

    let mut digests = vec![set.digest];
    for d in &built.digests {
        // One feature can be the datum and the toleranced feature of another call; not of one.
        if !digests.contains(d) {
            digests.push(*d);
        }
    }
    let branch = Branch::for_principal(principal);
    let stored = dprof.resolve(branch, gs.defaults_profile()).map_err(|e| spec_err(e.into()))?;
    let builder = ResultRecordBuilder::new(run.clone(), char.clone())
        .measurand(Measurand::parse(&measurand)?)
        .evaluation_basis(EvaluationBasis::Points)
        .value(Quantity::new(computed.payload.value_si, UNIT)?)
        .uncertainty(Uncertainty::uec0(Uec0Reason::UMissing))
        .bind_decision(None, None)
        .spec(gs.clone())
        .algorithm(AlgorithmRef::parse(check.evaluation())?)
        .kernel_version(KernelVersion::parse(env!("CARGO_PKG_VERSION"))?)
        .input_digests(InputDigests::new(digests)?)
        .resolved(&res)
        .interpretation_for(&[row, frame_row], Some(stored.doc()), inp.frame.register, purpose);
    let trial = builder.clone().journal_entry(Digest::TOMBSTONE).finish()?;
    Ok(Evaluated {
        principal,
        run,
        char,
        check,
        points: req.points.to_owned(),
        computed,
        payload,
        dry_run,
        trial,
        chain_variant: res.variant().to_owned(),
        builder,
        request: command::request_value(req),
    })
}

/// Refuses a parameter that would change nothing, and names one that is missing.
fn only_what_applies(check: Check, req: &LocRequest<'_>, asked: &Located) -> Result<(), EvalError> {
    let of_position = check == Check::Position;
    if of_position != req.true_position_mm.is_some() {
        return Err(bad("true_position belongs to a position check, which needs it"));
    }
    if (check == Check::Angularity) != req.basic_angle_deg.is_some() {
        return Err(bad("basic_angle belongs to an angularity check, which needs it"));
    }
    if asked.material.is_some() != req.side.is_some() {
        return Err(bad("side belongs to a tolerance at a material condition, which needs it"));
    }
    if asked.material.is_some() && asked.size.is_none() {
        return Err(EvalError::Unsupported { what: "a material condition without a size_characteristic".to_owned() });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // One call; a struct would only rename the arguments.
fn compute(
    check: Check,
    inp: &EvalInputs<'_>,
    req: &LocRequest<'_>,
    asked: &Located,
    steps: &Steps,
    chain: &OperatorChain,
    points: &[V3],
    built: &Built,
) -> Result<Computed, EvalError> {
    let drf = &built.view;
    let direction = match check {
        Check::Position => unit(req.direction.unwrap_or([0.0, 0.0, 1.0]))?,
        _ => {
            let basic = match check {
                Check::Perpendicularity => 90.0,
                Check::Angularity => req.basic_angle_deg.unwrap_or_default(),
                _ => 0.0,
            };
            if !(0.0..=90.0).contains(&basic) {
                return Err(bad("basic_angle is from 0 to 90 degrees"));
            }
            // A surface is known by its normal and an axis by itself, as are the datums. Between a
            // plane and an axis the angle of these directions is the complement.
            let between = if steps.axis == built.planar { 90.0 - basic } else { basic };
            at_angle(between.to_radians(), req.direction, drf.free().contains(Dof::Rz))?
        }
    };

    let (least, spread) = if steps.axis { (6, Spread::Space) } else { (3, Spread::Plane) };
    enough(points, least, spread)?;
    if req.ends_mm.is_some() && !steps.axis {
        return Err(bad("ends belongs to an axis; a surface is judged at its measured points"));
    }
    if req.ends_mm.is_some() && req.direction.is_none() && direction[2].abs() < 1.0 {
        return Err(bad("ends is counted along the direction of the feature; give direction too"));
    }

    let mut flags: Vec<&'static str> = Vec::new();
    let mut axis = None;
    if steps.axis {
        let nominal_direction = Some(drf.direction_out(direction));
        let ask = DeriveRequest { points, feature_kind: Shape::Cylinder, nominal_direction };
        let derived = DeriveRegistry::builtin().derive(&ask, chain)?;
        flags.extend(derived.flags().iter().copied().map(DeriveFlag::as_str));
        let DerivedElement::Axis(a) = derived.element() else {
            return Err(EvalError::UnsupportedStep { alg: AXIS_REDUCTION_ALG.to_owned() });
        };
        axis = Some(match req.ends_mm {
            Some(ends) => {
                flags.push("ends_given_by_caller");
                let whole = between(a, ends, direction, drf)?;
                (DerivedElement::Axis(whole.clone()), whole)
            }
            None => (derived.element().clone(), a.clone()),
        });
    }

    let mut payload = LocPayload {
        value_si: 0.0,
        element: if steps.axis { LocElement::Axis } else { LocElement::Surface },
        dev_drf: None,
        dir_dev_rad: None,
        actual_size: None,
        virtual_condition: None,
        stated: asked.stated,
        bonus: None,
    };
    let mut other_datums = None;
    let mut axis_at = None;
    let mut mirrored = None;
    let zone;
    if let (Check::Position, Some(at)) = (check, req.true_position_mm) {
        let (Zone::Diametrical, Some((element, _))) = (asked.zone, &axis) else {
            return Err(EvalError::ZoneShape { hint: "only the position of an axis in a cylinder is evaluated" });
        };
        let value_at = |mm: V3| {
            let nominal = TruePosition { point: mm.map(|x| x * 1e-3), direction: Some(direction) };
            position_rfs(element, &nominal, PosZone::Cylinder, drf, &ExactPose)
        };
        let value = value_at(at)?;
        axis_at = Some([0, 1, 2].map(|i| at[i] * 1e-3 + value.deviation[i]));
        mirrored = Some(move |limit: f64| {
            sign_hint(at, value.value_m, limit, drf.axes(), |mm| value_at(mm).ok().map(|v| v.value_m))
        });
        payload.value_si = value.value_m;
        payload.dev_drf = Some(value.deviation);
        payload.dir_dev_rad = value.direction_rad;
        zone = (Some(value.zone.origin), value.zone.direction, value.zone.optimised);
    } else {
        let (kind, places) = match (asked.zone, &axis) {
            (Zone::Planar, None) => (OrientZoneKind::TwoPlanes, points.iter().map(|p| drf.point(*p)).collect()),
            (Zone::Diametrical, Some((_, a))) => (OrientZoneKind::Cylinder, ends(a).map(|p| drf.point(p)).to_vec()),
            (Zone::Diametrical, None) => {
                return Err(EvalError::ZoneShape { hint: "a diametrical zone is for an axis; name the variant for it" })
            }
            _ => return Err(EvalError::ZoneShape { hint: "a planar zone is evaluated for a surface only" }),
        };
        let places: Vec<V3> = places;
        let policy = steps.free_rotation;
        let value = orientation_value(Toleranced::Points(&places), kind, direction, drf, policy, &ExactPose)?;
        payload.value_si = value.value_m;
        other_datums = over_equal_datums(inp, asked, built, &mut flags, value.value_m, |turn| {
            let places: Vec<V3> = places.iter().map(|p| turn(*p)).collect();
            Ok(orientation_value(Toleranced::Points(&places), kind, direction, drf, policy, &ExactPose)?.value_m)
        })?;
        if let Some((_, a)) = &axis {
            payload.dir_dev_rad = Some(direction_deviation(drf.direction(a.direction()), direction)?);
        }
        zone = (None, value.direction, value.optimised);
    }
    if zone.2 {
        flags.push("zone_moved_over_free_dofs");
    }

    let mut added = None;
    if let (Some(condition), Some(side)) = (asked.material, req.side) {
        let Some((_, a)) = &axis else {
            return Err(EvalError::ZoneShape { hint: "a material condition is evaluated for an axis only" });
        };
        let size = inp.size.ok_or(bad("the size characteristic is not in the project"))?;
        let (most, least) = material_sizes(size, side)?;
        // Of the two circles about the axis, the one that departs less from the material limit.
        let nearest = (side == FeatureKind::Internal) == (condition == MaterialCondition::Mmc);
        let actual = size_about(points, a.point(), a.direction(), nearest)?;
        let record = bonus(asked.stated, most, least, side, condition, ActualSize::new(actual), chain)?;
        let outward = (side == FeatureKind::External) == (condition == MaterialCondition::Mmc);
        let limit = if condition == MaterialCondition::Mmc { most } else { least };
        payload.actual_size = Some(actual);
        payload.bonus = Some(record.bonus_m);
        payload.virtual_condition = Some(if outward { limit + asked.stated } else { limit - asked.stated });
        flags.extend(record.flags.iter().map(|f| f.as_str()));
        added = Some(record);
    }
    let sign_hint = mirrored.and_then(|f| f(payload.stated + payload.bonus.unwrap_or(0.0)));
    let mobility = datum_mobility(built.id.as_str(), drf, drf, Envelope::Pose, None, None)?;
    let frame = Frame::Drf(mobility);
    Ok(Computed { payload, frame, zone, bonus: added, flags, other_datums, axis_at, sign_hint })
}

/// Commits the `ResultRecord` of an evaluation with its journal entry hash.
pub fn commit(
    results: &mut ResultStore,
    principal: Principal,
    ev: &Evaluated,
    journal_entry: Digest,
) -> Result<Digest, EvalError> {
    if principal != ev.principal {
        return Err(bad("principal_mismatch"));
    }
    let record = ev.record(journal_entry)?;
    Ok(results.commit(principal, record)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Only a sign that makes the value small is named, with the fewest signs that do, and never for a good value.
    #[test]
    fn a_wrong_sign_is_named_and_nothing_else() {
        let axes = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
        // A hole along z at (30, -20) mm: the coordinate z does not count.
        let value = |at: V3| {
            let (dx, dy) = (at[0] - 30.03, at[1] + 20.04);
            Some(2e-3 * (dx * dx + dy * dy).sqrt())
        };
        let hint = |at: V3| sign_hint(at, value(at).unwrap(), 0.08e-3, axes, value);
        let said = hint([30.0, 20.0, 5.0]).unwrap();
        assert!(said.starts_with("With y = -20 mm the value would be 0.1 mm: "), "{said}");
        assert!(said.contains("the axis y of the frame points along (0, -1, 0). Nothing was changed."), "{said}");
        let said = hint([-30.0, 20.0, 0.0]).unwrap();
        assert!(said.starts_with("With x = 30 mm and y = -20 mm the value would be 0.1 mm: "), "{said}");
        // The right place, one that no sign brings near, and a value within its tolerance.
        assert_eq!(hint([30.0, -20.0, 0.0]), None);
        assert_eq!(hint([30.0, 25.0, 0.0]), None);
        assert_eq!(sign_hint([30.0, 20.0, 0.0], 0.05, 0.1, axes, value), None);
    }

    /// The basic angle is exact and the stated direction only says which way.
    #[test]
    fn a_direction_is_at_the_basic_angle() {
        let right = 90f64.to_radians();
        assert_eq!(at_angle(0.0, None, false), Ok([0.0, 0.0, 1.0]));
        assert_eq!(at_angle(0.0, Some([0.001, 0.0, -2.0]), false), Ok([0.0, 0.0, -1.0]));
        let [x, y, z] = at_angle(right, Some([3.0, 4.0, 0.01]), false).unwrap();
        assert!((x - 0.6).abs() < 1e-15 && (y - 0.8).abs() < 1e-15 && z == 0.0);
        assert_eq!(at_angle(right, None, true), Ok([1.0, 0.0, 0.0]));
        assert!(at_angle(right, None, false).is_err());
        assert!(at_angle(right, Some([0.0, 0.0, 1.0]), true).is_err());
        let [x, y, z] = at_angle(30f64.to_radians(), Some([0.0, 0.5, -0.866]), false).unwrap();
        assert!(x == 0.0 && (y - 0.5).abs() < 1e-15 && (z + 0.75f64.sqrt()).abs() < 1e-15);
    }
}
