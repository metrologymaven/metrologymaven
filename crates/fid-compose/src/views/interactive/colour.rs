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
use fid_view::draw::{cross, dot, sub, unit, Paint, Point, Rgb};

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
    /// Beyond the range of a continuous map: the surface is hatched there.
    pub hatched: bool,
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
                    hatched: false,
                });
            }
            return Ok(rows);
        }
        let (lo, hi) = edges.first().zip(edges.last()).ok_or_else(fault)?;
        let (first, last) = self.swatches.first().zip(self.swatches.last()).ok_or_else(fault)?;
        let beyond = |colour: &[u8; 3], from, to, count: Option<&u64>| KeyRow {
            colour: *colour,
            from,
            to,
            count: count.copied(),
            hatched: true,
        };
        rows.push(beyond(first, None, Some(text(*lo)?), self.counts.first()));
        for step in 0..=4_usize {
            let at = text(lo + (hi - lo) * (step as f64 / 4.))?;
            let colour = self.swatches.get(step * self.swatches.len().saturating_sub(1) / 4).ok_or_else(fault)?;
            rows.push(KeyRow { colour: *colour, from: Some(at.clone()), to: Some(at), count: None, hatched: false });
        }
        rows.push(beyond(last, Some(text(*hi)?), None, self.counts.last()));
        Ok(rows)
    }
}

/// What a scan command made: no command lists these elements, so the frame does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub element: Uuid,
    /// `scan.cloud`, `scan.mesh`, `scan.field`, `scan.alignment` or `scan.cad`.
    pub kind: &'static str,
    /// The command, for example `cloud.estimate_normals@1`.
    pub command: String,
    /// What it was made from. The measured element of a field comes first.
    pub from: Vec<Uuid>,
}

/// The elements of the scan journal that still exist, in the order they were made.
pub(super) fn made(project: &fid_scan_cmd::Project) -> Vec<Made> {
    let mut out: Vec<Made> = Vec::new();
    for entry in &project.journal {
        for (id, _) in &entry.outputs {
            let Some(element) = project.elements.get(id) else { continue };
            let mut from: Vec<Uuid> = entry.inputs.iter().map(|(id, _)| *id).collect();
            let kind = match element {
                Element::Cloud(_) => "scan.cloud",
                Element::Mesh(_) | Element::DerivedMesh(_) => "scan.mesh",
                Element::Alignment { .. } => "scan.alignment",
                Element::Cad { .. } => "scan.cad",
                Element::Field { actual, .. } => {
                    from.sort_by_key(|id| id != actual);
                    "scan.field"
                }
            };
            out.retain(|m| m.element != *id);
            out.push(Made { element: *id, kind, command: entry.command.to_string(), from });
        }
    }
    out
}

/// The colours of a scene and the fields they come from.
#[derive(Default)]
pub(super) struct Mapped {
    pub colours: Colours,
    pub fields: Vec<MappedField>,
    pub made: Vec<Made>,
}

/// The colour of samples without a deviation. No shipped palette has it or one like it.
pub const NO_DATA_COLOUR: [u8; 3] = [0xc0, 0x00, 0xc0];

/// The display of one sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sample {
    pub colour: Rgb,
    pub paint: Paint,
    /// How much a sample asks for attention: no value at all, then out of range, then the bands
    /// outward from the one that holds zero. A band counts by its place on its own side, so the
    /// outermost band of each side is equal, whatever the edges are.
    rank: f64,
    size: f64,
}
impl Sample {
    /// The sample that stands for a triangle: the worst of its corners.
    pub fn worst(corners: impl Iterator<Item = Self>) -> Option<Self> {
        corners.max_by(|a, b| a.rank.total_cmp(&b.rank).then(a.size.total_cmp(&b.size)))
    }
    /// The colour of a point. A point is too small for a hatch and takes the colour of its lines.
    pub fn point(self) -> Rgb {
        if self.paint == Paint::Hatched {
            self.colour.map(|c| c * 0.2)
        } else {
            self.colour
        }
    }
}

/// The display of each sample of an element.
pub(crate) type Colours = BTreeMap<Uuid, Vec<Sample>>;

/// The rank of a band among `edges.len() + 1` bands, from 0 (holds or touches zero) to 1
/// (outermost). Of two samples with the same rank the larger one stands for the triangle.
fn band_rank(edges: &[f64], bin: usize) -> f64 {
    // Two bands meet at zero when an edge lies there; else one band holds it.
    let first = edges.partition_point(|e| *e < 0.);
    let last = edges.partition_point(|e| *e <= 0.);
    let (steps, side) = if bin < first { (first - bin, first) } else { (bin.saturating_sub(last), edges.len() - last) };
    if side == 0 {
        0.
    } else {
        steps as f64 / side as f64
    }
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
pub(super) fn of(snapshot: &Snapshot, ctx: &HandlerCtx) -> Result<Mapped, BusError> {
    let mut out = Mapped::default();
    for id in &snapshot.map_order {
        let Some(spec) = snapshot.color_maps.get(id) else { continue };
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
                let value = field.values().get(i).copied();
                if bin == NO_DATA {
                    let colour = NO_DATA_COLOUR.map(linear);
                    return Some(Sample { colour, paint: Paint::NoData, rank: 3., size: 0. });
                }
                let c = swatches.get(pick(i, bin))?;
                let v = value?;
                let at = usize::from(bin);
                let (paint, rank) = match (spec.input().mode, range) {
                    (Mode::Continuous, Some(_)) if at == 0 || at == edges.len() => (Paint::Hatched, 2.),
                    // Within the range the share of the limit on the side of the value.
                    (Mode::Continuous, Some((lo, hi))) => {
                        let limit = if v < 0. { lo } else { hi };
                        (Paint::Flat, if limit == 0. { 0. } else { (v / limit).abs().min(1.) })
                    }
                    _ => (Paint::Flat, band_rank(edges, at)),
                };
                let colour = [linear(c[0]), linear(c[1]), linear(c[2])];
                Some(Sample { colour, paint, rank, size: v.abs() })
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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_worst_corner_stands_for_its_triangle() {
        // Tolerance -0.05 / +0.5 mm: +0.3 is within, -0.2 is not.
        let edges = [-0.05e-3, 0.5e-3];
        assert_eq!([0, 1, 2].map(|b| band_rank(&edges, b)), [1., 0., 1.]);
        let five = [-0.5, -0.2, 0.2, 0.5];
        assert_eq!([0, 1, 2, 3, 4].map(|b| band_rank(&five, b)), [1., 0.5, 0., 0.5, 1.]);
        assert_eq!([0, 1, 2].map(|b| band_rank(&[0.1, 0.2], b)), [0., 0.5, 1.]);
        // An edge at zero: the bands on both sides of it are equally good, and size decides.
        assert_eq!([0, 1, 2, 3].map(|b| band_rank(&[-0.1, 0., 0.1], b)), [1., 0., 0., 1.]);
        assert_eq!([0, 1, 2, 3].map(|b| band_rank(&[0., 0.05, 0.1], b)), [0., 0., 0.5, 1.]);
        assert_eq!([0, 1, 2, 3].map(|b| band_rank(&[-0.1, -0.05, 0.], b)), [1., 0.5, 0., 0.]);
        assert_eq!([0, 1, 2].map(|b| band_rank(&[-0.02, 0.5], b)), [1., 0., 1.]);
        // Stepped by hand from edges and values, as the kernel bins them.
        let worst = |edges: &[f64], values: [f64; 2]| {
            let at = |v: f64| band_rank(edges, edges.partition_point(|e| *e <= v));
            let all = values.map(|v| Sample { colour: [0.; 3], paint: Paint::Flat, rank: at(v), size: v.abs() });
            Sample::worst(all.into_iter()).unwrap().size
        };
        assert_eq!(worst(&[-0.1, 0., 0.1], [-0.001, 0.09]), 0.09);
        assert_eq!(worst(&[0., 0.05, 0.1], [0., 0.09]), 0.09);
        assert_eq!(worst(&[0., 0.05, 0.1], [0., 0.04]), 0.04);
        let of = |rank, size| Sample { colour: [size as f32; 3], paint: Paint::Flat, rank, size };
        let (within, out, none) = (of(0., 0.3), of(1., 0.2), of(3., 0.));
        assert_eq!(Sample::worst([within, out, within].into_iter()), Some(out));
        assert_eq!(Sample::worst([within, none, out].into_iter()), Some(none));
        assert_eq!(Sample::worst([of(1., 0.2), of(1., 0.6)].into_iter()), Some(of(1., 0.6)));
    }

    #[test]
    fn no_shipped_palette_looks_like_no_data_or_a_plain_body() {
        for name in ["pal.step.cvd", "pal.step.tol", "pal.cont.seq-a", "pal.cont.seq-cvd"] {
            for resolution in [Resolution::Native, Resolution::FiveStepCvd] {
                let all = Catalogue::shipped(resolution).unwrap();
                let id = fid_overlay::cmap::spec::Palette { id: name.into(), version: 1 };
                for hex in all.colours(&id).unwrap() {
                    let n = u32::from_str_radix(&hex[1..], 16).unwrap().to_be_bytes();
                    let far: i32 = (0..3).map(|k| (i32::from(n[k + 1]) - i32::from(NO_DATA_COLOUR[k])).pow(2)).sum();
                    assert!(far > 80 * 80, "{name} {hex}: {far}");
                    // Nor does a body without a map, from its darkest to its lightest shade.
                    for light in [0.35_f32, 0.5, 0.65, 0.8, 1.] {
                        let to = |c: f32| (1.055 * (c * light).powf(1. / 2.4) - 0.055) * 255.;
                        let near = (0..3).map(|k| (to(super::super::BESIDE_MAP[k]) - f32::from(n[k + 1])).powi(2));
                        let near = near.sum::<f32>().sqrt();
                        assert!(near > 25., "{name} {hex} in light {light}: {near}");
                    }
                }
            }
        }
    }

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
