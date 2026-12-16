//! Least-squares fits through the centres of features, as a bolt circle through its holes. Spec node
//! `KRN.CONS.ELEM.FITC`, algorithm `construct.fit_centres.ls@1.0.0`.
//!
//! # Rules
//!
//! 1. The inputs are a list of two or more different features. Each gives one point, in the order of
//!    the list: its centre, or the apex of a cone or a paraboloid ([`feature_location`]). A feature
//!    without one, as a plane or a cylinder, is [`ConstructError::WrongInputKind`] with its index.
//! 2. The named parameter `primitive` says what goes through the points ([`TARGETS`]).
//! 3. The fit is the one of `fid-fit` with its default parameters and no weights. It sees the points as
//!    they are, so its result is that of a direct call, bit for bit, apart from the sign of a zero.
//! 4. Fewer points than the primitive needs are [`ConstructError::InputCount`]. Another refusal of the
//!    fit is [`ConstructError::Fit`], and [`FitCentresError`] has it in full.
//! 5. The two general thresholds of [`ConstructParams`] are not read.
//!
//! The order of the list is that of the residuals. It also changes the rounding of the result, and with it
//! the digest: by less than 1e-12 m for a bolt circle, more where the points hardly decide the feature.

use fid_fit::contract::{Fit, FitError, FitParams, FitResult, Method, PointsView, Primitive, V3};
use fid_fit::{ls_lin, ls_rnd};
use fid_types::{CommandId, Determinism};

use crate::contract::{
    CommandRow, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, Declared,
    DependencyDecl, ElementGeom, ElementId, Field, InputKind, Inputs, QuantityKind, Role, RowError, ValueType,
};
use crate::ops_mid::feature_location;

/// The algorithm.
pub const ALG_FIT_CENTRES: &str = "construct.fit_centres.ls@1.0.0";
/// The command, which is also the type of its event.
pub const CMD_FIT_CENTRES: &str = "construct.fit_centres@1";
/// The role of every input.
pub const ROLE: &str = "centre";
/// The named parameter that says what is fitted: a number of [`TARGETS`].
pub const PARAM_PRIMITIVE: &str = "primitive";
/// What can be fitted, with the number that stands for it in [`ConstructParams`]. A line or a circle in
/// a plane of its own is not among them: no construction takes one further.
pub const TARGETS: [(Primitive, f64); 4] =
    [(Primitive::Circle3, 0.0), (Primitive::Line3, 1.0), (Primitive::Plane, 2.0), (Primitive::Sphere, 3.0)];

/// Why there is no fit.
#[derive(Debug, Clone, PartialEq)]
pub struct FitCentresError {
    pub error: ConstructError,
    /// What the fit said, when `error` is [`ConstructError::Fit`].
    pub fit: Option<Box<FitError>>,
}

impl From<ConstructError> for FitCentresError {
    fn from(error: ConstructError) -> Self {
        Self { error, fit: None }
    }
}

/// The fit of `p` and its parameters, `None` when it is not one of [`TARGETS`].
pub fn inner(p: Primitive) -> Option<(&'static dyn Fit, FitParams)> {
    match p {
        Primitive::Circle3 => Some((&ls_rnd::Circle3Ls, ls_rnd::default_params())),
        Primitive::Line3 => Some((&ls_lin::Line3Ls, FitParams::new(Method::LeastSquares))),
        Primitive::Plane => Some((&ls_lin::PlaneLs, FitParams::new(Method::LeastSquares))),
        Primitive::Sphere => Some((&ls_rnd::SphereLs, ls_rnd::default_params())),
        _ => None,
    }
}

/// A fit through the centres of features (module documentation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitCentres {
    declared: Declared,
}

impl FitCentres {
    /// Declares the features in the order of their points. [`ConstructError::InvalidDecl`] when one of
    /// them is there twice: it would count twice in the fit.
    pub fn new(features: &[ElementId]) -> Result<Self, ConstructError> {
        let algorithm = ConstructAlgorithmId::parse(ALG_FIT_CENTRES)?;
        Ok(Self { declared: Declared::list(algorithm, Role::new(ROLE)?, features)? })
    }

    /// The fitted feature, and the whole result of the fit with its residuals.
    pub fn evaluate_with_fit(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, FitResult), FitCentresError> {
        if params.values().any(|(name, ..)| name != PARAM_PRIMITIVE) {
            return Err(ConstructError::InvalidParams { field: "values" }.into());
        }
        let number = params.get(PARAM_PRIMITIVE, QuantityKind::Count)?;
        let target = TARGETS.iter().find(|t| t.1 == number).map(|t| t.0);
        let Some((target, (fit, fit_params))) = target.and_then(|t| inner(t).map(|i| (t, i))) else {
            return Err(ConstructError::InvalidParams { field: PARAM_PRIMITIVE }.into());
        };

        let mut xyz: Vec<f64> = Vec::new();
        for (index, (_, geom)) in inputs.iter().enumerate() {
            xyz.extend(location(geom).ok_or_else(|| ConstructError::WrongInputKind {
                index,
                expected: InputKind::Feature(Primitive::Point),
                got: geom.kind(),
            })?);
        }
        let (got, expected) = (inputs.len(), target.requirement().min_points);
        if got < expected {
            return Err(ConstructError::InputCount { expected, got }.into());
        }
        let refused = |e: FitError| FitCentresError {
            error: ConstructError::Fit { primitive: target, code: e.code() },
            fit: Some(Box::new(e)),
        };
        let points = PointsView::new(&xyz, None).map_err(refused)?;
        let result = fit.fit(&points, &fit_params, None).map_err(refused)?;
        Ok((ConstructedElement::restored(&result.feature)?, result))
    }
}

fn location(geom: &ElementGeom<'_>) -> Option<V3> {
    match geom {
        ElementGeom::Feature(f) => feature_location(f),
        _ => None,
    }
}

impl Construction for FitCentres {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_fit(inputs, params).map(|(element, _)| element).map_err(|e| e.error)
    }
}

/// The data row of the command.
pub fn command_row() -> Result<CommandRow, RowError> {
    let number = |name, kind| Field::new(name, ValueType::Number, Some(kind), false);
    let numbers = |name, kind| Field::new(name, ValueType::NumberArray, Some(kind), false);
    CommandRow::new(
        CommandId::parse(CMD_FIT_CENTRES).map_err(|_| RowError::Command)?,
        &[ConstructAlgorithmId::parse(ALG_FIT_CENTRES).map_err(|_| RowError::Algorithms)?],
        Determinism::D0,
        &[Field::new(PARAM_PRIMITIVE, ValueType::String, None, true)],
        &[
            Field::new("element.kind", ValueType::String, None, true),
            numbers("element.c", QuantityKind::Length),
            numbers("element.p", QuantityKind::Length),
            numbers("element.d", QuantityKind::Dimensionless),
            numbers("element.n", QuantityKind::Dimensionless),
            number("element.r", QuantityKind::Length),
            numbers("fit.residuals", QuantityKind::Length),
        ],
    )
}

/// Whether a feature of this kind has a point for the fit.
pub fn has_centre(p: Primitive) -> bool {
    crate::ops_table::LOCATED.contains(&p)
}
