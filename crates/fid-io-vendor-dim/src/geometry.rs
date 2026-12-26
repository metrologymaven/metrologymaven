//! Points, curves and surfaces read from CAD interchange files (DXF, VDA-FS), in metres.
//!
//! These are ingest intermediates: they say what the file says. A polynomial curve or
//! surface keeps the file's own representation and is not refitted.

use std::collections::BTreeMap;

use fid_io_reg::UntrustedText;
use fid_types::Digest;

use crate::digest::Fields;
use crate::{DimFormat, FileUnit};

/// Domain-separation tag for canonical geometry digests (version 1).
const GEOMETRY_DIGEST_TAG: &[u8] = b"MM-DIM-GEOMETRY-V1\0";

/// One vertex of a polyline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolylineVertex {
    /// Location in metres.
    pub point_m: [f64; 3],
    /// Tangent of a quarter of the included angle of the arc from this vertex to the next
    /// about the polyline's normal; 0 is a straight segment, negative is clockwise.
    pub bulge: f64,
}

/// One segment of a piecewise polynomial curve: `sum(coefficients_m[i] * u^i)`, `0 <= u <= 1`.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveSegment {
    /// Coefficients in ascending powers of the local parameter, in metres.
    pub coefficients_m: Vec<[f64; 3]>,
}

/// One patch of a piecewise polynomial surface:
/// `sum(coefficients_m[i + j * order_u] * u^i * v^j)`, `0 <= u, v <= 1`.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfacePatch {
    /// Number of powers of `u`.
    pub order_u: u32,
    /// Number of powers of `v`.
    pub order_v: u32,
    /// `order_u * order_v` coefficients in metres, the power of `u` counting fastest.
    pub coefficients_m: Vec<[f64; 3]>,
}

/// The shape of one entity. Lengths are metres and angles radians in the file's world
/// coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum GeomShape {
    /// A point.
    Point([f64; 3]),
    /// An ordered set of points.
    PointSequence(Vec<[f64; 3]>),
    /// Points with a direction each, the direction as written.
    PointVectorSequence(Vec<([f64; 3], [f64; 3])>),
    /// A straight segment.
    Segment {
        /// First end.
        start_m: [f64; 3],
        /// Second end.
        end_m: [f64; 3],
    },
    /// A full circle.
    Circle {
        /// Centre.
        center_m: [f64; 3],
        /// Radius.
        radius_m: f64,
        /// Unit normal of its plane.
        normal: [f64; 3],
    },
    /// A circular arc: `center + radius * (cos(a) * x_axis + sin(a) * y_axis)`, `a` from
    /// `start_rad` up to `end_rad` (a full turn is added if the end is not above the start).
    Arc {
        /// Centre.
        center_m: [f64; 3],
        /// Radius.
        radius_m: f64,
        /// Direction of angle 0.
        x_axis: [f64; 3],
        /// Direction of a quarter turn.
        y_axis: [f64; 3],
        /// Start angle.
        start_rad: f64,
        /// End angle.
        end_rad: f64,
    },
    /// A face with three or four corners; a triangle repeats its third corner.
    Face {
        /// The corners in order.
        corners_m: [[f64; 3]; 4],
        /// Bit `n` is set if the edge after corner `n` is marked invisible.
        invisible_edges: u8,
    },
    /// Straight and circular segments through vertices.
    Polyline {
        /// The vertices in order.
        vertices: Vec<PolylineVertex>,
        /// True if a last segment runs from the last vertex to the first.
        closed: bool,
        /// Unit normal the bulges turn about; `None` for a polyline in space.
        normal: Option<[f64; 3]>,
    },
    /// A piecewise polynomial curve.
    PolynomialCurve {
        /// Global parameter values at the segment ends, one more than there are segments.
        params: Vec<f64>,
        /// The segments in order.
        segments: Vec<CurveSegment>,
    },
    /// A piecewise polynomial surface, untrimmed.
    PolynomialSurface {
        /// Global parameter values at the patch borders in the first direction.
        params_u: Vec<f64>,
        /// Global parameter values at the patch borders in the second direction.
        params_v: Vec<f64>,
        /// The patches, the first direction counting fastest.
        patches: Vec<SurfacePatch>,
    },
}

/// One entity of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct GeomEntity {
    /// The entity's name (VDA-FS) or handle (DXF).
    pub name: Option<UntrustedText>,
    /// The set (VDA-FS) or layer (DXF) it belongs to.
    pub group: Option<UntrustedText>,
    /// Its shape.
    pub shape: GeomShape,
}

/// The geometry of one CAD interchange file.
#[derive(Debug, Clone, PartialEq)]
pub struct GeometrySet {
    /// Source format.
    pub format: DimFormat,
    /// The unit the file's lengths were in.
    pub unit: FileUnit,
    /// The entities in file order.
    pub entities: Vec<GeomEntity>,
    /// Entities the reader met and did not carry, by the name the file gives them.
    pub skipped: BTreeMap<UntrustedText, u64>,
    /// Properties of carried entities that the shapes do not show, and readings that rest
    /// on a default, by reader-chosen name.
    pub notes: BTreeMap<&'static str, u64>,
    /// Untrusted header metadata.
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl GeometrySet {
    pub(crate) fn note(&mut self, name: &'static str) {
        let n = self.notes.entry(name).or_insert(0);
        *n = n.saturating_add(1);
    }

    /// The deterministic `D0` canonical ingest digest (`D-062`, `D-068` rule 4) over format,
    /// entities, skipped entities and notes. Header metadata is not part of it.
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Fields::new(GEOMETRY_DIGEST_TAG);
        h.str(self.format.id());
        h.len(self.entities.len());
        for e in &self.entities {
            h.opt_text(e.name.as_ref());
            h.opt_text(e.group.as_ref());
            shape(&mut h, &e.shape);
        }
        h.tally(&self.skipped);
        h.len(self.notes.len());
        for (k, n) in &self.notes {
            h.str(k);
            h.count(*n);
        }
        h.finish()
    }
}

fn shape(h: &mut Fields, s: &GeomShape) {
    match s {
        GeomShape::Point(p) => {
            h.byte(1);
            h.numbers(p);
        }
        GeomShape::PointSequence(p) => {
            h.byte(2);
            h.points(p);
        }
        GeomShape::PointVectorSequence(p) => {
            h.byte(3);
            h.len(p.len());
            for (p, v) in p {
                h.numbers(p);
                h.numbers(v);
            }
        }
        GeomShape::Segment { start_m, end_m } => {
            h.byte(4);
            h.numbers(start_m);
            h.numbers(end_m);
        }
        GeomShape::Circle { center_m, radius_m, normal } => {
            h.byte(5);
            h.numbers(center_m);
            h.number(*radius_m);
            h.numbers(normal);
        }
        GeomShape::Arc { center_m, radius_m, x_axis, y_axis, start_rad, end_rad } => {
            h.byte(6);
            h.numbers(center_m);
            h.number(*radius_m);
            h.numbers(x_axis);
            h.numbers(y_axis);
            h.number(*start_rad);
            h.number(*end_rad);
        }
        GeomShape::Face { corners_m, invisible_edges } => {
            h.byte(7);
            for c in corners_m {
                h.numbers(c);
            }
            h.byte(*invisible_edges);
        }
        GeomShape::Polyline { vertices, closed, normal } => {
            h.byte(8);
            h.len(vertices.len());
            for v in vertices {
                h.numbers(&v.point_m);
                h.number(v.bulge);
            }
            h.byte(u8::from(*closed));
            match normal {
                Some(n) => {
                    h.byte(1);
                    h.numbers(n);
                }
                None => h.byte(0),
            }
        }
        GeomShape::PolynomialCurve { params, segments } => {
            h.byte(9);
            h.list(params);
            h.len(segments.len());
            for s in segments {
                h.points(&s.coefficients_m);
            }
        }
        GeomShape::PolynomialSurface { params_u, params_v, patches } => {
            h.byte(10);
            h.list(params_u);
            h.list(params_v);
            h.len(patches.len());
            for p in patches {
                h.count(u64::from(p.order_u));
                h.count(u64::from(p.order_v));
                h.points(&p.coefficients_m);
            }
        }
    }
}
