//! The place of a part that was clicked: where the pointer meets it, and what `view.get_readout@1` says of that
//! place (REQ-VIZ.SHELL.DOCK.WINDOW-034). The picture gives the triangle; every number comes from the command.
use fid_canon::CValue;
use fid_view::draw::{cross, dot, sub, unit, Id, Point, Scene};
use fid_view::state::{Camera, Projection};

/// What was clicked.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Hit {
    /// A point of a cloud, by its number.
    Point(u32),
    /// A place on a surface, where the picture has it.
    On(Point),
}

/// The ray through a pixel of a view: where it starts, and its direction.
fn ray(camera: &Camera, [x, y]: [f64; 2], [w, h]: [f64; 2]) -> (Point, Point) {
    let forward = unit(sub(camera.target_m, camera.eye_m));
    let right = unit(cross(forward, camera.up));
    let up = cross(right, forward);
    let (across, high) = (2. * x / w - 1., 1. - 2. * y / h);
    let along = |a: f64, b: f64| -> Point { std::array::from_fn(|k| right[k] * a + up[k] * b) };
    match camera.projection {
        Projection::Perspective { fov_y_rad } => {
            let half = (fov_y_rad / 2.).tan();
            let off = along(across * half * w / h, high * half);
            (camera.eye_m, unit(std::array::from_fn(|k| forward[k] + off[k])))
        }
        Projection::Ortho { height_m } => {
            let half = height_m / 2.;
            let off = along(across * half * w / h, high * half);
            (std::array::from_fn(|k| camera.eye_m[k] + off[k]), forward)
        }
    }
}

/// Where a click meets what the picture has there. Beside the edge of a triangle, where the click still counts, it
/// is the nearest corner.
pub(crate) fn hit(scene: &Scene, camera: &Camera, id: Id, at: [f64; 2], size: [f64; 2]) -> Option<Hit> {
    let [_, sub_id] = id;
    if scene.points.iter().any(|(_, points)| points.iter().any(|p| p.id == id)) {
        return Some(Hit::Point(sub_id));
    }
    let of = |m: &fid_view::draw::Mesh| {
        let t = m.triangles.get(sub_id as usize).filter(|t| t.id == id);
        let t = t.or_else(|| m.triangles.iter().find(|t| t.id == id))?;
        m.triangle(t).map(|corners| corners.map(|v| v.position))
    };
    let corners = scene.meshes.iter().find_map(of)?;
    let (from, way) = ray(camera, at, size);
    let [a, b, c] = corners;
    let n = cross(sub(b, a), sub(c, a));
    let t = dot(n, sub(a, from)) / dot(n, way);
    let on: Point = std::array::from_fn(|k| from[k] + way[k] * t);
    let inside = [(a, b), (b, c), (c, a)].iter().all(|(p, q)| dot(n, cross(sub(*q, *p), sub(on, *p))) >= 0.);
    if t.is_finite() && inside {
        return Some(Hit::On(on));
    }
    // How far the ray passes a corner.
    let off = |p: &Point| {
        let d = cross(sub(*p, from), way);
        dot(d, d)
    };
    corners.into_iter().min_by(|p, q| off(p).total_cmp(&off(q))).map(Hit::On)
}

/// What the answer says, as texts of the kernel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Read {
    pub entity: String,
    pub index: u64,
    /// The measured point that was read, in the frame of its file, metres.
    pub sample_m: Point,
    pub coords: [String; 3],
    pub unit: String,
    /// Whether the deviation is that of the nearest measured point, and not of the place itself.
    pub nearest: bool,
    pub deviation: Option<Deviation>,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Deviation {
    pub field: String,
    /// None for a point that was not judged.
    pub value: Option<String>,
    /// Why there is no value.
    pub excluded: bool,
    /// Whether the value is inside its limits; none without a value or a limit.
    pub inside: Option<bool>,
    pub limits: [Option<String>; 2],
}

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}
fn text(v: &CValue, key: &str) -> Option<String> {
    match member(v, key)? {
        CValue::Str(s) => Some(s.clone()),
        _ => None,
    }
}

/// The value with its sign, also above zero: whoever reads one place has no key beside it that tells plus from minus.
pub(crate) fn signed(value: &str) -> String {
    let is_zero = value.chars().all(|c| matches!(c, '0' | '.' | '-'));
    if value.starts_with('-') || is_zero {
        value.to_string()
    } else {
        format!("+{value}")
    }
}

impl Read {
    /// Reads the answer of `view.get_readout@1`.
    pub fn of(v: &CValue) -> Option<Self> {
        let CValue::Arr(coords) = member(v, "coords")? else { return None };
        let [x, y, z] = coords.as_slice() else { return None };
        let CValue::Arr(sample) = member(v, "sample_m")? else { return None };
        let [CValue::Num(sx), CValue::Num(sy), CValue::Num(sz)] = sample.as_slice() else { return None };
        let CValue::Num(index) = member(v, "index")? else { return None };
        let deviation = member(v, "deviation");
        Some(Self {
            entity: text(v, "entity")?,
            index: *index as u64,
            sample_m: [*sx, *sy, *sz],
            coords: [text(x, "value")?, text(y, "value")?, text(z, "value")?],
            unit: text(x, "unit")?,
            nearest: member(v, "nearest_vertex") == Some(&CValue::Bool(true)),
            deviation: deviation.and_then(|d| {
                let against = text(d, "against_limits");
                Some(Deviation {
                    field: text(d, "field")?,
                    value: text(d, "value"),
                    excluded: text(d, "status").as_deref() == Some("EXCLUDED"),
                    inside: match against.as_deref() {
                        Some("INSIDE") => Some(true),
                        Some("OUTSIDE") => Some(false),
                        _ => None,
                    },
                    limits: ["lower", "upper"].map(|name| text(member(d, name)?, "value")),
                })
            }),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::worst::pixel;

    /// The way back from a pixel to the place that is seen there, for both projections.
    #[test]
    fn a_ray_through_a_pixel_meets_what_is_seen_there() {
        let place = [0.012, -0.004, 0.003];
        let size = [900., 500.];
        for projection in [Projection::Perspective { fov_y_rad: 0.7 }, Projection::Ortho { height_m: 0.05 }] {
            let mut camera = fid_view::state::default_view_state(900, 500).camera;
            (camera.eye_m, camera.target_m, camera.up) = ([0.1, -0.12, 0.09], [0.; 3], [0., 0., 1.]);
            camera.projection = projection;
            let at = pixel(&camera, place, size).unwrap();
            let (from, way) = ray(&camera, at, size);
            let off = cross(sub(place, from), way);
            assert!(dot(off, off).sqrt() < 1e-12, "{projection:?}: {off:?}");
        }
    }
}
