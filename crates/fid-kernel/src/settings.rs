//! The fits of `fid-fit` that need a setting which `fit-params@1` does not carry and which has no default: the trust
//! region of an inscribed fit, and the side of the material and the tolerances of a tangential one.
//!
//! Their parameters are `fit-settings@1`, canonical JSON (RFC 8785), shown wrapped:
//!
//! ```text
//! {"fit":<fit-params@1>,"schema":"fit-settings@1","settings":<settings>}
//!
//! inscribed        {"boundary_tol":<f>,"tr_fraction":<f>}
//! tangent line, tangent plane   {"outward":[<f>,<f>,<f>],"rock_tol":<f>,"side_tol":<f>}
//! tangent cylinder              {"rock_tol":<f>,"side":"inner","side_tol":<f>}      or "outer"
//! ```
//!
//! `fit` is the whole object of [`crate::params`], and `<f>` a number as there. Nothing is filled in. The number of
//! starts and the settings of the solver belong to the version of the algorithm (`tests/fixed.rs`).
//!
//! **A result without a proof** is given, and the member `optimum` of the answer says so, as the fit commands give it
//! with a flag beside it. Such are all free tangent cylinders: the proof of the minimax one stops at a hundredth of the
//! form, and the sums have none.

use fid_fit::contract::{encode as encode_result, Fit, FitError, FitParams, FitResult, Method, PointsView, Primitive};
use fid_fit::mic_cirsph::{MicCircle2Fit, MicParams, MicSphereFit};
use fid_fit::mic_cyl::MicCylinderFit;
use fid_fit::tan_cyl::{self, Side, TanCylinder, TanCylinderParams};
use fid_fit::tan_line::{self, TanLine, TanLineParams};
use fid_fit::tan_plane::{self, TanPlane, TanPlaneParams};
use fid_fit::tan_rock::{MaterialSide, TanVariant};
use fid_fit::{mic_cirsph, mic_cyl};
use fid_kci::kci::json::to_canonical;
use fid_kci::kci::sha256::sha256_digest;
use fid_kci::{AlgorithmFailure, AlgorithmId, InputArity, KernelAlgorithm, KernelCall, KernelError};

use crate::fits::{NOT_PROVEN, SEED_NOT_ACCEPTED, SEED_REQUIRED};
use crate::params::{self, invalid, number, object, text, vector, Reader, MALFORMED};
use crate::points;

/// Name and version of the encoding, its `schema` member.
pub const SCHEMA: &str = "fit-settings@1";
/// Between the parameters of the fit and the settings. The parameters cannot hold it: they have no such text.
const BETWEEN: &str = ",\"schema\":\"fit-settings@1\",\"settings\":";
/// Reason for settings of another kind of fit.
pub const OTHER_SETTINGS: &str = "settings";

/// What the fit takes beside its parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Settings {
    /// Of an inscribed fit: the region about the start, as a part of the radius, and how near its end counts as there,
    /// metres.
    Trust { tr_fraction: f64, boundary_tol: f64 },
    /// Of a tangent line or plane: the direction out of the material, and the tolerances in metres.
    Outward { outward: [f64; 3], side_tol: f64, rock_tol: f64 },
    /// Of a tangent cylinder: inside a bore or around a shaft, and the tolerances in metres.
    Round { side: Side, side_tol: f64, rock_tol: f64 },
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Inscribed(Primitive),
    Tangent(Primitive, TanVariant),
}

/// A registered fit with settings.
#[derive(Debug, Clone, Copy)]
pub struct SettingsAlgorithm {
    kind: Kind,
    seeded: bool,
}

const fn inscribed(p: Primitive) -> SettingsAlgorithm {
    SettingsAlgorithm { kind: Kind::Inscribed(p), seeded: true }
}

const fn tangent(p: Primitive, v: TanVariant, seeded: bool) -> SettingsAlgorithm {
    SettingsAlgorithm { kind: Kind::Tangent(p, v), seeded }
}

/// The registered fits with settings. Only the tangent line draws no random starts.
pub const SETTINGS_FITS: [SettingsAlgorithm; 12] = [
    inscribed(Primitive::Circle2),
    inscribed(Primitive::Sphere),
    inscribed(Primitive::Cylinder),
    tangent(Primitive::Line2, TanVariant::ExternalMinimax, false),
    tangent(Primitive::Line2, TanVariant::ConstrainedL1, false),
    tangent(Primitive::Line2, TanVariant::ConstrainedL2, false),
    tangent(Primitive::Plane, TanVariant::ExternalMinimax, true),
    tangent(Primitive::Plane, TanVariant::ConstrainedL1, true),
    tangent(Primitive::Plane, TanVariant::ConstrainedL2, true),
    tangent(Primitive::Cylinder, TanVariant::ExternalMinimax, true),
    tangent(Primitive::Cylinder, TanVariant::ConstrainedL1, true),
    tangent(Primitive::Cylinder, TanVariant::ConstrainedL2, true),
];

impl SettingsAlgorithm {
    /// The fitting method, which the parameters of a call do not repeat.
    pub fn method(&self) -> Method {
        match self.kind {
            Kind::Inscribed(_) => Method::MaximumInscribed,
            Kind::Tangent(..) => Method::Tangential,
        }
    }

    /// Whether the fit draws random starts and so takes a seed.
    pub fn seeded(&self) -> bool {
        self.seeded
    }

    /// The fit with these settings.
    pub fn with(&self, s: &Settings) -> Result<Box<dyn Fit>, KernelError> {
        self.make(s).map_err(|e| points::of_fit(&e))
    }

    #[allow(clippy::result_large_err)] // The error of `fid-fit`, for one call.
    fn make(&self, s: &Settings) -> Result<Box<dyn Fit>, FitError> {
        match (self.kind, *s) {
            (Kind::Inscribed(p), Settings::Trust { tr_fraction, boundary_tol }) => {
                let mic = MicParams::new(tr_fraction, boundary_tol);
                Ok(match p {
                    Primitive::Circle2 => Box::new(MicCircle2Fit { mic }),
                    Primitive::Sphere => Box::new(MicSphereFit { mic }),
                    _ => Box::new(MicCylinderFit { mic }),
                })
            }
            (Kind::Tangent(Primitive::Cylinder, v), Settings::Round { side, side_tol, rock_tol }) => {
                let starts = tan_cyl::DEFAULT_STARTS;
                let p = TanCylinderParams { variant: Some(v), side: Some(side), side_tol, rock_tol, starts };
                Ok(Box::new(TanCylinder::new(p)?))
            }
            (Kind::Tangent(Primitive::Plane, v), Settings::Outward { outward, side_tol, rock_tol }) => {
                let side = MaterialSide::outward(outward)?;
                Ok(Box::new(TanPlane::new(TanPlaneParams::new(Some(v), side, side_tol, rock_tol))?))
            }
            (Kind::Tangent(Primitive::Line2, v), Settings::Outward { outward, side_tol, rock_tol }) => {
                MaterialSide::outward(outward)?;
                Ok(Box::new(TanLine::new(TanLineParams { variant: Some(v), outward, side_tol, rock_tol })?))
            }
            _ => Err(FitError::InvalidParams { field: OTHER_SETTINGS }),
        }
    }

    fn check_seed(&self, seed: Option<u64>) -> Result<(), KernelError> {
        match (self.seeded, seed) {
            (true, None) => invalid(SEED_REQUIRED),
            (false, Some(_)) => invalid(SEED_NOT_ACCEPTED),
            _ => Ok(()),
        }
    }

    /// Whether the fit takes these at all: without points it refuses them, or else that there are no points.
    fn check(&self, params: &FitParams, settings: &Settings) -> Result<(), KernelError> {
        let none = PointsView::new(&[], None).map_err(|e| points::of_fit(&e))?;
        match self.with(settings)?.fit(&none, params, self.seeded.then_some(0)) {
            Err(FitError::InvalidParams { field }) => invalid(field),
            _ => Ok(()),
        }
    }

    /// The fit itself, and whether it may be a local optimum only.
    fn result(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        settings: &Settings,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), KernelError> {
        self.with(settings)?.fit_flagged(pts, params, seed).map_err(|e| points::of_fit(&e))
    }
}

/// The bytes of `params` and `settings`. `-0.0` is written as `+0.0`.
pub fn encode(params: &FitParams, settings: &Settings) -> Result<Vec<u8>, KernelError> {
    let settings = match settings {
        Settings::Trust { tr_fraction, boundary_tol } => {
            object(vec![("boundary_tol", number(*boundary_tol)), ("tr_fraction", number(*tr_fraction))])
        }
        Settings::Outward { outward, side_tol, rock_tol } => {
            object(vec![("outward", vector(outward)), ("rock_tol", number(*rock_tol)), ("side_tol", number(*side_tol))])
        }
        Settings::Round { side, side_tol, rock_tol } => {
            object(vec![("rock_tol", number(*rock_tol)), ("side", text(side.slug())), ("side_tol", number(*side_tol))])
        }
    };
    let settings = to_canonical(&settings).map_err(|e| KernelError::Algorithm(AlgorithmFailure { code: e.code() }))?;
    let mut out = b"{\"fit\":".to_vec();
    out.extend(params::encode(params)?);
    out.extend_from_slice(BETWEEN.as_bytes());
    out.extend(settings);
    out.push(b'}');
    Ok(out)
}

/// Reads `fit-settings@1` for a fit by `method`. The values of the settings are checked by the fit.
pub fn decode(bytes: &[u8], method: Method) -> Result<(FitParams, Settings), KernelError> {
    let mut r = Reader(bytes);
    r.expect("{\"fit\":")?;
    let Some(end) = r.0.windows(BETWEEN.len()).position(|w| w == BETWEEN.as_bytes()) else {
        return invalid(MALFORMED);
    };
    let (fit, rest) = r.0.split_at(end);
    let params = params::decode(fit, method)?;
    r = Reader(rest);
    r.expect(BETWEEN)?;
    let settings = if r.eat("{\"outward\":") {
        let outward = r.vector()?;
        let rock_tol = r.member(",", "rock_tol")?;
        Settings::Outward { outward, rock_tol, side_tol: r.member(",", "side_tol")? }
    } else if r.0.starts_with(b"{\"rock_tol\"") {
        let rock_tol = r.member("{", "rock_tol")?;
        let side = if r.eat(",\"side\":\"inner\"") {
            Side::Inner
        } else {
            r.expect(",\"side\":\"outer\"")?;
            Side::Outer
        };
        Settings::Round { side, rock_tol, side_tol: r.member(",", "side_tol")? }
    } else {
        let boundary_tol = r.member("{", "boundary_tol")?;
        Settings::Trust { boundary_tol, tr_fraction: r.member(",", "tr_fraction")? }
    };
    r.expect("}}")?;
    if !r.0.is_empty() {
        return invalid(MALFORMED);
    }
    Ok((params, settings))
}

impl KernelAlgorithm for SettingsAlgorithm {
    fn id(&self) -> AlgorithmId {
        match self.kind {
            Kind::Inscribed(Primitive::Cylinder) => mic_cyl::algorithm(),
            Kind::Inscribed(p) => {
                let [circle, sphere] = mic_cirsph::algorithm_ids();
                if p == Primitive::Circle2 {
                    circle
                } else {
                    sphere
                }
            }
            Kind::Tangent(Primitive::Cylinder, v) => tan_cyl::algorithm_id(v),
            Kind::Tangent(Primitive::Plane, v) => tan_plane::algorithm_id(v),
            Kind::Tangent(_, v) => tan_line::algorithm_id(v),
        }
    }

    fn input_arity(&self) -> InputArity {
        InputArity::exactly(1)
    }

    fn validate(&self, params: &[u8]) -> Result<(), KernelError> {
        let (params, settings) = decode(params, self.method())?;
        self.check(&params, &settings)
    }

    fn run(&self, params: &[u8], seed: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        self.answer(params, seed, inputs).map(|(output, _)| output)
    }

    fn answer(
        &self,
        params: &[u8],
        seed: Option<u64>,
        inputs: &[&[u8]],
    ) -> Result<(Vec<u8>, Option<&'static str>), KernelError> {
        self.check_seed(seed)?;
        let (params, settings) = decode(params, self.method())?;
        let [input] = inputs else {
            return Err(KernelError::InputArityMismatch { expected: self.input_arity(), got: inputs.len() });
        };
        let pts = points::decode(input)?;
        let (result, flag) = self.result(&pts.view()?, &params, &settings, seed)?;
        let output = encode_result(&result).map_err(|e| points::of_fit(&e))?;
        Ok((output, flag.then_some(NOT_PROVEN)))
    }
}

/// The call of fit `id` with typed arguments, refused as in [`crate::fits::call`], and for settings of another fit.
pub fn call(
    id: &AlgorithmId,
    pts: &PointsView<'_>,
    params: &FitParams,
    settings: &Settings,
    seed: Option<u64>,
) -> Result<KernelCall, KernelError> {
    let Some(fit) = SETTINGS_FITS.iter().find(|f| f.id() == *id) else {
        return Err(KernelError::UnknownAlgorithm(id.clone()));
    };
    if params.method != fit.method() {
        return invalid("method");
    }
    fit.check_seed(seed)?;
    let encoded = encode(params, settings)?;
    fit.check(params, settings)?;
    let input = points::encode(pts)?;
    let digest = sha256_digest(&input);
    Ok(KernelCall { algorithm: id.clone(), params: encoded, seed, inputs: vec![(input, digest)] })
}
