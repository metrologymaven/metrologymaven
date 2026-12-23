//! Whether the answer of a fit is proven to be the best one, in words: one rule for whoever gives an answer on
//! (`fid-kernel` and the fit commands).
//!
//! 1. A fit marked `local_optimum_only` is not proven.
//! 2. The least-squares point, line and plane have a formula: proven. Every other least-squares fit is a
//!    search from a few starts, whose agreement is evidence and no proof: not proven.
//! 3. A tangential fit is as its [`Optimality`](crate::tan_plane::Optimality) says; `strict_local` is not proven.
//! 4. A zone or an envelope without a certificate is exact or has a formula: proven. With one it is proven
//!    when its `gap` is at most [`REL`] of the spread of the residuals, or [`ABS`], whichever is larger.
//!    A minimum-zone cone, ellipse, slot, rectangle or curve lacks one only when it is perfect to rounding,
//!    so without one a zone wider than [`ABS`] is not proven.
//! 5. Some proofs are about a region and no more: an inscribed fit has its trust region, the minimum-zone
//!    sphere a cube of one radius, a tangential cylinder of a given direction half a radius, all about the
//!    least-squares feature, and the circumscribed cylinder the axes that still go through the feature
//!    (`mcc_cyl`, rule 14). Farther away there can be a better answer: a keyhole has a larger circle in its
//!    other part, and a short part fits into a smaller cylinder that lies across it. The words say so.

use crate::contract::{FitParams, FitResult};

/// Largest gap of a proven result, as a part of the spread of the residuals.
pub const REL: f64 = 1e-4;
/// The same in metres, for parts whose form is a matter of rounding.
pub const ABS: f64 = 1e-10;

/// Nothing is better by more than a user would see.
pub const PROVEN: &str = "proven to be the best one";
/// The same, among the answers near the least-squares feature.
pub const PROVEN_NEAR: &str = "proven to be the best one within the searched region";
pub const NOT_PROVEN: &str = "not proven to be the best one";

/// The zones without a formula: they lack a certificate only when there is no form.
const SEARCHED: [&str; 5] = ["cone", "curve2d", "ellipse", "rectangle", "slot"];

/// What the rule looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Claim<'a> {
    /// The feature and the method segment of the algorithm ID, such as `cylinder` and `tan_l1`.
    pub feature: &'a str,
    pub method: &'a str,
    pub local_optimum_only: bool,
    /// Of a tangential fit: its optimality is `strict_local`.
    pub strict_local: bool,
    /// The gap of the certificate, metres; `None` without a certificate.
    pub gap: Option<f64>,
    /// The largest residual less the smallest, metres.
    pub spread: f64,
    /// Of a zone: its width, metres.
    pub width: f64,
    /// The direction of the axis was given.
    pub held: bool,
    /// About where the axis points was given, and nothing farther away was looked at.
    pub near: bool,
}

/// The words for an answer.
pub fn words(c: &Claim<'_>) -> &'static str {
    let tangential = c.method.starts_with("tan_");
    let proven = if c.local_optimum_only {
        false
    } else if c.method == "ls" {
        matches!(c.feature, "point" | "line2" | "line3" | "plane")
    } else if tangential {
        !c.strict_local
    } else {
        match c.gap {
            None => !(c.method == "mz" && SEARCHED.contains(&c.feature)) || c.width <= ABS,
            Some(gap) => gap <= ABS || gap <= REL * c.spread,
        }
    };
    let near = match c.method {
        "mi" => true,
        "mz" => c.feature == "sphere" || c.near,
        "mc" => c.feature == "cylinder" && !c.held,
        _ => tangential && c.feature == "cylinder" && c.held,
    };
    match (proven, near) {
        (false, _) => NOT_PROVEN,
        (true, false) => PROVEN,
        (true, true) => PROVEN_NEAR,
    }
}

/// The words for the result `r` of a fit with `params`.
pub fn of(r: &FitResult, params: &FitParams, local_optimum_only: bool, strict_local: bool) -> &'static str {
    words(&Claim {
        feature: &r.algorithm.feature,
        method: &r.algorithm.method,
        local_optimum_only,
        strict_local,
        gap: r.certificate.as_ref().map(|c| c.gap),
        spread: r.stats.max - r.stats.min,
        width: r.stats.zone_width(r.feature.primitive()),
        held: params.fixed_axis_direction().is_some(),
        near: params.near_axis_direction().is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim<'a>(feature: &'a str, method: &'a str) -> Claim<'a> {
        let (gap, spread) = (None, 2e-5);
        Claim {
            feature,
            method,
            local_optimum_only: false,
            strict_local: false,
            gap,
            spread,
            width: 2e-5,
            held: false,
            near: false,
        }
    }

    #[test]
    fn only_what_is_proven_is_called_so() {
        assert_eq!(words(&claim("plane", "ls")), PROVEN);
        for f in ["circle2", "cylinder", "cone", "ellipse"] {
            assert_eq!(words(&claim(f, "ls")), NOT_PROVEN);
        }
        // One per cent of the form, 0.2 um, is not what a user takes for proven.
        for (f, m, best) in
            [("cylinder", "mz", PROVEN), ("cylinder", "mi", PROVEN_NEAR), ("cylinder", "mc", PROVEN_NEAR)]
        {
            let with = |gap| Claim { gap: Some(gap), ..claim(f, m) };
            assert_eq!(
                [words(&with(2e-9)), words(&with(2e-7)), words(&with(f64::NAN))],
                [best, NOT_PROVEN, NOT_PROVEN]
            );
            // A tenth of a nanometre is, whatever the form.
            assert_eq!(words(&Claim { spread: 0.0, ..with(1e-10) }), best);
            assert_eq!(words(&Claim { local_optimum_only: true, ..with(0.0) }), NOT_PROVEN);
        }
        assert_eq!([words(&claim("line3", "mz")), words(&claim("circle2", "mc"))], [PROVEN; 2]);
        for f in SEARCHED {
            assert_eq!(
                [words(&claim(f, "mz")), words(&Claim { width: 1e-11, ..claim(f, "mz") })],
                [NOT_PROVEN, PROVEN]
            );
        }
        let tangent = |f, held, strict_local| words(&Claim { held, strict_local, ..claim(f, "tan_l2") });
        assert_eq!([tangent("cylinder", true, false), tangent("cylinder", true, true)], [PROVEN_NEAR, NOT_PROVEN]);
        assert_eq!([tangent("plane", true, false), tangent("plane", false, true)], [PROVEN, NOT_PROVEN]);
    }
}
