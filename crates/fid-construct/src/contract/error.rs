//! The construction error model (REQ-KRN.CONS.DECL-003, REQ-KRN.CONS-002).
//!
//! # Pinned semantics: undefined versus ill-conditioned
//!
//! - [`ConstructError::Undefined`]: the result does not exist, or is not unique, for the
//!   exact inputs, whatever the thresholds. The decision uses exact tests only (a product,
//!   determinant or separation that is exactly zero; bitwise-equal inputs; a configuration
//!   with no real solution) and names the condition with an [`UndefinedReason`].
//! - [`ConstructError::IllConditioned`]: the result exists for the exact inputs, but the
//!   construction's condition measure (an angle or a distance separating the inputs from
//!   the degenerate configuration, or a dimensionless ratio) is below the threshold the
//!   caller set in `ConstructParams`. It carries the [`Condition`]: the measure, the
//!   measured value and the threshold, both finite. Orthonormality error has an upper limit, other measures have a minimum.
//!
//! - [`ConstructError::Mismatch`]: inputs that have to agree (be parallel, square, coaxial, in one
//!   plane or of one radius) differ by more than the threshold of the caller. It carries the
//!   [`Mismatch`]: what differs, by how much, and the threshold, with `value > threshold >= 0`,
//!   both finite. Here a threshold of zero asks for exact agreement.
//!
//! A construction tests `Undefined` before `IllConditioned`: when both apply it returns
//! `Undefined`. It also tests it before `Mismatch` where the undefined case can be told from the
//! inputs alone (two circles with one centre); what is only defined for inputs that agree, such as
//! the sides of a rectangle, comes after the `Mismatch` check. The only
//! way to build an `IllConditioned` error is [`Condition::check`], which applies the pinned
//! comparison against the limit (a value equal to the threshold passes). A
//! threshold of zero therefore refuses nothing beyond the exact `Undefined` cases.
//!
//! Every error is a whole result: [`super::Construction::evaluate`] returns
//! `Result<ConstructedElement, ConstructError>`, so no partial element travels with an
//! error.

use core::fmt;

use fid_fit::contract::Primitive;
use fid_num::NumError;

use super::geom::InputKind;
use super::id::Role;

macro_rules! code_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($(#[$vm])* $variant,)+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The stable wire string.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $s,)+
                }
            }
        }
    };
}

code_enum!(
    /// Why a construction is geometrically undefined (exact tests only).
    UndefinedReason {
        /// Directions are exactly parallel (for example parallel planes, a line parallel to a
        /// plane).
        Parallel => "parallel",
        /// Inputs that must be distinct coincide exactly.
        Coincident => "coincident",
        /// Inputs that must span a plane are exactly collinear.
        Collinear => "collinear",
        /// A direction or extent the construction needs has zero length.
        ZeroLength => "zero_length",
        /// The inputs have no common point (for example disjoint circles or spheres).
        NoIntersection => "no_intersection",
        /// Lines are skew and the caller selected the strict rule.
        Skew => "skew",
        /// The result would be of a kind the construction does not produce (for example a
        /// conic section other than a circle or ellipse).
        NotSupported => "not_supported",
        /// Inputs that must be parallel are not (for example for the distance between two planes).
        NotParallel => "not_parallel",
        /// The nominal geometry has no face with the ID that the call names.
        UnknownFace => "unknown_face",
        /// The nominal geometry has no edge with the ID that the call names.
        UnknownEdge => "unknown_edge",
        /// The edge or face has no geometry of its own to extract (for example an edge without a
        /// curve in space, or a face without a boundary).
        NoCurve => "no_curve",
        /// The cutting plane does not meet the surface.
        PlaneMissesSurface => "plane_misses_surface",
    }
);

code_enum!(
    /// What a condition measure measures, with its SI unit.
    Measure {
        /// An angle in radians.
        Angle => "angle",
        /// A distance in metres.
        Distance => "distance",
        /// A dimensionless ratio.
        Ratio => "ratio",
        Orthonormality => "orthonormality",
        /// The chordal tolerance in metres, against the chordal deviation that is still there at the
        /// deepest subdivision.
        ChordDepth => "chord_depth",
    }
);

impl Measure {
    /// The SI unit of the measure: `rad`, `m` or `1`.
    pub const fn unit(self) -> &'static str {
        match self {
            Measure::Angle => "rad",
            Measure::Distance | Measure::ChordDepth => "m",
            Measure::Ratio | Measure::Orthonormality => "1",
        }
    }
}

/// An ill-conditioning report: `measure` took `value` outside `threshold`. Built only by
/// [`Condition::check`], so both quantities are non-negative and finite; a zero value is
/// stored as `+0.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Condition {
    measure: Measure,
    value: f64,
    threshold: f64,
}

impl Condition {
    /// The pinned condition test. `value` is the construction's measured separation from
    /// the degenerate configuration, `threshold` the value from `ConstructParams`.
    ///
    /// 1. `value` or `threshold` NaN: [`ConstructError::Num`] (`NotANumber`); infinite:
    ///    [`ConstructError::Num`] (`Infinite`); negative: [`ConstructError::Num`] (`Domain`).
    /// 2. An orthonormality error above the limit or a conditioning measure below the minimum yields [`ConstructError::IllConditioned`].
    /// 3. Otherwise `Ok(())`.
    pub fn check(measure: Measure, value: f64, threshold: f64) -> Result<(), ConstructError> {
        const OP: &str = "construct.condition";
        for x in [value, threshold] {
            if x.is_nan() {
                return Err(ConstructError::Num(NumError::NotANumber { op: OP, index: None }));
            }
            if x.is_infinite() {
                return Err(ConstructError::Num(NumError::Infinite { op: OP, index: None }));
            }
            if x < 0.0 {
                return Err(ConstructError::Num(NumError::Domain { op: OP, detail: "negative_measure" }));
            }
        }
        let failed = if measure == Measure::Orthonormality { value > threshold } else { value < threshold };
        if failed {
            // `+ 0.0` turns a `-0.0` into `+0.0` and leaves every other value unchanged.
            return Err(ConstructError::IllConditioned(Condition { measure, value: value + 0.0, threshold }));
        }
        Ok(())
    }

    /// What was measured.
    pub fn measure(&self) -> Measure {
        self.measure
    }

    /// The measured value, in the measure's SI unit.
    pub fn value(&self) -> f64 {
        self.value
    }

    /// The threshold it violated, in the measure's SI unit.
    pub fn threshold(&self) -> f64 {
        self.threshold
    }
}

code_enum!(
    /// In what inputs differ that have to agree.
    Agreement {
        /// Directions that should be parallel: the angle between them.
        Parallel => "parallel",
        /// Directions that should be square to each other: the angle that is missing or too much.
        Square => "square",
        /// Features that should lie on one line or in one plane: the distance between them across it
        /// (with more than two, between the two furthest apart).
        Offset => "offset",
        /// The line through the centres of two circles, which should be parallel to their normals:
        /// the angle between it and the mean of these.
        Axis => "axis",
        /// Radii that should be equal: their difference.
        Radius => "radius",
        /// The end of an edge curve and the vertex that it should run to: the distance between them.
        EndVertex => "end_vertex",
    }
);

impl Agreement {
    /// The SI unit of the difference: `rad` or `m`.
    pub const fn unit(self) -> &'static str {
        match self {
            Agreement::Parallel | Agreement::Square | Agreement::Axis => "rad",
            Agreement::Offset | Agreement::Radius | Agreement::EndVertex => "m",
        }
    }
}

/// Inputs that have to agree and do not: `what` differs by `value`, above `threshold`. Built only by
/// [`Mismatch::check`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mismatch {
    what: Agreement,
    value: f64,
    threshold: f64,
}

impl Mismatch {
    /// The counterpart of [`Condition::check`]: `value > threshold` is refused with both numbers as
    /// they are. A number that is not finite, or negative, is [`ConstructError::Num`].
    pub fn check(what: Agreement, value: f64, threshold: f64) -> Result<(), ConstructError> {
        const OP: &str = "construct.mismatch";
        for x in [value, threshold] {
            if x.is_nan() {
                return Err(ConstructError::Num(NumError::NotANumber { op: OP, index: None }));
            }
            if x.is_infinite() {
                return Err(ConstructError::Num(NumError::Infinite { op: OP, index: None }));
            }
            if x < 0.0 {
                return Err(ConstructError::Num(NumError::Domain { op: OP, detail: "negative_measure" }));
            }
        }
        if value > threshold {
            return Err(ConstructError::Mismatch(Mismatch { what, value, threshold: threshold + 0.0 }));
        }
        Ok(())
    }

    /// What differs.
    pub fn what(&self) -> Agreement {
        self.what
    }

    /// By how much, in the SI unit of `what`.
    pub fn value(&self) -> f64 {
        self.value
    }

    /// The most that the caller allows.
    pub fn threshold(&self) -> f64 {
        self.threshold
    }
}

/// Why a construction, a declaration or a contract operation returned no result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConstructError {
    DuplicateMember {
        index: usize,
    },
    InvalidInput {
        face_id: [u8; 16],
    },
    Formula(crate::formula::Error),
    /// The result does not exist or is not unique for the exact inputs (module
    /// documentation).
    Undefined {
        reason: UndefinedReason,
    },
    /// The result exists but its condition measure is outside the configured threshold
    /// (module documentation).
    IllConditioned(Condition),
    /// Inputs that have to agree differ by more than the configured threshold (module
    /// documentation).
    Mismatch(Mismatch),
    /// Input `index` (declared order) has kind `got` where the construction needs
    /// `expected`.
    WrongInputKind {
        index: usize,
        expected: InputKind,
        got: InputKind,
    },
    /// `got` inputs were supplied where the declaration lists `expected`.
    InputCount {
        expected: usize,
        got: usize,
    },
    /// The construction asked for an element reference that its declaration does not list.
    UndeclaredInput {
        role: Role,
    },
    /// A declaration is malformed; `field` names the rule (for example `inputs.role`).
    InvalidDecl {
        field: &'static str,
    },
    /// A parameter is malformed or out of range; `field` names it.
    InvalidParams {
        field: &'static str,
    },
    /// The construction asked for a named parameter that `ConstructParams` does not hold, or
    /// holds with another quantity kind.
    MissingParam {
        name: &'static str,
    },
    /// An input or output feature is not a valid fitted feature (`code` is the
    /// `fid_fit::contract::FitError` code, for example `non_finite` or `invalid_direction`, or
    /// `not_canonical` from `ConstructedElement::restored`).
    InvalidFeature {
        index: Option<usize>,
        code: &'static str,
    },
    /// The least-squares fit of `primitive` inside a construction gave no result (`code` is the
    /// `fid_fit::contract::FitError` code, for example `collinear`).
    Fit {
        primitive: Primitive,
        code: &'static str,
    },
    /// The result would have more than `limit` points.
    TooMany {
        limit: usize,
    },
    /// The caller asked to stop, and there is no result.
    Cancelled,
    /// A numeric kernel error (non-finite value, domain error, ...).
    Num(NumError),
}

impl ConstructError {
    /// A stable machine-readable code.
    pub const fn code(&self) -> &'static str {
        match self {
            ConstructError::Undefined { .. } => "undefined",
            ConstructError::IllConditioned(_) => "ill_conditioned",
            ConstructError::Mismatch(_) => "mismatch",
            ConstructError::WrongInputKind { .. } => "wrong_input_kind",
            ConstructError::InputCount { .. } => "input_count",
            ConstructError::UndeclaredInput { .. } => "undeclared_input",
            ConstructError::InvalidDecl { .. } => "invalid_decl",
            ConstructError::InvalidParams { .. } => "invalid_params",
            ConstructError::MissingParam { .. } => "missing_param",
            ConstructError::InvalidFeature { .. } => "invalid_feature",
            ConstructError::Fit { .. } => "fit",
            ConstructError::DuplicateMember { .. } => "duplicate_member",
            ConstructError::InvalidInput { .. } => "invalid_input",
            ConstructError::Formula(e) => e.code(),
            ConstructError::TooMany { .. } => "too_many",
            ConstructError::Cancelled => "cancelled",
            ConstructError::Num(_) => "numeric",
        }
    }
}

impl fmt::Display for ConstructError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConstructError::Undefined { reason } => write!(f, "construct: undefined ({})", reason.as_str()),
            ConstructError::IllConditioned(c) => write!(
                f,
                "construct: ill-conditioned ({} {:e} {} {} threshold {:e})",
                c.measure.as_str(),
                c.value,
                c.measure.unit(),
                if c.measure == Measure::Orthonormality { "above" } else { "below" },
                c.threshold
            ),
            ConstructError::Mismatch(m) => write!(
                f,
                "construct: the inputs do not agree ({} {:e} {} above threshold {:e})",
                m.what.as_str(),
                m.value,
                m.what.unit(),
                m.threshold
            ),
            ConstructError::WrongInputKind { index, expected, got } => {
                write!(f, "construct: input {index} is {got}, expected {expected}")
            }
            ConstructError::InputCount { expected, got } => {
                write!(f, "construct: {got} inputs supplied, {expected} declared")
            }
            ConstructError::UndeclaredInput { role } => {
                write!(f, "construct: input with role {} is not declared", role.as_str())
            }
            ConstructError::InvalidDecl { field } => write!(f, "construct: invalid declaration ({field})"),
            ConstructError::InvalidParams { field } => write!(f, "construct: invalid parameter {field}"),
            ConstructError::MissingParam { name } => write!(f, "construct: missing parameter {name}"),
            ConstructError::InvalidFeature { index: Some(i), code } => {
                write!(f, "construct: input {i} is not a valid feature ({code})")
            }
            ConstructError::InvalidFeature { index: None, code } => {
                write!(f, "construct: output is not a valid feature ({code})")
            }
            ConstructError::Fit { primitive, code } => {
                write!(f, "construct: the fit of a {} gave no result ({code})", primitive.slug())
            }
            ConstructError::DuplicateMember { index } => {
                write!(f, "construct: member {index} is in the set twice: name each element once")
            }
            ConstructError::InvalidInput { face_id } => {
                f.write_str("construct: the CAD face ")?;
                for b in face_id {
                    write!(f, "{b:02x}")?;
                }
                f.write_str(
                    " cannot be used: its area or the numbers of its shape are not valid, or it is listed twice; import the CAD file again, or leave this face out",
                )
            }
            ConstructError::Formula(e) => {
                write!(f, "construct: the formula cannot be evaluated: {} ({})", e.says(), e.code())
            }
            ConstructError::TooMany { limit } => {
                write!(f, "construct: the result would have more than {limit} points")
            }
            ConstructError::Cancelled => f.write_str("construct: cancelled"),
            ConstructError::Num(e) => write!(f, "construct: {e}"),
        }
    }
}

impl core::error::Error for ConstructError {}

impl From<NumError> for ConstructError {
    fn from(e: NumError) -> Self {
        ConstructError::Num(e)
    }
}
