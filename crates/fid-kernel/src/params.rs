//! The canonical bytes of fit parameters, `fit-params@1`.
//!
//! Canonical JSON (RFC 8785: members sorted, no whitespace), shown wrapped:
//!
//! ```text
//! {"constraints":{"fixed_axis_direction":[<f>,<f>,<f>],"fixed_radius":<f>,
//!                 "near_axis_direction":[<f>,<f>,<f>],
//!                 "projection_plane":{"n":[<f>,<f>,<f>],"p":[<f>,<f>,<f>]}},
//!  "nlls":{"cond_limit":<f>,"lm_tau":<f>,"max_iter":"<u64>","method":"levenberg_marquardt",
//!          "rank_tol":<f>,"tol_cost":<f>,"tol_grad":<f>,"tol_step":<f>},
//!  "schema":"fit-params@1",
//!  "thresholds":{"cond_max":<f>,"eig_ratio_max":<f>,"min_coverage":<f>,
//!                "planarity_ratio_min":<f>,"rank_tol":<f>},
//!  "weights":"uniform"}
//! ```
//!
//! `<f>` is the bit pattern of an `f64` as a string of 16 lowercase hexadecimal digits, as in the
//! result ([`fid_fit::contract::encode`]); it is finite and not `-0.0`. Lengths are metres and
//! angles radians. Only the members of `constraints` may be absent, and `nlls.method` may also be
//! `gauss_newton`. The fitting method is not among the members, because the algorithm ID has it.
//! No registered fit takes weights, so `uniform` is the only value.

use fid_fit::contract::{Constraint, FitParams, Method, PointsView, Thresholds, Weights};
use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::{AlgorithmFailure, KernelError};
use fid_solv::nlls::{self, NllsConfig};

use crate::points::of_fit;

/// Name and version of the encoding, its `schema` member.
pub const SCHEMA: &str = "fit-params@1";
/// Reason for bytes that are not `fit-params@1`.
pub const MALFORMED: &str = "malformed_params";
/// Reason for a number that is `-0.0`.
pub const NEGATIVE_ZERO: &str = "negative_zero";

const GAUSS_NEWTON: &str = "gauss_newton";
const LEVENBERG_MARQUARDT: &str = "levenberg_marquardt";

pub(crate) fn invalid<T>(reason: &'static str) -> Result<T, KernelError> {
    Err(KernelError::InvalidParams { reason })
}

pub(crate) fn text(s: &str) -> Json {
    Json::Str(s.to_owned())
}

pub(crate) fn number(x: f64) -> Json {
    Json::Str(format!("{:016x}", (x + 0.0).to_bits()))
}

pub(crate) fn vector(v: &[f64; 3]) -> Json {
    Json::Arr(v.iter().map(|x| number(*x)).collect())
}

pub(crate) fn object(members: Vec<(&str, Json)>) -> Json {
    Json::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The bytes of `params`, which must be valid ([`FitParams::validate`]) and without weights. The
/// method is left out: [`crate::fits::call`] checks it against the algorithm. `-0.0` is written
/// as `+0.0`.
pub fn encode(params: &FitParams) -> Result<Vec<u8>, KernelError> {
    let FitParams { method: _, constraints: given, thresholds, weights, nlls } = params;
    if *weights != Weights::Uniform {
        return invalid("weights");
    }
    check(params)?;
    let mut constraints = Vec::new();
    for c in given {
        constraints.push(match c {
            Constraint::FixedAxisDirection(d) => ("fixed_axis_direction", vector(d)),
            Constraint::FixedRadius(r) => ("fixed_radius", number(*r)),
            Constraint::NearAxisDirection(d) => ("near_axis_direction", vector(d)),
            Constraint::ProjectionPlane { p, n } => {
                ("projection_plane", object(vec![("n", vector(n)), ("p", vector(p))]))
            }
        });
    }
    let NllsConfig { method, max_iter, tol_grad, tol_step, tol_cost, cond_limit, rank_tol, lm_tau } = nlls;
    let Thresholds { rank_tol: rank, min_coverage, eig_ratio_max, planarity_ratio_min, cond_max } = thresholds;
    let method = match method {
        nlls::Method::GaussNewton => GAUSS_NEWTON,
        nlls::Method::LevenbergMarquardt => LEVENBERG_MARQUARDT,
    };
    let doc = object(vec![
        ("constraints", object(constraints)),
        (
            "nlls",
            object(vec![
                ("cond_limit", number(*cond_limit)),
                ("lm_tau", number(*lm_tau)),
                ("max_iter", text(&max_iter.to_string())),
                ("method", text(method)),
                ("rank_tol", number(*rank_tol)),
                ("tol_cost", number(*tol_cost)),
                ("tol_grad", number(*tol_grad)),
                ("tol_step", number(*tol_step)),
            ]),
        ),
        ("schema", text(SCHEMA)),
        (
            "thresholds",
            object(vec![
                ("cond_max", number(*cond_max)),
                ("eig_ratio_max", number(*eig_ratio_max)),
                ("min_coverage", number(*min_coverage)),
                ("planarity_ratio_min", number(*planarity_ratio_min)),
                ("rank_tol", number(*rank)),
            ]),
        ),
        ("weights", text("uniform")),
    ]);
    to_canonical(&doc).map_err(|e| KernelError::Algorithm(AlgorithmFailure { code: e.code() }))
}

/// The contract's own checks. Without weights they do not depend on the points.
fn check(params: &FitParams) -> Result<(), KernelError> {
    let none = PointsView::new(&[], None).map_err(|e| of_fit(&e))?;
    params.validate(&none).map_err(|e| of_fit(&e))
}

/// Reads the bytes from left to right. There is one way to write a value, so no general JSON
/// reader is needed.
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    pub(crate) fn eat(&mut self, literal: &str) -> bool {
        match self.0.strip_prefix(literal.as_bytes()) {
            Some(rest) => {
                self.0 = rest;
                true
            }
            None => false,
        }
    }

    pub(crate) fn expect(&mut self, literal: &str) -> Result<(), KernelError> {
        if self.eat(literal) {
            Ok(())
        } else {
            invalid(MALFORMED)
        }
    }

    /// The characters up to the next quotation mark, which is left in place.
    fn word(&mut self) -> Result<&'a [u8], KernelError> {
        let Some(end) = self.0.iter().position(|&c| c == b'"') else {
            return invalid(MALFORMED);
        };
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Ok(word)
    }

    /// A quoted number in the hexadecimal form.
    fn number(&mut self) -> Result<f64, KernelError> {
        self.expect("\"")?;
        let word = self.word()?;
        if word.len() != 16 {
            return invalid(MALFORMED);
        }
        let mut bits = 0u64;
        for &c in word {
            let digit = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                _ => return invalid(MALFORMED),
            };
            bits = (bits << 4) | u64::from(digit);
        }
        self.expect("\"")?;
        let x = f64::from_bits(bits);
        if x == 0.0 && x.is_sign_negative() {
            return invalid(NEGATIVE_ZERO);
        }
        Ok(x)
    }

    /// `"name":<f>`, after `before`.
    pub(crate) fn member(&mut self, before: &str, name: &str) -> Result<f64, KernelError> {
        self.expect(before)?;
        self.expect("\"")?;
        self.expect(name)?;
        self.expect("\":")?;
        self.number()
    }

    pub(crate) fn vector(&mut self) -> Result<[f64; 3], KernelError> {
        self.expect("[")?;
        let x = self.number()?;
        self.expect(",")?;
        let y = self.number()?;
        self.expect(",")?;
        let z = self.number()?;
        self.expect("]")?;
        Ok([x, y, z])
    }

    /// A quoted `usize` in decimal digits without leading zeros.
    fn count(&mut self) -> Result<usize, KernelError> {
        self.expect("\"")?;
        let word = self.word()?;
        self.expect("\"")?;
        let digits = !word.is_empty() && word.iter().all(u8::is_ascii_digit) && (word.len() == 1 || word[0] != b'0');
        let value = core::str::from_utf8(word).ok().filter(|_| digits).and_then(|s| s.parse().ok());
        value.map_or_else(|| invalid(MALFORMED), Ok)
    }

    fn constraints(&mut self) -> Result<Vec<Constraint>, KernelError> {
        let mut out = Vec::new();
        self.expect("{")?;
        if self.eat("\"fixed_axis_direction\":") {
            out.push(Constraint::FixedAxisDirection(self.vector()?));
        }
        for name in ["\"fixed_radius\":", "\"near_axis_direction\":", "\"projection_plane\":"] {
            let rest = self.0;
            if !out.is_empty() && !self.eat(",") {
                break;
            }
            if !self.eat(name) {
                self.0 = rest;
            } else if name.starts_with("\"fixed") {
                out.push(Constraint::FixedRadius(self.number()?));
            } else if name.starts_with("\"near") {
                out.push(Constraint::NearAxisDirection(self.vector()?));
            } else {
                self.expect("{\"n\":")?;
                let n = self.vector()?;
                self.expect(",\"p\":")?;
                let p = self.vector()?;
                self.expect("}")?;
                out.push(Constraint::ProjectionPlane { p, n });
            }
        }
        self.expect("}")?;
        Ok(out)
    }
}

/// Reads `fit-params@1` for a fit by `method` and checks the values.
pub fn decode(bytes: &[u8], method: Method) -> Result<FitParams, KernelError> {
    // Every field is named here and in `encode`. So a field that is added to one of the three
    // types breaks the build and does not get a default in bytes of this version.
    let mut r = Reader(bytes);
    r.expect("{\"constraints\":")?;
    let constraints = r.constraints()?;
    let cond_limit = r.member(",\"nlls\":{", "cond_limit")?;
    let lm_tau = r.member(",", "lm_tau")?;
    r.expect(",\"max_iter\":")?;
    let max_iter = r.count()?;
    r.expect(",\"method\":\"")?;
    let solver = match r.word()? {
        w if w == GAUSS_NEWTON.as_bytes() => nlls::Method::GaussNewton,
        w if w == LEVENBERG_MARQUARDT.as_bytes() => nlls::Method::LevenbergMarquardt,
        _ => return invalid(MALFORMED),
    };
    let rank_tol = r.member("\",", "rank_tol")?;
    let tol_cost = r.member(",", "tol_cost")?;
    let tol_grad = r.member(",", "tol_grad")?;
    let tol_step = r.member(",", "tol_step")?;
    let nlls = NllsConfig { method: solver, max_iter, tol_grad, tol_step, tol_cost, cond_limit, rank_tol, lm_tau };
    r.expect("},\"schema\":\"")?;
    r.expect(SCHEMA)?;
    let cond_max = r.member("\",\"thresholds\":{", "cond_max")?;
    let eig_ratio_max = r.member(",", "eig_ratio_max")?;
    let min_coverage = r.member(",", "min_coverage")?;
    let planarity_ratio_min = r.member(",", "planarity_ratio_min")?;
    let rank_tol = r.member(",", "rank_tol")?;
    let thresholds = Thresholds { rank_tol, min_coverage, eig_ratio_max, planarity_ratio_min, cond_max };
    r.expect("},\"weights\":\"uniform\"}")?;
    if !r.0.is_empty() {
        return invalid(MALFORMED);
    }
    let params = FitParams { method, constraints, thresholds, weights: Weights::Uniform, nlls };
    check(&params)?;
    Ok(params)
}
