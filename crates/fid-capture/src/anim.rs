//! Scripted cameras (`VIZ.CAPTURE.ANIM`): turntables and flights through saved views. The camera
//! of every frame is a pure f64 function of the parameters, without fused operations and with the
//! workspace's own sine and cosine, so it is the same on every machine (D0). Pixels are only the
//! same on the same adapter and driver.
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_num::{f, kdec::Decimal};
use fid_view_state::{
    draw::{cross, dot, sub, unit, Point},
    state::{Camera, Projection, ViewState},
};
use std::collections::BTreeMap;

pub const MAX_FRAMES: u32 = 3600;
pub const MAX_PIXELS: u64 = 8_000_000_000;
pub const FORMAT: &str = "capture-animation@1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimError {
    AnimationTooLarge,
    InvalidAxis,
    InvalidAngle,
    NoFrames,
    /// A path needs two views or more, all of one projection kind.
    InvalidPath,
}
impl std::fmt::Display for AnimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AnimationTooLarge => "AnimationTooLarge",
            Self::InvalidAxis => "InvalidAxis",
            Self::InvalidAngle => "InvalidAngle",
            Self::NoFrames => "NoFrames",
            Self::InvalidPath => "InvalidPath",
        })
    }
}
impl std::error::Error for AnimError {}

/// REQ-VIZ.CAPTURE.ANIM-005. The pixels are those of the stored frames.
pub fn check_size(frames: u64, width: u32, height: u32) -> Result<u32, AnimError> {
    if frames == 0 {
        return Err(AnimError::NoFrames);
    }
    let pixels = u64::from(width) * u64::from(height);
    if frames > u64::from(MAX_FRAMES) || frames.saturating_mul(pixels) > MAX_PIXELS {
        return Err(AnimError::AnimationTooLarge);
    }
    u32::try_from(frames).map_err(|_| AnimError::AnimationTooLarge)
}

/// A line through a point: `x,y,z:dx,dy,dz` in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    point: Point,
    dir: Point,
}
impl Axis {
    pub fn new(point: Point, dir: Point) -> Result<Self, AnimError> {
        let len = dot(dir, dir);
        if !point.iter().chain(&dir).all(|v| v.is_finite()) || !len.is_finite() || len < 1e-24 {
            return Err(AnimError::InvalidAxis);
        }
        Ok(Self { point, dir: unit(dir) })
    }
    /// `x,y,z:dx,dy,dz`: a point of the axis, whose coordinates are lengths, and its direction, which has no unit.
    /// A length without a unit is in metres, as in every stored command.
    pub fn parse(text: &str) -> Result<Self, AnimError> {
        let number = |s: &str| Decimal::parse(s.trim()).ok()?.to_f64().ok();
        let length = |s: &str| {
            let s = s.trim();
            // The longer names first: a millimetre ends like a metre.
            let units = [("mm", 1e3), ("cm", 1e2), ("um", 1e6), ("\u{b5}m", 1e6), ("\u{3bc}m", 1e6), ("m", 1.)];
            match units.iter().find_map(|(unit, per_m)| Some((s.strip_suffix(unit)?, per_m))) {
                Some((digits, per_m)) => Some(number(digits)? / per_m),
                None => match s.strip_suffix("in") {
                    Some(digits) => Some(number(digits)? * 0.0254),
                    None => number(s),
                },
            }
        };
        let triple = |s: &str, read: &dyn Fn(&str) -> Option<f64>| -> Option<Point> {
            s.split(',').map(read).collect::<Option<Vec<_>>>()?.try_into().ok()
        };
        let (point, dir) = text.split_once(':').ok_or(AnimError::InvalidAxis)?;
        Self::new(
            triple(point, &length).ok_or(AnimError::InvalidAxis)?,
            triple(dir, &number).ok_or(AnimError::InvalidAxis)?,
        )
    }
}

/// Total angle in decimal degrees, at most ten turns either way.
pub fn parse_angle(text: &str) -> Result<f64, AnimError> {
    let deg = Decimal::parse(text).ok().and_then(|d| d.to_f64().ok()).ok_or(AnimError::InvalidAngle)?;
    if deg == 0. || deg.abs() > 3600. {
        return Err(AnimError::InvalidAngle);
    }
    Ok(deg)
}

/// Sine and cosine of an angle in degrees, exact at every quarter turn.
fn sin_cos_deg(deg: f64) -> Option<(f64, f64)> {
    let turn = deg.rem_euclid(360.);
    let quarter = (turn / 90.).round();
    let rest = (turn - quarter * 90.) * (std::f64::consts::PI / 180.);
    let (s, c) = (f::sin(rest).ok()?, f::cos(rest).ok()?);
    Some(match quarter as u8 % 4 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    })
}

/// Rodrigues' formula.
fn rotate(v: Point, k: Point, (s, c): (f64, f64)) -> Point {
    let across = cross(k, v);
    let along = dot(k, v) * (1. - c);
    std::array::from_fn(|i| v[i] * c + across[i] * s + k[i] * along)
}

/// Frame `i` is the start camera rotated by `i * angle / frames` about the axis.
pub fn turntable(start: &ViewState, axis: &Axis, angle_deg: f64, frames: u32) -> Result<Vec<ViewState>, AnimError> {
    if frames == 0 {
        return Err(AnimError::NoFrames);
    }
    (0..frames)
        .map(|i| {
            if i == 0 {
                return Ok(start.clone());
            }
            let angle = f64::from(i) * angle_deg / f64::from(frames);
            let sc = sin_cos_deg(angle).ok_or(AnimError::InvalidAngle)?;
            let mut view = start.clone();
            let place = |p: Point| {
                let r = rotate(sub(p, axis.point), axis.dir, sc);
                std::array::from_fn(|k| r[k] + axis.point[k])
            };
            view.camera.eye_m = place(start.camera.eye_m);
            view.camera.target_m = place(start.camera.target_m);
            view.camera.up = rotate(start.camera.up, axis.dir, sc);
            Ok(view)
        })
        .collect()
}

type Quat = [f64; 4];
fn basis(c: &Camera) -> [Point; 3] {
    let dir = unit(sub(c.target_m, c.eye_m));
    let right = unit(cross(dir, c.up));
    [right, cross(right, dir), dir]
}
/// The rotation that takes the axes to `right`, `up` and `-dir`, scalar last.
fn quaternion([r, u, d]: [Point; 3]) -> Option<Quat> {
    let m = [[r[0], u[0], -d[0]], [r[1], u[1], -d[1]], [r[2], u[2], -d[2]]];
    let trace = m[0][0] + m[1][1] + m[2][2];
    let mut q = [0.; 4];
    if trace > 0. {
        let s = f::sqrt(trace + 1.).ok()? * 2.;
        q = [(m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s, s / 4.];
    } else {
        let i = (0..3).max_by(|&a, &b| m[a][a].total_cmp(&m[b][b]))?;
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let s = f::sqrt(1. + m[i][i] - m[j][j] - m[k][k]).ok()? * 2.;
        q[i] = s / 4.;
        q[j] = (m[j][i] + m[i][j]) / s;
        q[k] = (m[k][i] + m[i][k]) / s;
        q[3] = (m[k][j] - m[j][k]) / s;
    }
    Some(q)
}
fn slerp(a: Quat, b: Quat, t: f64) -> Option<Quat> {
    let mut cos: f64 = (0..4).map(|i| a[i] * b[i]).sum();
    let b = if cos < 0. { b.map(|v| -v) } else { b };
    cos = cos.abs().min(1.);
    let (wa, wb) = if cos > 1. - 1e-12 {
        (1. - t, t)
    } else {
        let angle = f::acos(cos).ok()?;
        let s = f::sin(angle).ok()?;
        (f::sin((1. - t) * angle).ok()? / s, f::sin(t * angle).ok()? / s)
    };
    Some(std::array::from_fn(|i| wa * a[i] + wb * b[i]))
}
/// `-dir` and `up` of a rotation.
fn axes([x, y, z, w]: Quat) -> (Point, Point) {
    let up = [2. * (x * y - z * w), 1. - 2. * (x * x + z * z), 2. * (y * z + x * w)];
    let back = [2. * (x * z + y * w), 2. * (y * z - x * w), 1. - 2. * (x * x + y * y)];
    (back, up)
}
/// The camera between two. With `around` the target keeps its place beside that point in the axes of the
/// picture, so that a free area beside a legend stays free while the camera turns.
fn between(a: &Camera, b: &Camera, t: f64, around: Option<Point>) -> Option<Camera> {
    let mix = |x: f64, y: f64| x + (y - x) * t;
    let (from, to) = (quaternion(basis(a))?, quaternion(basis(b))?);
    let turned = slerp(from, to, t)?;
    let (back, up) = axes(turned);
    let length = |c: &Camera| {
        let d = sub(c.target_m, c.eye_m);
        f::sqrt(dot(d, d)).ok()
    };
    let reach = mix(length(a)?, length(b)?);
    let target_m: Point = match around {
        None => std::array::from_fn(|i| mix(a.target_m[i], b.target_m[i])),
        Some(centre) => {
            let frame = |q: Quat| {
                let (back, up) = axes(q);
                [cross(up, back), up, back]
            };
            let beside = |c: &Camera, q: Quat| frame(q).map(|axis| dot(sub(c.target_m, centre), axis));
            let (p, q) = (beside(a, from), beside(b, to));
            let by: [f64; 3] = std::array::from_fn(|k| mix(p[k], q[k]));
            let now = frame(turned);
            std::array::from_fn(|i| centre[i] + (0..3).map(|k| by[k] * now[k][i]).sum::<f64>())
        }
    };
    let projection = match (a.projection, b.projection) {
        (Projection::Perspective { fov_y_rad: p }, Projection::Perspective { fov_y_rad: q }) => {
            Projection::Perspective { fov_y_rad: mix(p, q) }
        }
        (Projection::Ortho { height_m: p }, Projection::Ortho { height_m: q }) => {
            Projection::Ortho { height_m: mix(p, q) }
        }
        _ => return None,
    };
    Some(Camera {
        // On an arc around what is looked at: a straight line would pass it much nearer.
        eye_m: std::array::from_fn(|i| target_m[i] + back[i] * reach),
        target_m,
        up,
        projection,
        near_m: mix(a.near_m, b.near_m),
        far_m: mix(a.far_m, b.far_m),
    })
}

/// `frames` frames per pair of neighbours. Every saved view is shown exactly, and once: the first
/// pair has it at both ends, each later one only at its end. What is looked at and its distance move
/// linearly and orientations by spherical interpolation; clips, visibility and the rest change at a
/// saved view. With `around`, for views that were framed to show everything around that point, what is
/// looked at moves linearly in the axes of the picture instead.
pub fn path(views: &[ViewState], frames: u32, around: Option<Point>) -> Result<Vec<ViewState>, AnimError> {
    if views.len() < 2 || frames < 2 {
        return Err(AnimError::InvalidPath);
    }
    let mut out = Vec::with_capacity((views.len() - 1) * frames as usize);
    for (n, pair) in views.windows(2).enumerate() {
        let [a, b] = pair else { return Err(AnimError::InvalidPath) };
        for j in 0..frames {
            let (at, of) = if n == 0 { (j, frames - 1) } else { (j + 1, frames) };
            out.push(if at == 0 {
                a.clone()
            } else if at == of {
                b.clone()
            } else {
                let t = f64::from(at) / f64::from(of);
                let camera = between(&a.camera, &b.camera, t, around).ok_or(AnimError::InvalidPath)?;
                ViewState { camera, ..a.clone() }
            });
        }
    }
    Ok(out)
}

/// One stored frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// SHA-256 of the stored PNG.
    pub image: fid_types::Digest,
    /// SHA-256 of the pixels the renderer returned.
    pub render: fid_types::Digest,
    pub view: ViewState,
}

/// The canonical manifest of a sequence. `about` holds what is the same for every frame: the
/// request, the scene and colour-map digests, the size and the adapter. There is no time in it, so
/// the same animation on the same adapter gives the same digest.
pub fn manifest(about: BTreeMap<String, V>, frames: &[Frame]) -> Option<Vec<u8>> {
    let mut o = about;
    let text = |s: &str| V::Str(s.to_owned());
    let list = frames
        .iter()
        .map(|f| {
            let state = f.view.to_canonical_bytes().ok()?;
            let V::Obj(state) = fid_canon::parse(&state).ok()? else { return None };
            Some(V::Obj(BTreeMap::from([
                ("image".into(), text(f.image.as_str())),
                ("render_sha256".into(), text(f.render.as_str())),
                ("view_digest".into(), text(f.view.digest().ok()?.as_str())),
                ("camera".into(), state.get("camera")?.clone()),
            ])))
        })
        .collect::<Option<Vec<_>>>()?;
    o.insert("format".into(), text(FORMAT));
    o.insert("frame_count".into(), V::Num(frames.len() as f64));
    o.insert("frames".into(), V::Arr(list));
    to_canonical_bytes(&V::Obj(o)).ok()
}
