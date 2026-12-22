//! Display colours and normals of a viewport scene (VIZ.SHELL.DOCK.WINDOW-009). Colours come from
//! [`fid_overlay::cmap::shade`], which captures use too; nothing here classifies a value.
use super::*;
use crate::scan::Snapshot;
use fid_overlay::cmap::{
    rebin::Command as _,
    shade::{shade_field, Limits, Pattern, Shade, NO_DATA_POINT},
    spec::{to_band_set, Catalogue, Resolution},
};
use fid_view::draw::{cross, dot, sub, unit, Paint, Point, Rgb};

/// Two faces that meet at more than this angle keep separate normals (cosine of 40 degrees).
const CREASE_COS: f64 = 0.766;

/// The display of each sample of an element.
pub(crate) type Colours = BTreeMap<Uuid, Vec<Shade>>;

pub(crate) fn paint(shade: Shade) -> Paint {
    match shade.pattern {
        Pattern::Plain => Paint::Flat,
        Pattern::Beyond => Paint::Hatched,
        Pattern::NoData => Paint::NoData,
    }
}
/// The colour of a point. A point is too small for a pattern and takes one colour for it.
pub(crate) fn point(shade: Shade) -> Rgb {
    match shade.pattern {
        Pattern::Plain => rgb(shade.colour),
        Pattern::Beyond => rgb(shade.colour).map(|c| c * 0.2),
        Pattern::NoData => rgb(NO_DATA_POINT),
    }
}
/// sRGB as linear light.
pub(crate) fn rgb(c: [u8; 3]) -> Rgb {
    c.map(linear)
}

fn linear(c: u8) -> f32 {
    let x = f32::from(c) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// The colours of every element that a mapped field measures. When several fields measure one
/// element, the one whose colour map was set last is shown.
pub(crate) fn of(snapshot: &Snapshot, cancelled: &dyn Fn() -> bool) -> Result<Colours, BusError> {
    let mut out = Colours::new();
    for id in &snapshot.map_order {
        let Some(spec) = snapshot.color_maps.get(id) else { continue };
        let Some(Element::Field { actual, field }) = snapshot.project.elements.get(id) else { continue };
        let resolution = if spec.input().edges_m.len() == 4 { Resolution::FiveStepCvd } else { Resolution::Native };
        let catalogue = Catalogue::shipped(resolution).map_err(|_| invalid("UnknownPalette"))?;
        let bands = to_band_set(spec).map_err(|_| invalid("InvalidColourMap"))?;
        let binned = snapshot
            .compare_surface_bin(&id.to_string(), field.digest(), &bands, cancelled)
            .map_err(|_| invalid("InvalidField"))?;
        // No command gives a comparison its tolerance limits yet.
        let shading = shade_field(spec, &catalogue, &binned, field.values(), Limits::default())
            .map_err(|_| invalid("InvalidColourMap"))?;
        out.insert(*actual, shading.samples);
    }
    Ok(out)
}

/// Unit normals of every corner of every triangle: the area-weighted mean of the faces around
/// the vertex that meet this face at less than the crease angle.
pub(crate) fn corner_normals(points: &[Point], triangles: &[[u32; 3]]) -> Vec<[Point; 3]> {
    let at = |i: u32| points.get(i as usize).copied().unwrap_or_default();
    let faces: Vec<Point> = triangles.iter().map(|t| cross(sub(at(t[1]), at(t[0])), sub(at(t[2]), at(t[0])))).collect();
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); points.len()];
    for (f, t) in triangles.iter().enumerate() {
        for &c in t {
            if let (Some(list), Ok(f)) = (around.get_mut(c as usize), u32::try_from(f)) {
                list.push(f);
            }
        }
    }
    triangles
        .iter()
        .zip(&faces)
        .map(|(t, &face)| {
            let own = unit(face);
            t.map(|c| {
                let mut sum = [0.; 3];
                for &f in around.get(c as usize).into_iter().flatten() {
                    let n = faces.get(f as usize).copied().unwrap_or_default();
                    if dot(unit(n), own) >= CREASE_COS {
                        sum = std::array::from_fn(|k| sum[k] + n[k]);
                    }
                }
                let n = unit(sum);
                if n == [0.; 3] {
                    [0., 0., 1.]
                } else {
                    n
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_corner_keeps_three_normals_and_a_flat_sheet_one() {
        // Two faces at a right angle that share the edge 0-1.
        let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let n = corner_normals(&points, &[[0, 1, 2], [1, 0, 3]]);
        assert_eq!(n[0], [[0., 0., 1.]; 3]);
        assert_eq!(n[1][0], [0., 1., 0.]);
        // A slight fold is smoothed on the shared edge only.
        let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.1], [0., -1., 0.1]];
        let n = corner_normals(&points, &[[0, 1, 2], [1, 0, 3]]);
        assert_eq!(n[0][0], n[1][1]);
        assert_ne!(n[0][2], n[1][2]);
    }

    #[test]
    fn a_degenerate_triangle_has_a_finite_normal() {
        let n = corner_normals(&[[0.; 3]; 3], &[[0, 1, 2]]);
        assert!(n[0].iter().flatten().all(|x| x.is_finite()));
    }
}
