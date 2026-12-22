//! The outline fits, a slot and a rectangle in a plane (`KRN.LSQ.PLAN2D.SLOT`, `.RECT`): commands as
//! those of [`crate::more`], whose values say more about the outline:
//!
//! | member | what |
//! |---|---|
//! | `outline` | `overall_length` of a slot (its `length` is the distance of the end centres) or `corner_radius` of a rectangle, and `segments`: for each side and arc, in the order of the kernel, its name and the number, the extremes and the root mean square of the residuals of its points |
//! | `segment_of` | for each point the number of its segment |
//! | `params.outline` | a slot's `min_length_ratio` and `width` (null when it is fitted), a rectangle's `corner` and `corner_radius` (null unless given) |

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, PointsView, Primitive, ResidualStats};
use fid_fit::ls_rect::{self, fit_rectangle, Corner};
use fid_fit::ls_slot::{self, fit_slot, SlotOptions, DEFAULT_MIN_LENGTH_RATIO};
use fid_project::TreeError;

use crate::defs::{described, length, object, ratio, saying, strs};
use crate::more::{given, within};
use crate::shape::{exactly, number, numbers, text, wrong, Members};
use crate::{num, nums, obj, schema};

/// Largest length of a call, metres.
const MAX_LENGTH: f64 = 1e6;
const CORNERS: [&str; 3] = ["sharp", "fixed", "free"];

/// The options of an outline fit.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Outline {
    Slot(SlotOptions),
    Rectangle(Corner),
}

/// What an outline fit says beside the result.
pub(crate) struct Report {
    /// The overall length or the corner radius.
    size: f64,
    segment_of: Vec<usize>,
}

impl Outline {
    /// The options in a call for a fit of `p`; `None` when it is no outline.
    pub(crate) fn read(p: Primitive, o: &BTreeMap<String, CValue>) -> Result<Option<Outline>, BusError> {
        Ok(match p {
            Primitive::Slot => Some(Outline::Slot(SlotOptions {
                width: given(o, "width")?,
                min_length_ratio: given(o, "min_length_ratio")?.unwrap_or(DEFAULT_MIN_LENGTH_RATIO),
            })),
            Primitive::Rectangle => {
                let r = given(o, "corner_radius")?;
                let corner = match (o.get("corner"), r) {
                    (Some(CValue::Str(s)), None) if s == "sharp" => Corner::Sharp,
                    (Some(CValue::Str(s)), None) if s == "free" => Corner::Free,
                    (Some(CValue::Str(s)), Some(r)) if s == "fixed" => Corner::Fixed(r),
                    (Some(CValue::Str(s)), None) if s == "fixed" => {
                        return Err(schema("corner_radius must be given for a fixed corner"))
                    }
                    (Some(CValue::Str(s)), Some(_)) if s == "sharp" || s == "free" => {
                        return Err(schema("corner_radius is for a fixed corner only"))
                    }
                    _ => return Err(schema("corner must be sharp, fixed or free")),
                };
                Some(Outline::Rectangle(corner))
            }
            _ => None,
        })
    }

    pub(crate) fn run(&self, pts: &PointsView<'_>, params: &FitParams) -> Result<(FitResult, Report), FitError> {
        Ok(match self {
            Outline::Slot(options) => {
                let m = fit_slot(pts, params, options)?;
                (m.result, Report { size: m.overall_length, segment_of: m.assignment.segment_of })
            }
            Outline::Rectangle(corner) => {
                let m = fit_rectangle(pts, params, *corner)?;
                (m.result, Report { size: m.corner_radius, segment_of: m.assignment.segment_of })
            }
        })
    }

    /// `params.outline`.
    pub(crate) fn value(&self) -> CValue {
        let or_null = |x: Option<f64>| x.map_or(CValue::Null, num);
        match self {
            Outline::Slot(o) => obj([("min_length_ratio", num(o.min_length_ratio)), ("width", or_null(o.width))]),
            Outline::Rectangle(c) => {
                let (name, r) = match c {
                    Corner::Sharp => ("sharp", None),
                    Corner::Fixed(r) => ("fixed", Some(*r)),
                    Corner::Free => ("free", None),
                };
                obj([("corner", crate::text(name)), ("corner_radius", or_null(r))])
            }
        }
    }
}

/// The names of the segments of an outline that has `n` of them; `None` for another number.
fn names(p: Primitive, n: usize) -> Option<Vec<&'static str>> {
    match (p, n) {
        (Primitive::Slot, 4) => Some(ls_slot::SEGMENTS.to_vec()),
        (Primitive::Rectangle, 4) => Some(ls_rect::SEGMENTS.iter().step_by(2).copied().collect()),
        (Primitive::Rectangle, 8) => Some(ls_rect::SEGMENTS.to_vec()),
        _ => None,
    }
}

fn size_key(p: Primitive) -> &'static str {
    if p == Primitive::Slot {
        "overall_length"
    } else {
        "corner_radius"
    }
}

/// `outline.segments`: what follows from the residuals and the segment of each.
fn segments(p: Primitive, n: usize, residuals: &[f64], segment_of: &[usize]) -> Option<CValue> {
    let mut parts = vec![Vec::new(); n];
    for (r, k) in residuals.iter().zip(segment_of) {
        parts.get_mut(*k)?.push(*r);
    }
    let one = |(name, r): (&str, Vec<f64>)| {
        let s = ResidualStats::of(&r).ok()?;
        Some(obj([
            ("max", num(s.max)),
            ("min", num(s.min)),
            ("n", CValue::Num(s.n as f64)),
            ("name", crate::text(name)),
            ("rms", num(s.rms)),
        ]))
    };
    names(p, n)?.into_iter().zip(parts).map(one).collect::<Option<Vec<_>>>().map(CValue::Arr)
}

/// The members of a value of an outline fit; `None` when the kernel gave something else than an outline.
pub(crate) fn members(p: Primitive, r: &FitResult, report: &Report) -> Option<[(&'static str, CValue); 2]> {
    let sharp = p == Primitive::Rectangle && report.size == 0.0;
    let n = if p == Primitive::Slot || sharp { 4 } else { 8 };
    let segments = segments(p, n, &r.residuals, &report.segment_of)?;
    let of: Vec<f64> = report.segment_of.iter().map(|k| *k as f64).collect();
    let outline = obj([(size_key(p), num(report.size)), ("segments", segments)]);
    Some([("outline", outline), ("segment_of", nums(&of))])
}

/// Checks those members of a stored value whose feature is `f`, and `params.outline`.
pub(crate) fn check(p: Primitive, f: &FittedFeature, o: &Members, params: &Members) -> Result<(), TreeError> {
    let (FittedFeature::Slot { length, width, .. } | FittedFeature::Rectangle { length, width, .. }) = f else {
        return Err(wrong("the feature is no outline"));
    };
    let outline = exactly(o.get("outline"), "outline", &[size_key(p), "segments"])?;
    let size = number(outline, size_key(p))?;
    let n = match outline.get("segments") {
        Some(CValue::Arr(a)) => a.len(),
        _ => return Err(wrong("segments is not a list")),
    };
    let fits = match p {
        Primitive::Slot => size == length + width,
        _ => size >= 0.0 && 2.0 * size < *width && (n == 4) == (size == 0.0) && length >= width,
    };
    if !fits {
        return Err(wrong(&format!("{} is not that of the feature", size_key(p))));
    }
    let residuals = numbers(o, "residuals")?;
    let of = numbers(o, "segment_of")?;
    let is_segment = |x: &f64| *x >= 0.0 && *x < n as f64 && x.fract() == 0.0;
    if of.len() != residuals.len() || !of.iter().all(is_segment) {
        return Err(wrong("segment_of does not name a segment for each point"));
    }
    // In range and whole, so the conversions are exact.
    let of: Vec<usize> = of.into_iter().map(|x| x as usize).collect();
    if segments(p, n, &residuals, &of).as_ref() != outline.get("segments") {
        return Err(wrong("segments is not that of the residuals"));
    }
    let bad = || wrong("the options of the outline are not positive");
    if p == Primitive::Slot {
        let given = exactly(params.get("outline"), "params.outline", &["min_length_ratio", "width"])?;
        let width = given.get("width") == Some(&CValue::Null) || number(given, "width")? > 0.0;
        return if width && number(given, "min_length_ratio")? > 0.0 { Ok(()) } else { Err(bad()) };
    }
    let given = exactly(params.get("outline"), "params.outline", &["corner", "corner_radius"])?;
    let null = given.get("corner_radius") == Some(&CValue::Null);
    match text(given, "corner")? {
        "sharp" if null && n == 4 => Ok(()),
        "free" if null && n == 8 => Ok(()),
        "fixed" if !null && number(given, "corner_radius")? == size => Ok(()),
        _ => Err(wrong("the corner is not that of the feature")),
    }
}

/// Title and description of a command.
pub(crate) fn words(p: Primitive) -> (&'static str, &'static str) {
    if p == Primitive::Slot {
        (
            "Fit slot in a plane",
            "Projects a point set onto a plane and fits a slot with round ends in it by least squares of the distances from the nearest side or end.",
        )
    } else {
        (
            "Fit rectangle in a plane",
            "Projects a point set onto a plane and fits a rectangle, with sharp or rounded corners, in it by least squares of the distances from the nearest side or corner arc.",
        )
    }
}

/// The parameters of an outline command, and whether they are required.
pub(crate) fn params(p: Primitive) -> Vec<(&'static str, CValue, bool)> {
    if p == Primitive::Slot {
        let least = "Least distance of the end centres as a part of the width, 0.05 if omitted. A slot that is rounder is refused: its direction is undefined.";
        return vec![
            ("width", saying(within(length(), 0.0, MAX_LENGTH), "Given width; fitted too if omitted."), false),
            ("min_length_ratio", saying(within(ratio(), 1e-9, 1e9), least), false),
        ];
    }
    let CValue::Obj(mut corner) = described(
        "string",
        "The corners: `sharp`, `fixed` with the radius `corner_radius`, or `free` with a radius that is fitted, the same at all four.",
    ) else {
        return Vec::new();
    };
    corner.insert("enum".to_string(), strs(&CORNERS));
    let r = "Radius of `fixed` corners, for which it is required; less than half the width.";
    vec![("corner", CValue::Obj(corner), true), ("corner_radius", saying(within(length(), 0.0, MAX_LENGTH), r), false)]
}

/// The schema of the member `outline` of the result. `segment_of` is as long as the points and stands in
/// the project only.
pub(crate) fn result(p: Primitive) -> (&'static str, CValue) {
    let segment = object(
        &["max", "min", "n", "name", "rms"],
        vec![
            ("max", saying(length(), "Largest residual of its points.")),
            ("min", saying(length(), "Smallest residual of its points.")),
            ("n", described("integer", "Number of its points.")),
            ("name", described("string", "Which side or arc, seen along `d` from behind.")),
            ("rms", saying(length(), "Root mean square of the residuals of its points.")),
        ],
    );
    let all = "The sides and arcs, counter-clockwise about u x v of `frame` from the side at the right of `d`; each point belongs to the nearest one.";
    let d = if p == Primitive::Slot {
        "From end to end: the length of the feature, which is the distance of the end centres, and its width."
    } else {
        "Radius of the corners, 0 when they are sharp."
    };
    let list = saying(obj([("type", crate::text("array")), ("items", segment)]), all);
    let of = object(&[size_key(p), "segments"], vec![(size_key(p), saying(length(), d)), ("segments", list)]);
    ("outline", saying(of, "What the feature does not say of the outline."))
}
