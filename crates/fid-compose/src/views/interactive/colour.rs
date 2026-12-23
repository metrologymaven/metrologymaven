//! Display colours and normals of a viewport scene (VIZ.SHELL.DOCK.WINDOW-009). Colours come from
//! [`fid_overlay::cmap::shade`], which captures use too; nothing here classifies a value.
use super::*;
use crate::scan::Snapshot;
use fid_geo_frame::{units::LengthUnit, Transform};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_overlay::cmap::{
    metal::Metal,
    rebin::Command as _,
    shade::{shade_field, Class, KeyBand, Limits, Pattern, Shade, NO_DATA_POINT},
    spec::{to_band_set, Catalogue, ColorMapSpec, Resolution},
};
use fid_scan_cmp::{DevStatus, Method};
use fid_view::draw::{cross, dot, sub, unit, Paint, Point, Rgb};

/// Two faces that meet at more than this angle keep separate normals (cosine of 40 degrees).
const CREASE_COS: f64 = 0.766;

/// A deviation field that colours an element of a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedField {
    /// The element whose samples are coloured.
    pub element: Uuid,
    pub field: Uuid,
    /// Where the comparison put the element, in the frame of what it was compared with; none when that alignment
    /// is not in the project as it was then.
    pub placed: Option<Transform>,
    pub spec: ColorMapSpec,
    /// The bands of the key, from the lowest to the highest.
    pub bands: Vec<KeyBand>,
    /// Samples without a deviation.
    pub no_data: u64,
    /// Those of them for which no place of the nominal was taken: nothing lies within `search_m`, or what does faces
    /// another way than the angle of the comparison allows, or has no side there. The field does not say which. They
    /// can be the worst of the part.
    pub no_match: u64,
    pub search_m: f64,
    /// The distances have no sign at the edge of what it was compared with, because that is an open surface: every
    /// value there is positive.
    pub unsigned_edge: bool,
    /// The distances were taken straight out from the surface, and not to the nearest place.
    pub straight: bool,
    /// The place of the comparison in the history of the project, to tell what is newer.
    pub at: usize,
    /// All samples, with and without a deviation.
    pub samples: u64,
    /// The tolerance limits that the colours show.
    pub limits: Limits,
    /// Samples outside those limits; none when no tolerance was given.
    pub outside: Option<u64>,
    /// What of the element is metal in the realistic look (D-135).
    pub metal: Metal,
    /// The highest and the lowest deviation and their places.
    pub extremes: Vec<Extreme>,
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
    /// The realistic look draws this band as metal.
    pub metal: bool,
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

    /// The deviation of an extreme as text in the display unit.
    pub fn text(&self, value: f64) -> Result<String, BusError> {
        format(value, &self.format()).map(|t| t.value).map_err(|_| invalid("InvalidColourMap"))
    }

    /// The limits as texts in the display unit; none when no tolerance was given.
    pub fn limits(&self) -> Result<Option<[Option<String>; 2]>, BusError> {
        let text = |x: Option<f64>| x.map(|x| format(x, &self.format()).map(|t| t.value)).transpose();
        let both = || Ok([text(self.limits.lower)?, text(self.limits.upper)?]);
        let both = self.limits.are_known().then(both).transpose();
        both.map_err(|_: fid_num::NumError| invalid("InvalidColourMap"))
    }

    /// The key: one line per bin from the lowest to the highest, or five steps of a ramp.
    pub fn key(&self) -> Result<Vec<KeyRow>, BusError> {
        let text = |x: Option<f64>| {
            let text = x.map(|x| format(x, &self.format()).map(|t| t.value)).transpose();
            text.map_err(|_| invalid("InvalidColourMap"))
        };
        let row = |b: &KeyBand| {
            let hatched = b.pattern == Pattern::Beyond;
            let metal = self.metal.has_band(b.colour, [b.from, b.to]);
            Ok(KeyRow { colour: b.colour, from: text(b.from)?, to: text(b.to)?, count: b.count, hatched, metal })
        };
        self.bands.iter().map(row).collect()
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
    /// What it was made from. For a field the measured element comes first, then the one it was
    /// compared with.
    pub from: Vec<Uuid>,
    /// The alignment that a comparison applied.
    pub alignment: Option<Applied>,
}

/// An alignment that a comparison was evaluated in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub id: String,
    /// Whether it is still what it was then; none when the project does not follow it.
    pub current: Option<bool>,
    /// The codes of the doubts that were recorded with the comparison; none when nothing was recorded.
    pub warnings: Option<Vec<String>>,
}

/// Adds to the comparisons what the project knows about their alignments: what was recorded with them,
/// and whether that still holds. `states` is asked only when there is something to ask about.
pub(super) fn follow(
    made: &mut [Made],
    records: &BTreeMap<Uuid, CValue>,
    states: impl FnOnce() -> Result<BTreeMap<Uuid, &'static str>, HandlerError>,
) -> Result<(), HandlerError> {
    if !made.iter().any(|m| records.contains_key(&m.element)) {
        return Ok(());
    }
    let states = states()?;
    for m in made {
        let Some(CValue::Obj(record)) = records.get(&m.element) else { continue };
        let id = ["alignment", "frame"].iter().find_map(|k| match record.get(*k) {
            Some(CValue::Str(id)) => Some(id.clone()),
            _ => None,
        });
        let warnings = match record.get("warnings") {
            Some(CValue::Arr(all)) => {
                Some(all.iter().filter_map(|w| if let CValue::Str(w) = w { Some(w.clone()) } else { None }).collect())
            }
            _ => None,
        };
        let current = states.get(&m.element).map(|s| *s == "current");
        m.alignment = id.map(|id| Applied { id, current, warnings });
    }
    Ok(())
}

/// The elements of the scan journal that still exist, in the order they were made.
pub(super) fn made(project: &fid_scan_cmd::Project) -> Vec<Made> {
    let mut out: Vec<Made> = Vec::new();
    for entry in &project.journal {
        for (id, _) in &entry.outputs {
            let Some(element) = project.elements.get(id) else { continue };
            let mut from: Vec<Uuid> = entry.inputs.iter().map(|(id, _)| *id).collect();
            let mut alignment = None;
            let kind = match element {
                Element::Cloud(_) => "scan.cloud",
                Element::Mesh(_) | Element::DerivedMesh(_) => "scan.mesh",
                Element::Alignment { .. } => "scan.alignment",
                Element::Cad { .. } => "scan.cad",
                // The window has a row for each of these and draws none yet.
                Element::Section(_) | Element::SectionComparison { .. } => "scan.section",
                Element::Slice(_) => "scan.slice",
                Element::Thickness { .. } => "scan.thickness",
                Element::Region(_) => "scan.selection",
                Element::Record(r) => match r.kind {
                    "label" => "scan.label",
                    "extremes" => "scan.extremes",
                    _ => "scan.result",
                },
                Element::Field { actual, field } => {
                    // The inputs can hold selections too, so nothing is told from their number.
                    let against = ["nominal", "reference"].iter().find_map(|k| match &entry.params {
                        CValue::Obj(o) => o.get(*k).cloned(),
                        _ => None,
                    });
                    let is_against = |id: &Uuid| against == Some(CValue::Str(id.to_string()));
                    from.sort_by_key(|id| (id != actual, !is_against(id)));
                    let id = Some(field.provenance().alignment_id.clone()).filter(|a| a != "identity");
                    alignment = id.map(|id| Applied { id, current: None, warnings: None });
                    "scan.field"
                }
            };
            out.retain(|m| m.element != *id);
            out.push(Made { element: *id, kind, command: entry.command.to_string(), from, alignment });
        }
    }
    out
}

/// The colours of a scene and the fields they come from.
#[derive(Default)]
pub(crate) struct Mapped {
    pub colours: Colours,
    pub fields: Vec<MappedField>,
    pub made: Vec<Made>,
    pub fits: Vec<Fit>,
    pub files: BTreeMap<Uuid, String>,
    pub units: BTreeMap<Uuid, String>,
    pub reports: Vec<(Uuid, String)>,
    /// The place in the history of the project where a report was written into a file last.
    pub saved: Option<usize>,
    /// What the coloured elements were compared with, for its lines.
    pub nominal: Vec<nominal::Nominal>,
}

/// The display of each sample of an element.
pub(crate) type Colours = BTreeMap<Uuid, Vec<Shade>>;

pub(crate) fn paint(shade: Shade) -> Paint {
    match shade.pattern {
        Pattern::Plain => Paint::Flat,
        Pattern::Beyond => Paint::Hatched,
        Pattern::NoData => Paint::NoData,
        Pattern::Outside => Paint::Outside,
    }
}
/// The colour of a point. A point is too small for a pattern and takes one colour for it.
pub(crate) fn point(shade: Shade) -> Rgb {
    match shade.pattern {
        // The key counts the points outside the limits and leads to the worst. One beyond the scale is
        // dark, inside the limits and outside.
        Pattern::Plain | Pattern::Beyond | Pattern::Outside => {
            rgb(shade.colour).map(|c| if shade.clamped { c * 0.2 } else { c })
        }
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
pub(crate) fn of(snapshot: &Snapshot, cancelled: &dyn Fn() -> bool) -> Result<Mapped, BusError> {
    let mut out = Mapped::default();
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
        let samples = shading.samples.len() as u64;
        let extremes = extreme::find(field.values(), &shading.samples);
        let outside = shading.samples.iter().filter(|s| s.class == Class::OutsideLimits).count() as u64;
        let outside = shading.limits.are_known().then_some(outside);
        let surface = matches!(snapshot.project.elements.get(actual), Some(Element::Mesh(_) | Element::DerivedMesh(_)));
        let metal = Metal::of(&shading, surface);
        out.colours.insert(*actual, shading.samples);
        out.fields.retain(|f| f.element != *actual);
        out.fields.push(MappedField {
            element: *actual,
            field: *id,
            placed: nominal::placed(snapshot, field.provenance()),
            spec: spec.clone(),
            bands: shading.key,
            no_data: shading.no_data,
            no_match: field.statuses().iter().filter(|s| **s == DevStatus::NoMatch).count() as u64,
            search_m: field.provenance().max_distance_m,
            unsigned_edge: false,
            straight: field.provenance().method == Method::Normal,
            at: 0,
            samples,
            limits: shading.limits,
            outside,
            metal,
            extremes,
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
    fn a_point_beyond_the_scale_is_dark_whatever_the_limits_say() {
        let of = |pattern, clamped| {
            let class = fid_overlay::cmap::shade::Class::OutsideLimits;
            point(Shade { colour: [200, 100, 50], pattern, class, distance: 1., clamped })
        };
        assert_eq!(of(Pattern::Outside, true), of(Pattern::Beyond, true));
        assert_eq!(of(Pattern::Outside, false), rgb([200, 100, 50]));
        assert!(of(Pattern::Outside, true)[0] < of(Pattern::Outside, false)[0] / 4.);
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
