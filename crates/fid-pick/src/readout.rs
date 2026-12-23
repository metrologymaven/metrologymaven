//! What is at a place of an element: its name and type, the coordinates in a frame, and the deviation of record
//! (`VIZ.PICK.READOUT`). Every number comes from f64 data of the document and is written by the kernel formatter;
//! nothing here reads a picture.
use super::*;
use fid_geo_dist::closest_on_triangle;
use fid_geo_frame::Transform;
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};

/// Digits after the point of a length in millimetres.
const DECIMALS: u8 = 4;

/// The deviations of an element, one for each vertex or point of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Deviations {
    pub field: Uuid,
    pub digest: String,
    /// The value of record, or why there is none: `NO_MATCH` or `EXCLUDED`.
    pub values: Vec<Result<f64, &'static str>>,
    /// The lower and the upper limit in metres, as far as there are any.
    pub limits: [Option<f64>; 2],
}

/// What is known of an element beside its geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct About {
    /// Untrusted text.
    pub name: String,
    pub kind: String,
    /// The frame that is asked for, by its ID or `none`, and where it puts the points of the element.
    pub frame: (String, Transform),
    pub deviations: Option<Deviations>,
}

/// The place that is asked about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum At {
    /// A vertex of a mesh or a point of a cloud.
    Index(u64),
    /// A place on or near the element, metres, in its own frame.
    Point(Point),
}

fn distance2(a: Point, b: Point) -> f64 {
    let d = sub(a, b);
    dot(d, d)
}

/// The sample of an element that stands for a place, with its position. On a mesh it is the nearest corner of the
/// nearest triangle: on a thin wall a corner of the other side can be nearer. Of equal ones the first.
fn sample(geometry: &GeometryElement, at: Point) -> Result<Option<(u64, Point)>, Error> {
    let nearest = |points: &mut dyn Iterator<Item = (u64, Option<Point>)>| -> Result<Option<(u64, Point)>, Error> {
        let mut best: Option<(f64, u64, Point)> = None;
        for (i, p) in points {
            let p = p.ok_or(Error::InvalidGeometry)?;
            let d = distance2(p, at);
            if best.is_none_or(|(least, _, _)| d < least) {
                best = Some((d, i, p));
            }
        }
        Ok(best.map(|(_, i, p)| (i, p)))
    };
    match geometry {
        GeometryElement::PointCloud(c) => nearest(&mut (0..c.len()).map(|i| (i, c.point(i)))),
        GeometryElement::PointSet(c) => nearest(&mut (0..c.len()).map(|i| (i, c.point(i)))),
        GeometryElement::Mesh(m) => {
            let mut best: Option<(f64, [u64; 3])> = None;
            for t in m.triangles() {
                let [Some(a), Some(b), Some(c)] = t.map(|i| m.vertex(i)) else { return Err(Error::InvalidGeometry) };
                // The box of a triangle tells at once that it is further away than the best one.
                let off = |k: usize| {
                    let (x, [a, b, c]) = (at[k], [a[k], b[k], c[k]]);
                    (a.min(b).min(c) - x).max(x - a.max(b).max(c)).max(0.)
                };
                let least = best.map_or(f64::INFINITY, |(d, _)| d);
                if off(0).powi(2) + off(1).powi(2) + off(2).powi(2) >= least {
                    continue;
                }
                let foot = closest_on_triangle(at, a, b, c).map_err(|_| Error::InvalidParams)?;
                if foot.dist2 < least {
                    best = Some((foot.dist2, t));
                }
            }
            let Some((_, corners)) = best else { return Ok(None) };
            nearest(&mut corners.into_iter().map(|i| (i, m.vertex(i))))
        }
        GeometryElement::CadBody(_) => Err(Error::InvalidGeometry),
    }
}

fn text(t: &str) -> V {
    V::Str(t.into())
}
fn obj<const N: usize>(pairs: [(&str, V); N]) -> BTreeMap<String, V> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// A length as the kernel writes it, with the formatter that wrote it and where the number comes from.
fn length(m: f64, unit: Unit, provenance: &str) -> Result<BTreeMap<String, V>, Error> {
    let decimals = match unit {
        Unit::M => DECIMALS + 3,
        Unit::Um => DECIMALS - 3,
        Unit::In => DECIMALS + 1,
        _ => DECIMALS,
    };
    let formatter = FormatterId::LENGTH_V1;
    let spec = FormatSpec { formatter, unit, precision: Precision::Decimals(decimals), limits: None };
    let written = format(m, &spec).map_err(|_| Error::InvalidGeometry)?;
    Ok(obj([
        ("value", text(&written.value)),
        ("unit", text(written.unit.symbol())),
        ("formatter_id", text(&written.formatter.to_string())),
        ("provenance", text(provenance)),
    ]))
}

/// The readout of a place as `view.get_readout@1` answers it.
pub fn readout(entity: Uuid, target: &Target, about: &About, at: At, unit: &str) -> Result<V, Error> {
    let unit = match unit {
        "mm" => Unit::Mm,
        "um" => Unit::Um,
        "in" => Unit::In,
        "m" => Unit::M,
        _ => return Err(Error::InvalidParams),
    };
    let position = |i: u64| match &target.geometry {
        GeometryElement::Mesh(m) => m.vertex(i),
        GeometryElement::PointCloud(c) => c.point(i),
        GeometryElement::PointSet(c) => c.point(i),
        GeometryElement::CadBody(_) => None,
    };
    let (index, sample, place) = match at {
        At::Index(i) => {
            let p = position(i).ok_or(Error::IndexOutOfRange)?;
            (i, p, p)
        }
        At::Point(p) if p.iter().all(|x| x.is_finite()) => {
            let (i, sample) = sample(&target.geometry, p)?.ok_or(Error::InvalidGeometry)?;
            // Between the points of a cloud there is nothing of it.
            (i, sample, if target.bvh.is_some() { p } else { sample })
        }
        At::Point(_) => return Err(Error::InvalidParams),
    };
    let (frame, pose) = &about.frame;
    let place = pose.apply_point(&place).map_err(|_| Error::InvalidGeometry)?;
    let coords = place.iter().map(|x| length(*x, unit, "document geometry").map(V::Obj)).collect::<Result<_, _>>()?;
    let asked = match at {
        At::Index(_) => sample,
        At::Point(p) => p,
    };
    let mut out = obj([
        ("entity", text(&entity.to_string())),
        ("name", V::Obj(obj([("text", text(&about.name)), ("untrusted", V::Bool(true))]))),
        ("kind", text(&about.kind)),
        ("frame", text(frame)),
        ("index", V::Num(index as f64)),
        ("sample_m", V::Arr(sample.map(V::Num).to_vec())),
        ("coords", V::Arr(coords)),
        ("nearest_vertex", V::Bool(asked != sample)),
        ("formatter_id", text(&FormatterId::LENGTH_V1.to_string())),
    ]);
    if let Some(d) = &about.deviations {
        let value = usize::try_from(index).ok().and_then(|i| d.values.get(i)).ok_or(Error::IndexOutOfRange)?;
        let mut said = match value {
            Ok(m) => length(*m, unit, "value of record")?,
            Err(_) => BTreeMap::new(),
        };
        said.insert("status".into(), text(value.err().unwrap_or("VALID")));
        said.insert("field".into(), text(&d.field.to_string()));
        said.insert("field_digest".into(), text(&d.digest));
        let [lower, upper] = d.limits;
        for (name, limit) in [("lower", lower), ("upper", upper)] {
            if let Some(m) = limit {
                said.insert(name.into(), V::Obj(length(m, unit, "limit of the deviation")?));
            }
        }
        // The value alone against its limits: no uncertainty is in it, so it is no decision about the part.
        let against = match value {
            Ok(m) if lower.is_some_and(|l| *m < l) || upper.is_some_and(|u| *m > u) => "OUTSIDE",
            Ok(_) if lower.or(upper).is_some() => "INSIDE",
            Ok(_) => "NO_LIMITS",
            Err(_) => "NO_VALUE",
        };
        said.insert("against_limits".into(), text(against));
        out.insert("deviation".into(), V::Obj(said));
    }
    Ok(V::Obj(out))
}
