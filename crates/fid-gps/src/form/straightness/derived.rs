//! Straightness of a derived median line (spec node `GDT.FORM.STRAIGHT.DERIVED`): the diameter of the
//! smallest cylinder that contains the median line of a cylindrical feature, with the bonus of a
//! material condition.
//!
//! The chain's reduction step says how the median line is derived from the surface points, and the
//! registry of [`crate::loc::derive`] does it. The association after it is the line fitted to the
//! median line. The bonus is the one of [`crate::zone::matl::bonus`].
//!
//! `local_optimum_only` on the minimum-zone line says that its proven lower bound is more than 1 % below
//! the diameter. Without that flag the diameter is proven to within 1 % of the least one; how close it
//! was in tests is stated in `KRN.MZ.LIN.LINE3`.

use crate::dmt::{Operator, OperatorChain, OperatorKind, Param};
use crate::form::round::{hex, object};
use crate::form::steps::{check_fit, check_steps, unsupported, Step};
use crate::form::{canonical_zero, evaluate_form, FitProvider, FormAssociation, FormElement, FormError, FormPayload};
use crate::loc::derive::{
    DeriveError, DeriveFlag, DeriveRegistry, DeriveRequest, DerivedElement, ElementKind, FeatureKind,
};
use crate::zone::matl::{self, ActualSize, BonusRecord, MaterialCondition, MatlError};
use fid_canon::CValue;
use std::collections::BTreeSet;
use std::fmt;

/// The material condition on the tolerance, with what the bonus needs (metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    pub condition: MaterialCondition,
    pub kind: matl::FeatureKind,
    pub mmc_size_m: f64,
    pub lmc_size_m: f64,
    pub actual: ActualSize,
}

/// The stated tolerance (metres), and the material condition if there is one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    pub stated_m: f64,
    pub material: Option<Material>,
}

/// Errors of a derived-straightness evaluation. [`DerivedLineError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DerivedLineError {
    /// The feature is not a cylinder.
    NotACylinder { kind: FeatureKind },
    /// The median line could not be derived.
    Derive(DeriveError),
    /// The chain's reduction step derives something else.
    NotAMedianLine { kind: ElementKind },
    /// The chain, or the fit to the median line.
    Form(FormError),
    /// The stated tolerance or the material condition.
    Material(MatlError),
}

impl DerivedLineError {
    pub const fn code(&self) -> &'static str {
        match self {
            DerivedLineError::NotACylinder { .. } => "not_a_cylinder",
            DerivedLineError::Derive(e) => e.code(),
            DerivedLineError::NotAMedianLine { .. } => "not_a_median_line",
            DerivedLineError::Form(e) => e.code(),
            DerivedLineError::Material(e) => e.code(),
        }
    }
}

impl fmt::Display for DerivedLineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DerivedLineError::NotACylinder { kind } => write!(f, "not_a_cylinder{{{}}}", kind.as_str()),
            DerivedLineError::Derive(e) => e.fmt(f),
            DerivedLineError::NotAMedianLine { kind } => write!(f, "not_a_median_line{{{}}}", kind.as_str()),
            DerivedLineError::Form(e) => e.fmt(f),
            DerivedLineError::Material(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for DerivedLineError {}

impl From<FormError> for DerivedLineError {
    fn from(e: FormError) -> Self {
        DerivedLineError::Form(e)
    }
}

/// Result of a derived-straightness evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedLinePayload {
    /// The line fitted to the median line. Its value is the diameter of the cylinder about it, and its
    /// peak is the first point of the median line with the largest distance from it.
    pub form: FormPayload,
    /// Algorithm ID of the derivation.
    pub reduction: String,
    /// The derivation's own flags.
    pub derivation_flags: BTreeSet<DeriveFlag>,
    /// The median line (metres).
    pub median_line: Vec<[f64; 3]>,
    /// Stated tolerance (metres).
    pub stated_m: f64,
    /// The material condition as given, and the bonus from it.
    pub bonus: Option<(Material, BonusRecord)>,
}

impl DerivedLinePayload {
    /// The diameter of the cylinder (metres).
    pub const fn value_si(&self) -> f64 {
        self.form.value_si
    }

    /// The flags of the fit, the derivation and the bonus, sorted.
    pub fn flags(&self) -> BTreeSet<&'static str> {
        let form = self.form.flags.iter().map(|f| f.as_str());
        let derivation = self.derivation_flags.iter().map(|f| f.as_str());
        let bonus = self.bonus.iter().flat_map(|(_, b)| &b.flags).map(|f| f.as_str());
        form.chain(derivation).chain(bonus).collect()
    }

    fn bonus_value(&self) -> CValue {
        let Some((m, b)) = &self.bonus else { return CValue::Null };
        object([
            ("actual", hex(b.actual_m)),
            ("actual_def", CValue::Str(b.actual_def.clone())),
            ("bonus", hex(b.bonus_m)),
            ("condition", CValue::Str(m.condition.as_str().to_owned())),
            ("departure", hex(b.departure_m)),
            ("feature_kind", CValue::Str(m.kind.as_str().to_owned())),
            ("flags", CValue::Arr(b.flags.iter().map(|f| CValue::Str(f.as_str().to_owned())).collect())),
            ("lmc_size", hex(canonical_zero(m.lmc_size_m))),
            ("mmc_size", hex(canonical_zero(m.mmc_size_m))),
            ("total", hex(b.total_m)),
        ])
    }

    /// Everything, in canonical form: lengths as IEEE-754 bits.
    pub fn to_cvalue(&self) -> Result<CValue, FormError> {
        let point = |p: &[f64; 3]| CValue::Arr(p.iter().map(|&x| hex(x)).collect());
        Ok(object([
            ("bonus", self.bonus_value()),
            (
                "derivation_flags",
                CValue::Arr(self.derivation_flags.iter().map(|f| CValue::Str(f.as_str().to_owned())).collect()),
            ),
            ("flags", CValue::Arr(self.flags().into_iter().map(|f| CValue::Str(f.to_owned())).collect())),
            ("form", self.form.to_cvalue()?),
            ("median_line", CValue::Arr(self.median_line.iter().map(point).collect())),
            ("reduction", CValue::Str(self.reduction.clone())),
            ("stated", hex(self.stated_m)),
        ]))
    }
}

/// Evaluates the straightness of the median line of `request`'s points (metres) as `chain` says
/// (`REQ-GDT.FORM.STRAIGHT.DERIVED-001` to `-004`).
///
/// The reduction step's parameters are for the derivation to check. Those of the bonus,
/// `actual_size_def` (or `actual_size`) and `bonus_cap`, are accepted on any step, each once, and only
/// where there is a material condition, which is what reads them.
pub fn evaluate_derived_line(
    request: &DeriveRequest<'_>,
    chain: &OperatorChain,
    registry: &DeriveRegistry,
    krn: &dyn FitProvider,
    tolerance: &Tolerance,
) -> Result<DerivedLinePayload, DerivedLineError> {
    if request.feature_kind != FeatureKind::Cylinder {
        return Err(DerivedLineError::NotACylinder { kind: request.feature_kind });
    }
    let reduction = chain.steps().iter().find(|s| s.kind() == OperatorKind::Reduction);
    let reduction = reduction.ok_or(DerivedLineError::Derive(DeriveError::NoReductionInChain))?.alg().as_str();
    let steps: [Step<'_>; 8] = [
        (OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", None),
        (OperatorKind::Extraction, "syn.extract.all_points@0.1.0", None),
        (OperatorKind::Reduction, reduction, None),
        (OperatorKind::Association, "fit.line3.mz@1.0.0", Some(FormAssociation::MinimumZone)),
        (OperatorKind::Association, "syn.assoc.min_zone@0.1.0", Some(FormAssociation::MinimumZone)),
        (OperatorKind::Association, "fit.line3.ls@1.0.0", Some(FormAssociation::LeastSquares)),
        (OperatorKind::Association, "syn.assoc.least_squares@0.1.0", Some(FormAssociation::LeastSquares)),
        (OperatorKind::Evaluation, "syn.eval.zone_diameter@0.1.0", None),
    ];
    let of_bonus = |name: &str| matches!(name, "actual_size_def" | "actual_size" | "bonus_cap");
    let own = |s: &Operator, name: &str, _: &Param| {
        if of_bonus(name) {
            tolerance.material.is_some()
        } else {
            s.kind() == OperatorKind::Reduction
        }
    };
    let required = check_steps(chain, &steps, FormElement::Line3d.geometric_min_points(), own)?;
    // The bonus would take the last one it meets.
    for names in [&["actual_size_def", "actual_size"][..], &["bonus_cap"]] {
        let given = |s: &Operator| names.iter().filter(|n| s.params().contains_key(**n)).count();
        let mut count = 0;
        for s in chain.steps() {
            count += given(s);
            if count > 1 {
                return Err(unsupported(s).into());
            }
        }
    }
    if request.points.len() < required {
        return Err(FormError::TooFewPoints { required, given: request.points.len() }.into());
    }
    let stated_m = canonical_zero(tolerance.stated_m);
    let bonus = match tolerance.material {
        Some(m) => Some((
            m,
            matl::bonus(stated_m, m.mmc_size_m, m.lmc_size_m, m.kind, m.condition, m.actual, chain)
                .map_err(DerivedLineError::Material)?,
        )),
        None if stated_m.is_finite() && stated_m >= 0.0 => None,
        None => {
            return Err(DerivedLineError::Material(MatlError::BadMaterialInput { detail: "bad_stated_tolerance" }));
        }
    };
    let derived = registry.derive(request, chain).map_err(DerivedLineError::Derive)?;
    let DerivedElement::MedianLine(line) = derived.element() else {
        return Err(DerivedLineError::NotAMedianLine { kind: derived.element().kind() });
    };
    // `required` is about the surface points, and a chain may ask the form core for fewer.
    let least = FormElement::Line3d.geometric_min_points();
    if line.points().len() < least {
        return Err(FormError::TooFewPoints { required: least, given: line.points().len() }.into());
    }
    let form = evaluate_form(FormElement::Line3d, line.points(), chain, krn)?;
    check_fit(chain, &form)?;
    Ok(DerivedLinePayload {
        form,
        reduction: derived.alg().as_str().to_owned(),
        derivation_flags: derived.flags().clone(),
        median_line: line.points().to_vec(),
        stated_m,
        bonus,
    })
}
