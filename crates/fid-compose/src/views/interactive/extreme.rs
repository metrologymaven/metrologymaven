//! Where a deviation field is worst (VIZ.SHELL.DOCK.WINDOW-009): in a cloud a nearer point can hide
//! a worse one, and a small spot is easy to miss, so the key names the extremes and their places.
use super::colour::MappedField;
use super::*;
use fid_overlay::cmap::shade::{Class, Shade};
use fid_view::draw::{cross, sub, unit, Point};

/// The highest or the lowest deviation of a field.
#[derive(Debug, Clone, PartialEq)]
pub struct Extreme {
    /// The deviation in metres.
    pub value: f64,
    /// The place of the sample in the field.
    pub sample: usize,
    pub at: Point,
    /// The direction in which the surface looks there; none for a point of a cloud.
    pub facing: Option<Point>,
}

/// The highest and the lowest deviation, with the first sample that has it. One where all are equal,
/// none without data. Their places are not known yet.
pub(super) fn find(values: &[f64], shades: &[Shade]) -> Vec<Extreme> {
    let known = || {
        let all = values.iter().zip(shades).enumerate();
        all.filter(|(_, (v, s))| v.is_finite() && s.class != Class::NoData).map(|(i, (v, _))| (i, *v))
    };
    let first = |a: (usize, f64), b: (usize, f64), better: bool| if better { b } else { a };
    let highest = known().reduce(|a, b| first(a, b, b.1 > a.1));
    let lowest = known().reduce(|a, b| first(a, b, b.1 < a.1));
    let mut found: Vec<_> = highest.into_iter().chain(lowest).collect();
    found.dedup_by_key(|(_, v)| *v);
    found.into_iter().map(|(sample, value)| Extreme { value, sample, at: [0.; 3], facing: None }).collect()
}

/// Gives the extremes of a field their places on the element that it colours. One without a place is
/// left out.
pub(super) fn place(field: &mut MappedField, element: &GeometryElement) {
    field.extremes.retain_mut(|e| {
        let i = e.sample as u64;
        let at = match element {
            GeometryElement::Mesh(m) => m.vertex(i),
            GeometryElement::PointCloud(c) => c.point(i),
            GeometryElement::PointSet(c) => c.point(i),
            GeometryElement::CadBody(_) => None,
        };
        if let GeometryElement::Mesh(m) = element {
            let around = m.triangles().filter(|t| t.contains(&i));
            let faces = around.filter_map(|[a, b, c]| Some([m.vertex(a)?, m.vertex(b)?, m.vertex(c)?]));
            let sum = faces
                .map(|[a, b, c]| cross(sub(b, a), sub(c, a)))
                .fold([0.; 3], |sum: Point, n| std::array::from_fn(|k| sum[k] + n[k]));
            e.facing = Some(unit(sum)).filter(|n| *n != [0.; 3]);
        }
        e.at = at.unwrap_or_default();
        at.is_some()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_overlay::cmap::shade::Pattern;

    #[test]
    fn the_extremes_are_the_first_of_their_value_and_never_a_sample_without_data() {
        let shade = |class| Shade { colour: [0; 3], pattern: Pattern::Plain, class, distance: 0., clamped: false };
        let found = |values: &[f64], missing: usize| -> Vec<(usize, f64)> {
            let shades: Vec<_> =
                (0..values.len()).map(|i| shade(if i == missing { Class::NoData } else { Class::Within })).collect();
            find(values, &shades).into_iter().map(|e| (e.sample, e.value)).collect()
        };
        assert_eq!(found(&[0., 9., 2., -1., 2., -1.], 1), [(2, 2.), (3, -1.)]);
        assert_eq!(found(&[f64::NAN, 0.5, 0.5], 9), [(1, 0.5)]);
        assert_eq!(found(&[4.], 0), []);
        assert_eq!(found(&[], 0), []);
    }
}
