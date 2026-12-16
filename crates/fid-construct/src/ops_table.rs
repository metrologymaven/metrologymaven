//! Support table, dispatch and command rows of the construction operations (spec node
//! `KRN.CONS.OPS.TABLE`).
//!
//! [`SUPPORT`] lists every defined (operation, input kinds) with the algorithm that computes it
//! and the named parameters it takes. [`construct`] looks the inputs up, puts them in the order
//! of the algorithm and runs it. What the table does not list is
//! [`OpsError::UnsupportedPair`], so no input kinds fall through to a guess.
//!
//! # Rules
//!
//! - **Kinds.** An operation takes the kinds of its inputs in the order given. A row with
//!   [`SupportRow::symmetric`] also takes its two inputs the other way round: they are swapped
//!   before the algorithm runs, and the declaration and the journal event hold the swapped order.
//!   Two inputs of one kind are never swapped: their order can choose the result (the branches of
//!   two circles).
//! - **Normalised kinds.** Everything with one location counts as [`TableKind::Located`] for a
//!   midpoint, and a line or a plane counts as [`TableKind::Direction`] for an offset.
//! - **Variant.** The kinds do not tell an axial from a radial offset of a 3D circle. Then the
//!   caller has to name the variant (the last segment of the algorithm ID).
//! - **Parameters.** A named value that the algorithm never reads is refused, as it would change
//!   the digest and nothing else, and so is a value that is not one of the choices. One parameter
//!   is read for some inputs only: the branch of a plane and a cylinder matters if the plane is
//!   parallel to the axis, and is accepted without effect if it is not.
//! - **Side.** The sign of a stored direction carries no meaning: its first component that is not 0 is
//!   positive (REQ-KRN.LSQ.TRAIT-007), so for a normal near z the noise in x decides whether it points
//!   up or down. [`construct_toward`] takes a direction of the caller and lets `distance`, `branch`
//!   and the signed distance follow that one, and the bisector run along it.
//! - **Errors.** Where an error names an input, it counts in the order of the caller.
//!
//! # Pinned JSON form
//!
//! RFC 8785 canonical JSON, keys sorted, shown wrapped ([`table_json`]):
//!
//! ```text
//! {"format":"construct.ops_table@1",
//!  "kind_sets":{"direction":["<primitive>",...],"located":["<primitive>",...]},
//!  "rows":[{"algorithm":"<algorithm id>","command":"<command id>","kinds":["<kind>",...],
//!           "op":"<op>","params":[<param>,...],"symmetric":true|false},...]}
//! <param> = {"choices":[{"name":"<name>","value":"<f>"},...],"kind":"<quantity kind>",
//!            "name":"<name>","required":true|false}
//! ```
//!
//! `<f>` is the 16-hex-digit bit pattern of the value that `ConstructParams` holds for that
//! choice; a parameter without choices takes any value of its quantity kind.

use std::cell::Cell;

use fid_fit::contract::{normalize_direction, unit_direction, FittedFeature, Primitive, V3};
use fid_kci::kci::sha256_digest;
use fid_num::f as numf;
use fid_types::{CommandId, Determinism, Digest};

use crate::contract::json::{self, J};
use crate::contract::{
    run, CommandRow, Condition, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement,
    Construction, DependencyDecl, ElementGeom, ElementId, Evaluation, Field, InputKind, Inputs, Measure, QuantityKind,
    RowError, UndefinedReason, ValueType,
};
use crate::ops_intlin as lin;
use crate::ops_intquad as quad;
use crate::ops_mid as mid;
use crate::ops_offs as offs;
use crate::ops_proj as proj;

/// The format tag inside the canonical table bytes.
pub const TABLE_FORMAT: &str = "construct.ops_table@1";
/// Command parameter that names the variant where the input kinds leave more than one.
pub const PARAM_VARIANT: &str = "variant";

/// Parameter that names the side a caller means ([`construct_toward`]).
pub const PARAM_TOWARD: &str = "toward";
/// Smallest angle between the direction of the caller and the plane square to the stored one, rad.
/// Nearer to square, the direction would not name a side.
pub const MIN_TOWARD: f64 = 0.1;
/// Smallest angle from square at which two features have an acute and an obtuse angle that a caller can
/// tell apart, rad. Nearer to it, the noise of a fit decides which of the two is acute.
pub const MIN_FROM_SQUARE: f64 = 0.01;

/// An operation of the table; each has one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Op {
    Bisect,
    Intersect,
    Midpoint,
    Offset,
    Project,
    Symmetry,
}

impl Op {
    /// Every operation, ascending.
    pub const ALL: [Op; 6] = [Op::Bisect, Op::Intersect, Op::Midpoint, Op::Offset, Op::Project, Op::Symmetry];

    /// The operation segment of the algorithm IDs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Op::Bisect => "bisect",
            Op::Intersect => "intersect",
            Op::Midpoint => "midpoint",
            Op::Offset => "offset",
            Op::Project => "project",
            Op::Symmetry => "symmetry",
        }
    }

    /// The command that runs the operation.
    pub const fn command(self) -> &'static str {
        match self {
            Op::Bisect => "construct.bisect_elements@1",
            Op::Intersect => "construct.intersect_elements@1",
            Op::Midpoint => "construct.midpoint_elements@1",
            Op::Offset => "construct.offset_element@1",
            Op::Project => "construct.project_element@1",
            Op::Symmetry => "construct.symmetry_elements@1",
        }
    }

    /// Fewest and most inputs of any row.
    fn arity(self) -> (usize, usize) {
        let counts = || SUPPORT.iter().filter(|r| r.op == self).map(|r| r.kinds.len());
        (counts().min().unwrap_or(0), counts().max().unwrap_or(0))
    }
}

/// The kind of one input of a table row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TableKind {
    /// A feature of this primitive.
    Is(Primitive),
    /// A feature that gives a direction: one of [`DIRECTIONS`].
    Direction,
    /// A feature with one location (a centre or an apex): one of [`LOCATED`].
    Located,
}

/// The primitives that count as [`TableKind::Direction`].
pub const DIRECTIONS: [Primitive; 2] = [Primitive::Line3, Primitive::Plane];
/// The primitives that count as [`TableKind::Located`].
pub const LOCATED: [Primitive; 9] = [
    Primitive::Point,
    Primitive::Circle3,
    Primitive::Sphere,
    Primitive::Cone,
    Primitive::Torus,
    Primitive::Slot,
    Primitive::Rectangle,
    Primitive::Ellipse,
    Primitive::Paraboloid,
];

impl TableKind {
    /// The wire string: the primitive slug, `direction` or `located`.
    pub const fn as_str(self) -> &'static str {
        match self {
            TableKind::Is(p) => p.slug(),
            TableKind::Direction => "direction",
            TableKind::Located => "located",
        }
    }

    /// Whether a feature of primitive `p` is of this kind.
    pub fn accepts(self, p: Primitive) -> bool {
        match self {
            TableKind::Is(q) => p == q,
            TableKind::Direction => DIRECTIONS.contains(&p),
            TableKind::Located => LOCATED.contains(&p),
        }
    }
}

/// A named parameter of an algorithm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamSpec {
    /// The name in `ConstructParams` and in the command.
    pub name: &'static str,
    pub kind: QuantityKind,
    /// The names of the allowed values and what `ConstructParams` holds for each; empty when any
    /// value of `kind` is allowed.
    pub choices: &'static [(&'static str, f64)],
    /// Whether the algorithm refuses to run without it. The branch of a plane and a cylinder is
    /// not required here, as only a plane parallel to the axis gives two lines.
    pub required: bool,
}

impl ParamSpec {
    /// The value that `ConstructParams` holds for the choice `name`.
    pub fn choice(&self, name: &str) -> Option<f64> {
        self.choices.iter().find(|c| c.0 == name).map(|c| c.1)
    }
}

const SIDES: &[(&str, f64)] = &[("first", quad::BRANCH_FIRST), ("second", quad::BRANCH_SECOND)];
const ANGLES: &[(&str, f64)] = &[("acute", mid::BRANCH_ACUTE), ("obtuse", mid::BRANCH_OBTUSE)];
const RULES: &[(&str, f64)] =
    &[("common_perpendicular_midpoint", lin::RULE_COMMON_PERP_MIDPOINT), ("strict", lin::RULE_STRICT)];
const NO_YES: &[(&str, f64)] = &[("false", 0.0), ("true", 1.0)];

const fn choice(name: &'static str, choices: &'static [(&'static str, f64)], required: bool) -> ParamSpec {
    ParamSpec { name, kind: QuantityKind::Count, choices, required }
}

const SIDE: &[ParamSpec] = &[choice(quad::PARAM_BRANCH, SIDES, true)];
const MAYBE_SIDE: &[ParamSpec] = &[choice(quad::PARAM_BRANCH, SIDES, false)];
const ANGLE: &[ParamSpec] = &[choice(mid::PARAM_BRANCH, ANGLES, true)];
const RULE: &[ParamSpec] = &[choice(lin::PARAM_RULE, RULES, false)];
const CROSSING: &[ParamSpec] = &[choice(mid::PARAM_ALLOW_INTERSECTING, NO_YES, false)];
const DISTANCE: &[ParamSpec] =
    &[ParamSpec { name: offs::PARAM_DISTANCE, kind: QuantityKind::Length, choices: &[], required: true }];
const NONE: &[ParamSpec] = &[];

/// What an algorithm measured beside its element, on the inputs as they were given. All in SI
/// units; `None` where it does not measure this.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Diagnostics {
    /// Shortest distance between two lines, m.
    pub skew_distance: Option<f64>,
    /// The angle between the two lines or planes (for a line and a plane, the one to the plane
    /// itself) or the normals of two circles, or the smallest one that conditions three planes, rad.
    pub angle: Option<f64>,
    /// Projections onto a plane: the angle between the normal of the plane and the line, or the
    /// normal of the circle, rad. A plane and a cylinder: the angle between the normal and the axis.
    pub angle_to_normal: Option<f64>,
    /// Distance from the tangent configuration, m.
    pub tangency_margin: Option<f64>,
    /// Projections: the distance of the input before it is projected, taken at its stored point
    /// or centre, m. Signed along the stored normal of a plane; not negative for a line.
    /// For a line that is not parallel to the plane it depends on which point the line stores.
    pub signed_distance: Option<f64>,
    /// [`construct_toward`] without a direction: the same without its sign, instead of it, m.
    pub distance: Option<f64>,
    /// Symmetry of two circles: how far the centre of the one lies from the axis of the other, m.
    pub axis_distance: Option<f64>,
}

impl From<lin::LineLineDiagnostics> for Diagnostics {
    fn from(d: lin::LineLineDiagnostics) -> Self {
        Diagnostics { skew_distance: Some(d.skew_distance), angle: Some(d.angle), ..Diagnostics::default() }
    }
}

impl From<mid::MidDiagnostics> for Diagnostics {
    fn from(d: mid::MidDiagnostics) -> Self {
        let mid::MidDiagnostics { angle, skew_distance, axis_distance } = d;
        Diagnostics { angle: Some(angle), skew_distance, axis_distance, ..Diagnostics::default() }
    }
}

impl From<lin::AngleDiagnostics> for Diagnostics {
    fn from(d: lin::AngleDiagnostics) -> Self {
        Diagnostics { angle: Some(d.angle), ..Diagnostics::default() }
    }
}

impl From<quad::IntQuadOutcome> for Diagnostics {
    fn from(d: quad::IntQuadOutcome) -> Self {
        let quad::IntQuadOutcome { tangency_margin, angle_to_normal } = d;
        Diagnostics { tangency_margin, angle_to_normal, ..Diagnostics::default() }
    }
}

impl From<proj::ProjectionDiagnostics> for Diagnostics {
    fn from(d: proj::ProjectionDiagnostics) -> Self {
        Diagnostics { signed_distance: Some(d.signed_distance), angle_to_normal: d.angle, ..Diagnostics::default() }
    }
}

/// Why an operation returned no element.
#[derive(Debug, Clone, PartialEq)]
pub enum OpsError {
    /// The table has no row for these input kinds (in the order given).
    UnsupportedPair { op: Op, kinds: Vec<InputKind> },
    /// The call or the construction failed. `gap` is the distance between two inputs that do not
    /// meet, m, where the algorithm measures it.
    Construct { error: ConstructError, gap: Option<f64> },
}

impl OpsError {
    /// A stable machine-readable code; that of the contract's error where there is one.
    pub const fn code(&self) -> &'static str {
        match self {
            OpsError::UnsupportedPair { .. } => "undefined",
            OpsError::Construct { error, .. } => error.code(),
        }
    }

    /// Why the result is undefined (`unsupported_pair` or a reason of the contract).
    pub const fn undefined_reason(&self) -> Option<&'static str> {
        match self {
            OpsError::UnsupportedPair { .. } => Some("unsupported_pair"),
            OpsError::Construct { error: ConstructError::Undefined { reason }, .. } => Some(reason.as_str()),
            OpsError::Construct { .. } => None,
        }
    }
}

impl From<ConstructError> for OpsError {
    fn from(error: ConstructError) -> Self {
        OpsError::Construct { error, gap: None }
    }
}

impl core::fmt::Display for OpsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OpsError::UnsupportedPair { op, kinds } => {
                write!(f, "construct: undefined (unsupported_pair): {} of", op.as_str())?;
                for (i, k) in kinds.iter().enumerate() {
                    write!(f, "{} {k}", if i == 0 { "" } else { "," })?;
                }
                Ok(())
            }
            OpsError::Construct { error, gap: Some(gap) } => write!(f, "{error}, gap {gap:e} m"),
            OpsError::Construct { error, gap: None } => write!(f, "{error}"),
        }
    }
}

impl core::error::Error for OpsError {}

/// A constructed element with everything the command reports.
#[derive(Debug, Clone, PartialEq)]
pub struct Constructed {
    /// The declaration (inputs in the order the algorithm got them), the element and its digest.
    pub evaluation: Evaluation,
    pub diagnostics: Diagnostics,
    /// Whether the two inputs were swapped.
    pub swapped: bool,
}

type Ran = Result<(Evaluation, Diagnostics), OpsError>;
type Runner = fn(&[ElementId], &[ElementGeom<'_>], &ConstructParams) -> Ran;

/// One row of the table.
#[derive(Debug, Clone, Copy)]
pub struct SupportRow {
    pub op: Op,
    /// The input kinds, in the order the algorithm takes them.
    pub kinds: &'static [TableKind],
    /// Whether the two inputs may come in the other order too (module documentation). Always
    /// `false` for two inputs of one kind, where there is nothing to swap.
    pub symmetric: bool,
    /// The algorithm ID.
    pub algorithm: &'static str,
    /// The named parameters that the algorithm reads.
    pub params: &'static [ParamSpec],
    run: Runner,
}

impl SupportRow {
    /// The algorithm ID, parsed.
    pub fn algorithm_id(&self) -> Result<ConstructAlgorithmId, ConstructError> {
        ConstructAlgorithmId::parse(self.algorithm)
    }

    /// The input, in the order of the algorithm, whose stored direction gives `distance` its sign, tells
    /// the first branch from the second, or gives the signed distance of a projection its sign.
    /// `None` where no direction decides, as for a radius.
    pub fn direction_input(&self) -> Option<usize> {
        match self.algorithm {
            offs::ALG_OFFSET_PLANE_NORMAL
            | offs::ALG_OFFSET_CIRCLE_AXIAL
            | quad::ALG_INTERSECT_LINE_SPHERE
            | quad::ALG_INTERSECT_LINE_CYLINDER => Some(0),
            quad::ALG_INTERSECT_CIRCLE_CIRCLE if self.kinds == [CIRCLE, CIRCLE] => Some(0),
            offs::ALG_OFFSET_POINT_DIR
            | offs::ALG_OFFSET_LINE_DIR
            | proj::ALG_PROJECT_POINT_PLANE
            | proj::ALG_PROJECT_LINE_PLANE
            | proj::ALG_PROJECT_CIRCLE_PLANE => Some(1),
            _ => None,
        }
    }

    /// Checks the named values: those that are required are there, each is one that the algorithm
    /// can read, and one of its choices if it has any.
    fn check_params(&self, params: &ConstructParams) -> Result<(), ConstructError> {
        for (name, kind, value) in params.values() {
            let allowed = |p: &ParamSpec| p.choices.is_empty() || p.choices.iter().any(|c| c.1 == value);
            if !self.params.iter().any(|p| p.name == name && p.kind == kind && allowed(p)) {
                return Err(ConstructError::InvalidParams { field: name });
            }
        }
        for p in self.params.iter().filter(|p| p.required) {
            params.get(p.name, p.kind)?;
        }
        Ok(())
    }
}

/// A construction that keeps what its algorithm measured, so that [`run`] evaluates once.
struct Observed<C, F> {
    inner: C,
    evaluate: F,
    diagnostics: Cell<Diagnostics>,
    gap: Cell<Option<f64>>,
}

impl<C, F> Construction for Observed<C, F>
where
    C: Construction,
    F: Fn(&C, &Inputs<'_>, &ConstructParams) -> Result<(ConstructedElement, Diagnostics), quad::IntQuadError>,
{
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        self.inner.declare(params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        match (self.evaluate)(&self.inner, inputs, params) {
            Ok((element, diagnostics)) => {
                self.diagnostics.set(diagnostics);
                Ok(element)
            }
            Err(e) => {
                self.gap.set(e.gap);
                Err(e.error)
            }
        }
    }
}

fn observe<C, F>(inner: C, geoms: &[ElementGeom<'_>], params: &ConstructParams, evaluate: F) -> Ran
where
    C: Construction,
    F: Fn(&C, &Inputs<'_>, &ConstructParams) -> Result<(ConstructedElement, Diagnostics), quad::IntQuadError>,
{
    let c = Observed { inner, evaluate, diagnostics: Cell::new(Diagnostics::default()), gap: Cell::new(None) };
    match run(&c, geoms, params) {
        Ok(evaluation) => Ok((evaluation, c.diagnostics.get())),
        Err(error) => Err(OpsError::Construct { error, gap: c.gap.get() }),
    }
}

/// The [`Runner`] of a construction: `measured` for one with diagnostics, `plain` for one without.
macro_rules! runner {
    (@new $t:ty, $ids:ident, [$($id:ident),+]) => {{
        let [$($id),+] = $ids else {
            return Err(ConstructError::InvalidDecl { field: "inputs" }.into());
        };
        <$t>::new($(*$id),+)?
    }};
    (measured $t:ty, $args:tt) => {
        |ids, geoms, params| {
            observe(runner!(@new $t, ids, $args), geoms, params, |c, inputs, params| {
                let (element, d) = c.evaluate_with_diagnostics(inputs, params)?;
                Ok((element, d.into()))
            })
        }
    };
    (plain $t:ty, $args:tt) => {
        |ids, geoms, params| Ok((run(&runner!(@new $t, ids, $args), geoms, params)?, Diagnostics::default()))
    };
}

const POINT: TableKind = TableKind::Is(Primitive::Point);
const LINE2: TableKind = TableKind::Is(Primitive::Line2);
const LINE: TableKind = TableKind::Is(Primitive::Line3);
const PLANE: TableKind = TableKind::Is(Primitive::Plane);
const CIRCLE2: TableKind = TableKind::Is(Primitive::Circle2);
const CIRCLE: TableKind = TableKind::Is(Primitive::Circle3);
const SPHERE: TableKind = TableKind::Is(Primitive::Sphere);
const CYLINDER: TableKind = TableKind::Is(Primitive::Cylinder);
const CONE: TableKind = TableKind::Is(Primitive::Cone);

const fn row(
    op: Op,
    kinds: &'static [TableKind],
    algorithm: &'static str,
    params: &'static [ParamSpec],
    run: Runner,
) -> SupportRow {
    SupportRow { op, kinds, symmetric: false, algorithm, params, run }
}

/// A row whose two inputs, of two kinds, may come in either order.
const fn either(
    kinds: &'static [TableKind],
    algorithm: &'static str,
    params: &'static [ParamSpec],
    run: Runner,
) -> SupportRow {
    SupportRow { op: Op::Intersect, kinds, symmetric: true, algorithm, params, run }
}

/// The support table, ascending by operation, kinds and algorithm ID.
pub static SUPPORT: &[SupportRow] = &[
    row(Op::Bisect, &[LINE, LINE], mid::ALG_BISECT_LINES, ANGLE, runner!(measured mid::BisectLines, [a, b])),
    row(Op::Bisect, &[PLANE, PLANE], mid::ALG_BISECT_PLANES, ANGLE, runner!(measured mid::BisectPlanes, [a, b])),
    row(
        Op::Intersect,
        &[LINE2, LINE2],
        lin::ALG_INTERSECT_LINE_LINE,
        RULE,
        runner!(measured lin::IntersectLineLine, [a, b]),
    ),
    row(
        Op::Intersect,
        &[LINE, LINE],
        lin::ALG_INTERSECT_LINE_LINE,
        RULE,
        runner!(measured lin::IntersectLineLine, [a, b]),
    ),
    either(&[LINE, PLANE], lin::ALG_INTERSECT_LINE_PLANE, NONE, runner!(measured lin::IntersectLinePlane, [a, b])),
    either(&[LINE, SPHERE], quad::ALG_INTERSECT_LINE_SPHERE, SIDE, runner!(measured quad::IntersectLineSphere, [a, b])),
    either(
        &[LINE, CYLINDER],
        quad::ALG_INTERSECT_LINE_CYLINDER,
        SIDE,
        runner!(measured quad::IntersectLineCylinder, [a, b]),
    ),
    either(&[LINE, CONE], quad::ALG_INTERSECT_LINE_CONE, SIDE, runner!(measured quad::IntersectLineCone, [a, b])),
    row(
        Op::Intersect,
        &[PLANE, PLANE],
        lin::ALG_INTERSECT_PLANE_PLANE,
        NONE,
        runner!(measured lin::IntersectPlanePlane, [a, b]),
    ),
    row(
        Op::Intersect,
        &[PLANE, PLANE, PLANE],
        lin::ALG_INTERSECT_PLANE3,
        NONE,
        runner!(measured lin::IntersectPlane3, [a, b, c]),
    ),
    either(
        &[PLANE, SPHERE],
        quad::ALG_INTERSECT_PLANE_SPHERE,
        NONE,
        runner!(measured quad::IntersectPlaneSphere, [a, b]),
    ),
    either(
        &[PLANE, CYLINDER],
        quad::ALG_INTERSECT_PLANE_CYLINDER,
        MAYBE_SIDE,
        runner!(measured quad::IntersectPlaneCylinder, [a, b]),
    ),
    either(&[PLANE, CONE], quad::ALG_INTERSECT_PLANE_CONE, NONE, runner!(measured quad::IntersectPlaneCone, [a, b])),
    row(
        Op::Intersect,
        &[CIRCLE2, CIRCLE2],
        quad::ALG_INTERSECT_CIRCLE_CIRCLE,
        SIDE,
        runner!(measured quad::IntersectCircleCircle, [a, b]),
    ),
    row(
        Op::Intersect,
        &[CIRCLE, CIRCLE],
        quad::ALG_INTERSECT_CIRCLE_CIRCLE,
        SIDE,
        runner!(measured quad::IntersectCircleCircle, [a, b]),
    ),
    row(
        Op::Intersect,
        &[SPHERE, SPHERE],
        quad::ALG_INTERSECT_SPHERE_SPHERE,
        NONE,
        runner!(measured quad::IntersectSphereSphere, [a, b]),
    ),
    row(
        Op::Midpoint,
        &[TableKind::Located, TableKind::Located],
        mid::ALG_MIDPOINT_POINTS,
        NONE,
        runner!(plain mid::MidpointPoints, [a, b]),
    ),
    row(
        Op::Offset,
        &[POINT, TableKind::Direction],
        offs::ALG_OFFSET_POINT_DIR,
        DISTANCE,
        runner!(plain offs::OffsetPointDir, [a, b]),
    ),
    row(
        Op::Offset,
        &[LINE, TableKind::Direction],
        offs::ALG_OFFSET_LINE_DIR,
        DISTANCE,
        runner!(plain offs::OffsetLineDir, [a, b]),
    ),
    row(Op::Offset, &[PLANE], offs::ALG_OFFSET_PLANE_NORMAL, DISTANCE, runner!(plain offs::OffsetPlaneNormal, [a])),
    row(Op::Offset, &[CIRCLE2], offs::ALG_OFFSET_CIRCLE_RADIAL, DISTANCE, runner!(plain offs::OffsetCircleRadial, [a])),
    row(Op::Offset, &[CIRCLE], offs::ALG_OFFSET_CIRCLE_AXIAL, DISTANCE, runner!(plain offs::OffsetCircleAxial, [a])),
    row(Op::Offset, &[CIRCLE], offs::ALG_OFFSET_CIRCLE_RADIAL, DISTANCE, runner!(plain offs::OffsetCircleRadial, [a])),
    row(
        Op::Project,
        &[POINT, LINE],
        proj::ALG_PROJECT_POINT_LINE,
        NONE,
        runner!(measured proj::ProjectPointLine, [a, b]),
    ),
    row(
        Op::Project,
        &[POINT, PLANE],
        proj::ALG_PROJECT_POINT_PLANE,
        NONE,
        runner!(measured proj::ProjectPointPlane, [a, b]),
    ),
    row(
        Op::Project,
        &[LINE, PLANE],
        proj::ALG_PROJECT_LINE_PLANE,
        NONE,
        runner!(measured proj::ProjectLinePlane, [a, b]),
    ),
    row(
        Op::Project,
        &[CIRCLE, PLANE],
        proj::ALG_PROJECT_CIRCLE_PLANE,
        NONE,
        runner!(measured proj::ProjectCirclePlane, [a, b]),
    ),
    row(Op::Symmetry, &[LINE, LINE], mid::ALG_SYMMETRY_LINES, CROSSING, runner!(measured mid::SymmetryLines, [a, b])),
    row(
        Op::Symmetry,
        &[PLANE, PLANE],
        mid::ALG_SYMMETRY_PLANES,
        CROSSING,
        runner!(measured mid::SymmetryPlanes, [a, b]),
    ),
    row(
        Op::Symmetry,
        &[CIRCLE, CIRCLE],
        mid::ALG_SYMMETRY_CIRCLES,
        NONE,
        runner!(measured mid::SymmetryCircles, [a, b]),
    ),
];

/// The kind under which the table lists primitive `p` as input `at` of `op`.
fn normalised(op: Op, at: usize, p: Primitive) -> TableKind {
    match op {
        Op::Midpoint if LOCATED.contains(&p) => TableKind::Located,
        Op::Offset if at == 1 && DIRECTIONS.contains(&p) => TableKind::Direction,
        _ => TableKind::Is(p),
    }
}

/// The rows of `op` for features of these primitives, in the order given: none, one, or the
/// variants to choose from. Does not try the other order.
pub fn rows_for(op: Op, inputs: &[Primitive]) -> &'static [SupportRow] {
    let kinds: Vec<TableKind> = inputs.iter().enumerate().map(|(i, p)| normalised(op, i, *p)).collect();
    let key = (op, kinds.as_slice());
    let from = SUPPORT.partition_point(|r| (r.op, r.kinds) < key);
    let to = SUPPORT.partition_point(|r| (r.op, r.kinds) <= key);
    SUPPORT.get(from..to).unwrap_or(&[])
}

/// The row to run and whether it needs the two inputs swapped. `variant` is needed only where the
/// kinds leave more than one row ([`ConstructError::MissingParam`] without it); one that does not
/// go with the kinds is [`ConstructError::InvalidParams`].
pub fn lookup(op: Op, kinds: &[InputKind], variant: Option<&str>) -> Result<(&'static SupportRow, bool), OpsError> {
    let (least, most) = op.arity();
    if kinds.len() < least || kinds.len() > most {
        let expected = if kinds.len() < least { least } else { most };
        return Err(ConstructError::InputCount { expected, got: kinds.len() }.into());
    }
    let unsupported = || OpsError::UnsupportedPair { op, kinds: kinds.to_vec() };
    let mut inputs = Vec::with_capacity(kinds.len());
    for k in kinds {
        let InputKind::Feature(p) = k else { return Err(unsupported()) };
        inputs.push(*p);
    }
    let mut rows = rows_for(op, &inputs);
    let mut swapped = false;
    if rows.is_empty() && inputs.len() == 2 {
        inputs.swap(0, 1);
        rows = rows_for(op, &inputs);
        swapped = true;
        if rows.iter().any(|r| !r.symmetric) {
            return Err(unsupported());
        }
    }
    if rows.is_empty() {
        return Err(unsupported());
    }
    let row = match variant {
        None if rows.len() > 1 => return Err(ConstructError::MissingParam { name: PARAM_VARIANT }.into()),
        None => rows.first(),
        Some(v) => rows.iter().find(|r| r.algorithm_id().is_ok_and(|a| a.variant() == v)),
    };
    let row = row.ok_or(ConstructError::InvalidParams { field: PARAM_VARIANT })?;
    Ok((row, swapped))
}

/// The error of a call whose two inputs were swapped, with the input it names as the caller gave it.
fn turned(error: OpsError) -> OpsError {
    let other = |index: usize| if index < 2 { 1 - index } else { index };
    match error {
        OpsError::Construct { error: ConstructError::InvalidFeature { index: Some(i), code }, gap } => {
            OpsError::Construct { error: ConstructError::InvalidFeature { index: Some(other(i)), code }, gap }
        }
        OpsError::Construct { error: ConstructError::WrongInputKind { index, expected, got }, gap } => {
            OpsError::Construct { error: ConstructError::WrongInputKind { index: other(index), expected, got }, gap }
        }
        unchanged => unchanged,
    }
}

/// Runs `op` on `inputs`. This is what the commands call: [`Constructed::evaluation`] gives the
/// journal event for the commit, and a dry run drops it.
pub fn construct(
    op: Op,
    inputs: &[(ElementId, ElementGeom<'_>)],
    variant: Option<&str>,
    params: &ConstructParams,
) -> Result<Constructed, OpsError> {
    let kinds: Vec<InputKind> = inputs.iter().map(|(_, g)| g.kind()).collect();
    let (row, swapped) = lookup(op, &kinds, variant)?;
    row.check_params(params)?;
    let (mut ids, mut geoms): (Vec<_>, Vec<_>) = inputs.iter().cloned().unzip();
    if swapped {
        ids.reverse();
        geoms.reverse();
    }
    let (evaluation, diagnostics) = (row.run)(&ids, &geoms, params).map_err(|e| if swapped { turned(e) } else { e })?;
    Ok(Constructed { evaluation, diagnostics, swapped })
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

/// The direction of a line, or the normal of a plane or a circle, as it is stored.
fn stored_direction(geom: &ElementGeom<'_>) -> Option<V3> {
    let d = match geom {
        ElementGeom::Feature(FittedFeature::Line3 { d, .. }) => *d,
        ElementGeom::Feature(FittedFeature::Plane { n, .. } | FittedFeature::Circle3 { n, .. }) => *n,
        _ => return None,
    };
    normalize_direction(d).ok()
}

/// The directions of two features, turned so that the angle between them is at most `pi / 2`.
fn turned_together(inputs: &[(ElementId, ElementGeom<'_>)]) -> Option<(V3, V3)> {
    let [(_, a), (_, b)] = inputs else { return None };
    let (a, b) = (stored_direction(a)?, stored_direction(b)?);
    Some((a, if dot(a, b) < 0.0 { b.map(|x| -x) } else { b }))
}

/// Whether two features are so nearly square to each other that noise tells the acute angle from the
/// obtuse one ([`MIN_FROM_SQUARE`]).
fn nearly_square(inputs: &[(ElementId, ElementGeom<'_>)]) -> Result<bool, ConstructError> {
    let limit = numf::sin(MIN_FROM_SQUARE)?;
    Ok(turned_together(inputs).is_some_and(|(a, b)| dot(a, b) < limit))
}

/// `params` with the branch of the bisector that runs along `toward`. [`ConstructError::InvalidParams`]
/// (`toward`) when it is no direction, or does not tell the two apart by the sine of [`MIN_TOWARD`], as
/// one along the line in which two planes meet.
fn bisector_along(
    inputs: &[(ElementId, ElementGeom<'_>)],
    params: &ConstructParams,
    toward: V3,
) -> Result<ConstructParams, ConstructError> {
    let bad = || ConstructError::InvalidParams { field: PARAM_TOWARD };
    if params.values().any(|(name, ..)| name == mid::PARAM_BRANCH) {
        return Err(ConstructError::InvalidParams { field: mid::PARAM_BRANCH });
    }
    let t = unit_direction(toward).map_err(|_| bad())?;
    let (a, b) = turned_together(inputs).ok_or_else(bad)?;
    let acute = unit_direction([a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
    let obtuse = unit_direction([a[0] - b[0], a[1] - b[1], a[2] - b[2]]);
    let branch = if let (Ok(acute), Ok(obtuse)) = (acute, obtuse) {
        let more = dot(acute, t).abs() - dot(obtuse, t).abs();
        if more.abs() < numf::sin(MIN_TOWARD)? {
            return Err(bad());
        }
        // These are the directions of two lines, but the normals of two planes.
        let planes = matches!(inputs, [(_, ElementGeom::Feature(FittedFeature::Plane { .. })), ..]);
        if (more > 0.0) == planes {
            mid::BRANCH_OBTUSE
        } else {
            mid::BRANCH_ACUTE
        }
    } else {
        // Parallel: the algorithm says so.
        mid::BRANCH_ACUTE
    };
    params.clone().with(mid::PARAM_BRANCH, QuantityKind::Count, branch)
}

/// Refuses to move a line along itself: the result would be the same line. [`ConstructError::Undefined`]
/// for parallel ones, [`ConstructError::IllConditioned`] within the angular threshold of that.
fn check_moves(inputs: &[(ElementId, ElementGeom<'_>)], params: &ConstructParams) -> Result<(), ConstructError> {
    let Some((a, b)) = turned_together(inputs) else { return Ok(()) };
    let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let sine = numf::sqrt(dot(cross, cross))?;
    if sine == 0.0 {
        return Err(ConstructError::Undefined { reason: UndefinedReason::Parallel });
    }
    Condition::check(Measure::Angle, numf::atan2(sine, dot(a, b))?, params.angular_threshold())
}

/// Whether the stored direction of `geom` points away from `toward`. [`ConstructError::InvalidParams`]
/// (`toward`) when `toward` is no direction, or is so nearly square to the stored one that it names no
/// side ([`MIN_TOWARD`]).
pub(crate) fn points_away(geom: &ElementGeom<'_>, toward: V3) -> Result<bool, ConstructError> {
    let bad = || ConstructError::InvalidParams { field: PARAM_TOWARD };
    let u = stored_direction(geom).ok_or_else(bad)?;
    let t = unit_direction(toward).map_err(|_| bad())?;
    let cosine = dot(u, t);
    if cosine.abs() < numf::sin(MIN_TOWARD)? {
        return Err(bad());
    }
    Ok(cosine < 0.0)
}

/// `params` as seen from the other side: `distance` with the other sign, and the other branch.
fn from_the_other_side(params: &ConstructParams) -> Result<ConstructParams, ConstructError> {
    let mut out = ConstructParams::new(params.angular_threshold(), params.distance_threshold())?;
    for (name, kind, value) in params.values() {
        let value = match name {
            offs::PARAM_DISTANCE => -value,
            quad::PARAM_BRANCH if value == quad::BRANCH_FIRST => quad::BRANCH_SECOND,
            quad::PARAM_BRANCH if value == quad::BRANCH_SECOND => quad::BRANCH_FIRST,
            _ => value,
        };
        out = out.with(name, kind, value)?;
    }
    Ok(out)
}

/// [`construct`] for a caller who names the side: `distance` is positive toward `toward`, the first
/// branch is the one that a walk toward it meets first, and the signed distance of a projection is
/// positive on that side. Also returns whether the stored direction points the other way, so that the
/// algorithm got the opposite.
///
/// The angle between two features is halved by the bisector that runs along `toward`, or by the
/// `branch` that the caller names; not both. Features that are nearly square to each other
/// ([`MIN_FROM_SQUARE`]) need `toward`.
///
/// [`ConstructError::MissingParam`] (`toward`) without it, where a stored direction or the noise would
/// decide the result. A projection has the same result from both sides and does not need it; without it
/// [`Diagnostics::distance`] takes the place of the signed one.
/// [`ConstructError::InvalidParams`] (`toward`) where no direction decides anything, and
/// (`allow_intersecting`) for the symmetry of two features that are nearly square to each other.
/// Moving a line along itself is refused ([`ConstructError::Undefined`], `parallel`).
pub fn construct_toward(
    op: Op,
    inputs: &[(ElementId, ElementGeom<'_>)],
    variant: Option<&str>,
    params: &ConstructParams,
    toward: Option<V3>,
) -> Result<(Constructed, bool), OpsError> {
    let kinds: Vec<InputKind> = inputs.iter().map(|(_, g)| g.kind()).collect();
    let (row, swapped) = lookup(op, &kinds, variant)?;
    if let (Op::Bisect, Some(toward)) = (op, toward) {
        return Ok((construct(op, inputs, variant, &bisector_along(inputs, params, toward)?)?, false));
    }
    row.check_params(params)?;
    match op {
        Op::Bisect if nearly_square(inputs)? => {
            return Err(ConstructError::MissingParam { name: PARAM_TOWARD }.into());
        }
        Op::Symmetry if params.get(mid::PARAM_ALLOW_INTERSECTING, QuantityKind::Count) == Ok(1.0) => {
            if nearly_square(inputs)? {
                return Err(ConstructError::InvalidParams { field: mid::PARAM_ALLOW_INTERSECTING }.into());
            }
        }
        Op::Offset => check_moves(inputs, params)?,
        _ => {}
    }
    let away = match (row.direction_input(), toward) {
        (Some(_), None) if op != Op::Project => {
            return Err(ConstructError::MissingParam { name: PARAM_TOWARD }.into());
        }
        (_, None) => false,
        (None, Some(_)) => return Err(ConstructError::InvalidParams { field: PARAM_TOWARD }.into()),
        (Some(at), Some(toward)) => {
            let at = if swapped { 1 - at } else { at };
            let Some((_, geom)) = inputs.get(at) else {
                return Err(ConstructError::InvalidDecl { field: "inputs" }.into());
            };
            points_away(geom, toward)?
        }
    };
    if !away {
        let mut made = construct(op, inputs, variant, params)?;
        if toward.is_none() {
            made.diagnostics.distance = made.diagnostics.signed_distance.take().map(f64::abs);
        }
        return Ok((made, false));
    }
    let mut made = construct(op, inputs, variant, &from_the_other_side(params)?)?;
    made.diagnostics.signed_distance = made.diagnostics.signed_distance.map(|x| -x + 0.0);
    Ok((made, true))
}

/// The canonical bytes of the table (module documentation).
pub fn table_json() -> Vec<u8> {
    let slugs = |set: &[Primitive]| J::A(set.iter().map(|p| json::s(p.slug())).collect());
    let param = |p: &ParamSpec| {
        let choices = p.choices.iter().map(|(n, v)| J::O(vec![("name", json::s(n)), ("value", json::f(*v))])).collect();
        J::O(vec![
            ("choices", J::A(choices)),
            ("kind", json::s(p.kind.as_str())),
            ("name", json::s(p.name)),
            ("required", J::B(p.required)),
        ])
    };
    let rows = SUPPORT
        .iter()
        .map(|r| {
            J::O(vec![
                ("algorithm", json::s(r.algorithm)),
                ("command", json::s(r.op.command())),
                ("kinds", J::A(r.kinds.iter().map(|k| json::s(k.as_str())).collect())),
                ("op", json::s(r.op.as_str())),
                ("params", J::A(r.params.iter().map(param).collect())),
                ("symmetric", J::B(r.symmetric)),
            ])
        })
        .collect();
    json::write(&J::O(vec![
        ("format", json::s(TABLE_FORMAT)),
        ("kind_sets", J::O(vec![("direction", slugs(&DIRECTIONS)), ("located", slugs(&LOCATED))])),
        ("rows", J::A(rows)),
    ]))
}

/// SHA-256 of [`table_json`].
pub fn table_digest() -> Digest {
    sha256_digest(&table_json())
}

const fn length(name: &'static str) -> Field {
    Field::new(name, ValueType::Number, Some(QuantityKind::Length), false)
}

const fn vector(name: &'static str, kind: QuantityKind) -> Field {
    Field::new(name, ValueType::NumberArray, Some(kind), false)
}

const KIND: Field = Field::new("element.kind", ValueType::String, None, true);
const C: Field = vector("element.c", QuantityKind::Length);
const P: Field = vector("element.p", QuantityKind::Length);
const D: Field = vector("element.d", QuantityKind::Dimensionless);
const N: Field = vector("element.n", QuantityKind::Dimensionless);
const R: Field = length("element.r");
const A: Field = length("element.a");
const B: Field = length("element.b");
const ANGLE_OUT: Field = Field::new("diagnostics.angle", ValueType::Number, Some(QuantityKind::Angle), false);
const NORMAL_OUT: Field =
    Field::new("diagnostics.angle_to_normal", ValueType::Number, Some(QuantityKind::Angle), false);
const SKEW_OUT: Field = length("diagnostics.skew_distance");
const MARGIN_OUT: Field = length("diagnostics.tangency_margin");
const SIGNED_OUT: Field = length("diagnostics.signed_distance");
const DISTANCE_OUT: Field = length("diagnostics.distance");
const AXES_OUT: Field = length("diagnostics.axis_distance");

/// The data rows of the six commands, in the order of [`Op::ALL`]. A field of the element is there
/// if the kind of the result has it, and a parameter is required if every row of the operation
/// requires it: [`SUPPORT`] says which row takes what.
pub fn command_rows() -> Result<Vec<CommandRow>, RowError> {
    Op::ALL
        .into_iter()
        .map(|op| {
            let rows = || SUPPORT.iter().filter(move |r| r.op == op);
            let mut algorithms =
                rows().map(|r| r.algorithm_id()).collect::<Result<Vec<_>, _>>().map_err(|_| RowError::Algorithms)?;
            algorithms.sort();
            algorithms.dedup();

            let mut params: Vec<Field> = Vec::new();
            if rows().any(|r| rows().any(|q| q.kinds == r.kinds && q.algorithm != r.algorithm)) {
                params.push(Field::new(PARAM_VARIANT, ValueType::String, None, false));
            }
            for p in rows().flat_map(|r| r.params) {
                if params.iter().any(|f| f.name == p.name) {
                    continue;
                }
                // `toward` can take the place of the branch of a bisector ([`construct_toward`]).
                let required =
                    op != Op::Bisect && rows().all(|r| r.params.iter().any(|q| q.name == p.name && q.required));
                params.push(if p.choices.is_empty() {
                    Field::new(p.name, ValueType::Number, Some(p.kind), required)
                } else if p.choices == NO_YES {
                    Field::new(p.name, ValueType::Boolean, None, required)
                } else {
                    Field::new(p.name, ValueType::String, None, required)
                });
            }

            let result: &[Field] = match op {
                Op::Bisect => &[KIND, P, D, N, ANGLE_OUT, SKEW_OUT],
                Op::Intersect => &[KIND, C, P, D, N, R, A, B, ANGLE_OUT, NORMAL_OUT, SKEW_OUT, MARGIN_OUT],
                Op::Midpoint => &[KIND, C],
                Op::Offset => &[KIND, C, P, D, N, R],
                Op::Project => &[KIND, C, P, D, N, R, A, B, NORMAL_OUT, SIGNED_OUT, DISTANCE_OUT],
                Op::Symmetry => &[KIND, C, P, D, N, R, ANGLE_OUT, SKEW_OUT, AXES_OUT],
            };
            let command = CommandId::parse(op.command()).map_err(|_| RowError::Command)?;
            CommandRow::new(command, &algorithms, Determinism::D0, &params, result)
        })
        .collect()
}
