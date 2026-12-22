//! Display colours and normals of a viewport scene (VIZ.SHELL.DOCK.WINDOW-009). Colours come from
//! the committed colour map of a deviation field and from the kernel's own bins; nothing here
//! classifies a value.
use super::*;
use crate::scan::Snapshot;
use fid_geo_frame::units::LengthUnit;
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_overlay::cmap::{
    lut::Lut,
    rebin::Command as _,
    spec::{to_band_set, Catalogue, ColorMapSpec, Mode, Resolution},
};
use fid_scan_cmp::band::NO_DATA;
use fid_view::draw::{cross, dot, sub, unit, Point, Rgb};

/// Two faces that meet at more than this angle keep separate normals (cosine of 40 degrees).
const CREASE_COS: f64 = 0.766;

/// A deviation field that colours an element of a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedField {
    /// The element whose samples are coloured.
    pub element: Uuid,
    pub field: Uuid,
    pub spec: ColorMapSpec,
    /// sRGB colours of the map: one per bin, or the ramp of a continuous map.
    pub swatches: Vec<[u8; 3]>,
    /// Samples in each bin, from below the first edge to above the last one.
    pub counts: Vec<u64>,
    /// Samples without a deviation.
    pub no_data: u64,
}

/// One line of the key of a colour map. The edges are texts of the kernel's formatter
/// (`KRN.NUM.FMT`) in the display unit of the map, and the counts are those of the kernel's bins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRow {
    pub colour: [u8; 3],
    /// Lower edge; none for the values below the first edge.
    pub from: Option<String>,
    /// Upper edge; none for the values above the last edge.
    pub to: Option<String>,
    /// Samples in the bin; none for a sample of a continuous ramp.
    pub count: Option<u64>,
}

impl MappedField {
    /// The display unit as it is written.
    pub fn unit(&self) -> &'static str {
        self.format().unit.symbol()
    }
    fn format(&self) -> FormatSpec {
        let unit = match self.spec.input().display_unit {
            LengthUnit::M => Unit::M,
            LengthUnit::Um => Unit::Um,
            LengthUnit::In => Unit::In,
            // The formatter has no centimetres or feet; the key says which unit it uses.
            _ => Unit::Mm,
        };
        FormatSpec { formatter: FormatterId::LENGTH_V1, unit, precision: Precision::Decimals(4), limits: None }
    }

    /// The key: one line per bin from the lowest to the highest, or five steps of a ramp.
    pub fn key(&self) -> Result<Vec<KeyRow>, BusError> {
        let fault = || invalid("InvalidColourMap");
        let bands = to_band_set(&self.spec).map_err(|_| fault())?;
        let edges = bands.boundaries();
        let text = |x: f64| Ok::<_, BusError>(format(x, &self.format()).map_err(|_| fault())?.value);
        let mut rows = Vec::new();
        if self.spec.input().mode == Mode::Stepped {
            for (i, &colour) in self.swatches.iter().enumerate() {
                rows.push(KeyRow {
                    colour,
                    from: i.checked_sub(1).and_then(|i| edges.get(i)).map(|&x| text(x)).transpose()?,
                    to: edges.get(i).map(|&x| text(x)).transpose()?,
                    count: self.counts.get(i).copied(),
                });
            }
            return Ok(rows);
        }
        let (lo, hi) = edges.first().zip(edges.last()).ok_or_else(fault)?;
        for step in 0..=4_usize {
            let at = text(lo + (hi - lo) * (step as f64 / 4.))?;
            let colour = self.swatches.get(step * self.swatches.len().saturating_sub(1) / 4).ok_or_else(fault)?;
            rows.push(KeyRow { colour: *colour, from: Some(at.clone()), to: Some(at), count: None });
        }
        Ok(rows)
    }
}

/// The colours of a scene and the fields they come from.
#[derive(Default)]
pub(super) struct Mapped {
    pub colours: Colours,
    pub fields: Vec<MappedField>,
}

/// The display colour of each sample of an element, with the size of its deviation (0 for none).
pub(super) type Colours = BTreeMap<Uuid, Vec<(Rgb, f64)>>;

fn linear(c: u8) -> f32 {
    let x = f32::from(c) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// The colours of every element that a mapped field measures. When several fields measure one
/// element, the field with the highest ID wins: IDs grow with time, so that is the latest one.
pub(super) fn of(snapshot: &Snapshot, ctx: &HandlerCtx) -> Result<Mapped, BusError> {
    let mut out = Mapped::default();
    for (id, spec) in &snapshot.color_maps {
        let Some(Element::Field { actual, field }) = snapshot.project.elements.get(id) else { continue };
        let resolution = if spec.input().edges_m.len() == 4 { Resolution::FiveStepCvd } else { Resolution::Native };
        let catalogue = Catalogue::shipped(resolution).map_err(|_| invalid("UnknownPalette"))?;
        let lut = Lut::new(spec, &catalogue, field.digest()).map_err(|_| invalid("InvalidColourMap"))?;
        let bands = to_band_set(spec).map_err(|_| invalid("InvalidColourMap"))?;
        let binned = snapshot
            .compare_surface_bin(&id.to_string(), field.digest(), &bands, &|| ctx.cancel().is_cancelled())
            .map_err(|_| invalid("InvalidField"))?;
        // The table is the palette, then the two out-of-range colours, then the no-data colour.
        let swatches = lut.swatches();
        let steps = swatches.len().saturating_sub(3);
        let edges = bands.boundaries();
        let range = edges.first().zip(edges.last()).map(|(&lo, &hi)| (lo, hi));
        let pick = |i: usize, bin: u16| {
            if bin == NO_DATA {
                return steps + 2;
            }
            let bin = usize::from(bin);
            match (spec.input().mode, range) {
                (Mode::Stepped, _) | (_, None) => bin,
                (Mode::Continuous, _) if bin == 0 => steps,
                (Mode::Continuous, _) if bin == edges.len() => steps + 1,
                (Mode::Continuous, Some((lo, hi))) => {
                    let t = field.values().get(i).map_or(0., |v| ((v - lo) / (hi - lo)).clamp(0., 1.));
                    (t * steps.saturating_sub(1) as f64).round() as usize
                }
            }
        };
        let colours = binned
            .bins
            .iter()
            .enumerate()
            .map(|(i, &bin)| {
                let size = if bin == NO_DATA { 0. } else { field.values().get(i).map_or(0., |v| v.abs()) };
                swatches.get(pick(i, bin)).map(|c| ([linear(c[0]), linear(c[1]), linear(c[2])], size))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| invalid("InvalidColourMap"))?;
        out.colours.insert(*actual, colours);
        out.fields.retain(|f| f.element != *actual);
        out.fields.push(MappedField {
            element: *actual,
            field: *id,
            spec: spec.clone(),
            swatches: swatches.iter().take(steps).map(|c| [c[0], c[1], c[2]]).collect(),
            counts: binned.summary.iter().map(|b| b.count).collect(),
            no_data: binned.no_data_count,
        });
    }
    Ok(out)
}

/// Unit normals of every corner of every triangle: the area-weighted mean of the faces around
/// the vertex that meet this face at less than the crease angle.
pub(super) fn corner_normals(points: &[Point], triangles: &[[u32; 3]]) -> Vec<[Point; 3]> {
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
