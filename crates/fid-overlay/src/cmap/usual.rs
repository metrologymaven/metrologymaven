//! The colour scale of a deviation field that nobody has given one: the same distance on both sides of
//! zero, in steps of one size around a neutral middle. And the same kind of scale for a limit and a number
//! of steps that a person has chosen.
use super::spec::{Input, Mode, Palette, Style};
use fid_geo_frame::units::LengthUnit;

/// The numbers of colours that such a scale can have.
pub const STEPS: [usize; 2] = [5, 9];
/// Of a hundred values this many lie within the scale, before it is rounded up to a plain number.
const WITHIN: usize = 99;
/// The scale of a field in which nothing is off by more than this: a micrometre.
const LEAST_M: f64 = 1e-6;
/// The scale of a field without values.
const NONE_M: f64 = 1e-4;
/// The largest limit, metres.
pub const LARGEST_M: f64 = 1000.;

/// The limit of a scale for these deviations in metres: 1, 2 or 5 times a power of ten, and at least as
/// large as 99 of 100 of them. A few points far off do not take the colours from the rest.
pub fn limit_for(values: &[f64]) -> f64 {
    let mut off: Vec<f64> = values.iter().filter(|v| v.is_finite()).map(|v| v.abs()).collect();
    // The number of values that the scale holds: of a few all.
    let Some(at) = (off.len() * WITHIN).div_ceil(100).checked_sub(1) else { return NONE_M };
    let usual = *off.select_nth_unstable_by(at, f64::total_cmp).1;
    // Written out, so that every system finds the same step.
    [-6, -5, -4, -3, -2, -1, 0, 1, 2]
        .into_iter()
        .flat_map(|power| [1_u32, 2, 5].map(|digit| format!("{digit}e{power}")))
        .filter_map(|step| step.parse::<f64>().ok())
        .find(|step| *step >= usual && *step >= LEAST_M)
        .unwrap_or(LARGEST_M)
}

/// A length in metres as a decimal without an exponent and without a rounding of the last bit.
fn decimal(m: f64) -> String {
    let text = format!("{m:.12}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if matches!(text, "-0" | "") {
        return "0".into();
    }
    text.into()
}

/// A scale from `-limit_m` to `limit_m` with this many colours. None for a limit or a number that no scale has.
pub fn symmetric(limit_m: f64, steps: usize, display_unit: LengthUnit) -> Option<Input> {
    // Finer than this the edges would fall together as decimals.
    if !(1e-10..=LARGEST_M).contains(&limit_m) || !STEPS.contains(&steps) {
        return None;
    }
    // Two outer colours, a neutral one, and the rest evenly between.
    let half = (steps - 1) / 2;
    let edge = |i: usize| limit_m * i as f64 / half as f64;
    let below = (1..=half).rev().map(|i| decimal(-edge(i)));
    let above = (1..=half).map(|i| decimal(edge(i)));
    Some(Input {
        mode: Mode::Stepped,
        edges_m: below.chain(above).collect(),
        display_unit,
        palette: Palette { id: "pal.step.cvd".into(), version: 1 },
        out_of_range: Style::ClampHatch,
        uncertainty_bands: None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_a_plain_number_that_holds_the_usual_values() {
        let many = |off: f64| -> Vec<f64> { (0..1000).map(|i| off * f64::from(i) / 999.).collect() };
        for (off, limit) in [(0.00018, 2e-4), (0.0004, 5e-4), (0.0009, 1e-3), (0.0002, 2e-4), (0., 1e-6), (1e-8, 1e-6)]
        {
            assert_eq!(limit_for(&many(off)), limit, "{off}");
        }
        // Of a few values all are held.
        assert_eq!(limit_for(&[1e-5, 1e-5, 1e-5, 3e-4]), 5e-4);
        // One stray point of a thousand changes nothing, and one without a value neither.
        let mut values = many(0.00018);
        values[0] = -0.9;
        values[1] = f64::NAN;
        assert_eq!(limit_for(&values), 2e-4);
        assert_eq!((limit_for(&[]), limit_for(&[f64::NAN]), limit_for(&[5e9])), (1e-4, 1e-4, 1000.));
    }

    #[test]
    fn a_scale_is_the_same_on_both_sides() {
        let edges = |limit, steps| symmetric(limit, steps, LengthUnit::Mm).unwrap().edges_m;
        assert_eq!(edges(5e-4, 5), ["-0.0005", "-0.00025", "0.00025", "0.0005"]);
        assert_eq!(
            edges(3e-4, 9),
            ["-0.0003", "-0.000225", "-0.00015", "-0.000075", "0.000075", "0.00015", "0.000225", "0.0003"]
        );
        for (limit, steps) in [(0., 5), (-1., 5), (f64::NAN, 5), (1e-3, 7), (1e-3, 0), (1e9, 5), (1e-12, 5)] {
            assert!(symmetric(limit, steps, LengthUnit::Mm).is_none(), "{limit} {steps}");
        }
        // Every one is a specification that the command takes.
        for limit in [1e-6, 1e-4, 0.00037, 1.] {
            for steps in STEPS {
                let resolution = if steps == 5 {
                    super::super::spec::Resolution::FiveStepCvd
                } else {
                    super::super::spec::Resolution::Native
                };
                let field = fid_uuid::Uuid::from_bytes([3; 16]).to_string();
                let catalogue = super::super::spec::Catalogue::shipped(resolution).unwrap();
                let mut maps = super::super::spec::Maps::new(
                    fid_uuid::Uuid::from_bytes([1; 16]),
                    [field.clone()].into(),
                    catalogue,
                );
                maps.set_colormap(&field, symmetric(limit, steps, LengthUnit::Mm).unwrap()).unwrap();
            }
        }
    }
}
