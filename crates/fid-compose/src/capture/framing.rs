//! How `fit:<standard view>` places the camera: as near as it can be with everything that is shown inside
//! the free part of the picture. A sphere around the parts, which `fit_camera` frames, is mostly empty for a
//! flat or a pointed part, and leaves it small and off the middle.
use fid_view::draw::{cross, dot, sub, unit, Point};
use fid_view::state::{Camera, Projection};

/// Free on every side, as a part of the shorter side of the free area.
const MARGIN: f64 = 0.05;
const STEPS: usize = 4;
/// Cameras of a turn that are looked at. Between two of them a point moves by less than the margin.
pub(super) const TURN: u32 = 24;

/// Where the free area ends, as the tangent of the angle from the direction of view: right, left, up, down.
fn limits(fov_y: f64, [w, h]: [u32; 2], reserved: f64) -> [f64; 4] {
    let (w, h) = (f64::from(w), f64::from(h));
    let per_px = 2. * (fov_y / 2.).tan() / h;
    let margin = MARGIN * (w - reserved).min(h);
    [w / 2. - margin, w / 2. - reserved - margin, h / 2. - margin, h / 2. - margin].map(|px| px * per_px)
}

/// Moves `start` without turning it. `cameras` are `start` itself or `start` turned with the part, and each of
/// them moves with it; `points` are seen by all. `reserved` pixels on the left are not free. The camera stays
/// where it is when there is nothing to frame.
///
/// In the axes of a camera a point is at `(a, b, z)`. It is left of the right limit `t` when `a - t z <= 0`.
/// Moving the camera by `(x, y, d)` makes that `a - t z <= x - t d`, so of all points only the largest
/// `a - t z` counts, for each of the four limits. Two opposite limits leave room for `x` as long as `d` is not
/// larger than what follows from both.
pub(super) fn closer(start: &mut Camera, cameras: &[Camera], points: &[Point], size: [u32; 2], reserved: f64) {
    let Projection::Perspective { fov_y_rad } = start.projection else { return };
    let limit = limits(fov_y_rad, size, reserved);
    let mut most = [f64::NEG_INFINITY; 4];
    let (mut near, mut far) = (f64::INFINITY, f64::NEG_INFINITY);
    let axes = |c: &Camera| {
        let ahead = unit(sub(c.target_m, c.eye_m));
        let right = unit(cross(ahead, c.up));
        [right, cross(right, ahead), ahead]
    };
    for c in cameras {
        let [right, up, ahead] = axes(c);
        for p in points {
            let v = sub(*p, c.eye_m);
            let (a, b, z) = (dot(v, right), dot(v, up), dot(v, ahead));
            for (most, (side, t)) in most.iter_mut().zip([a, -a, b, -b].into_iter().zip(limit)) {
                *most = most.max(side - t * z);
            }
            (near, far) = (near.min(z), far.max(z));
        }
    }
    let [r, l, u, d] = most;
    let [tr, tl, tu, td] = limit;
    if !most.iter().chain([&near, &far]).all(|v| v.is_finite()) || tr + tl <= 0. || tu + td <= 0. {
        return;
    }
    // A line along the view or a single point would let the camera come as near as it likes.
    let depth = far - near;
    let ahead = (-(r + l) / (tr + tl)).min(-(u + d) / (tu + td)).min(near - (depth / 4.).max(far.abs() * 1e-3));
    if near - ahead <= 0. {
        return;
    }
    // In the middle of the room that is left. What is near looks larger, so that is not yet the middle of
    // the picture; a few steps from there lead to it, and stay inside the limits.
    let mut across = ((r + tr * ahead) - (l + tl * ahead)) / 2.;
    let mut above = ((u + tu * ahead) - (d + td * ahead)) / 2.;
    let seen: Vec<_> = cameras.iter().map(|c| (c.eye_m, axes(c))).collect();
    for _ in 0..STEPS {
        // The tangent and the depth of what is furthest right, left, up and down.
        let mut ends = [(f64::NEG_INFINITY, 0.); 4];
        for (eye, [right, up, forward]) in &seen {
            for p in points {
                let v = sub(*p, *eye);
                let z = dot(v, *forward) - ahead;
                let (a, b) = ((dot(v, *right) - across) / z, (dot(v, *up) - above) / z);
                for (end, t) in ends.iter_mut().zip([a, -a, b, -b]) {
                    if t > end.0 {
                        *end = (t, z);
                    }
                }
            }
        }
        // Moving by `x` changes the tangent of a point at depth `z` by `x / z`.
        let step = |(high, zh): (f64, f64), (low, zl): (f64, f64), centre: f64| {
            (high - low - 2. * centre) / (1. / zh + 1. / zl)
        };
        across += step(ends[0], ends[1], (tr - tl) / 2.);
        above += step(ends[2], ends[3], (tu - td) / 2.);
    }
    let [right, up, forward] = axes(start);
    let move_by: Point = std::array::from_fn(|k| right[k] * across + up[k] * above + forward[k] * ahead);
    let (near, far) = (near - ahead, far - ahead);
    // The target stays at the depth of the middle of what is shown.
    let middle = (near + far) / 2.;
    for k in 0..3 {
        start.eye_m[k] += move_by[k];
        start.target_m[k] = start.eye_m[k] + forward[k] * middle;
    }
    start.near_m = near * 0.5;
    start.far_m = far * 2.;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn camera(eye_m: Point) -> Camera {
        let projection = Projection::Perspective { fov_y_rad: 0.6 };
        Camera { eye_m, target_m: [0.; 3], up: [0., 0., 1.], projection, near_m: 0.1, far_m: 10. }
    }
    /// Where a point is in the picture, in pixels from the top left.
    fn pixel(c: &Camera, p: Point, [w, h]: [u32; 2]) -> [f64; 2] {
        let ahead = unit(sub(c.target_m, c.eye_m));
        let right = unit(cross(ahead, c.up));
        let v = sub(p, c.eye_m);
        let per_px = 2. * 0.3f64.tan() / f64::from(h);
        let at = |axis: Point| dot(v, axis) / dot(v, ahead) / per_px;
        [f64::from(w) / 2. + at(right), f64::from(h) / 2. - at(cross(right, ahead))]
    }
    /// A flat disc with a point high above its middle, as a flange with a hub.
    fn part() -> Vec<Point> {
        let rim = (0..360).map(|i| f64::from(i).to_radians()).map(|a| [0.1 * a.cos(), 0.1 * a.sin(), 0.]);
        rim.chain([[0., 0., 0.05]]).collect()
    }

    #[test]
    fn what_is_shown_touches_the_margin_and_is_in_the_middle() {
        for (size, reserved) in [([1920, 1080], 560.), ([1080, 1920], 400.), ([800, 600], 0.), ([400, 300], 200.)] {
            for eye in [[1., -1., 1.], [0.3, 0.1, 2.], [5., 0., 0.4]] {
                let mut c = camera(eye);
                let seen = [c];
                closer(&mut c, &seen, &part(), size, reserved);
                let at: Vec<_> = part().iter().map(|p| pixel(&c, *p, size)).collect();
                let range = |k: usize| at.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[k]), b.max(p[k])));
                let (free, high) = (f64::from(size[0]) - reserved, f64::from(size[1]));
                let margin = MARGIN * free.min(high);
                let ((left, right), (top, bottom)) = (range(0), range(1));
                let gaps = [left - reserved, f64::from(size[0]) - right, top, high - bottom];
                let least = gaps.into_iter().fold(f64::MAX, f64::min);
                assert!((least - margin).abs() < 1e-6, "{size:?} {eye:?} {gaps:?}");
                // Both gaps of a direction are alike, to a pixel.
                assert!((gaps[0] - gaps[1]).abs() < 1. && (gaps[2] - gaps[3]).abs() < 1., "{gaps:?}");
                let depths: Vec<_> =
                    part().iter().map(|p| dot(sub(*p, c.eye_m), unit(sub(c.target_m, c.eye_m)))).collect();
                assert!(depths.iter().all(|z| c.near_m < *z && *z < c.far_m));
            }
        }
    }

    #[test]
    fn a_camera_that_turns_with_the_part_keeps_it_inside() {
        let size = [1920, 1080];
        let turned = |c: &Camera, i: u32| {
            let (s, k) = f64::from(i * 15).to_radians().sin_cos();
            let turn = |p: Point| [p[0] * k - p[1] * s, p[0] * s + p[1] * k, p[2]];
            Camera { eye_m: turn(c.eye_m), target_m: turn(c.target_m), up: turn(c.up), ..*c }
        };
        // Not on the axis, so another side of it is the widest at another time.
        let points: Vec<Point> = part().into_iter().map(|p| [p[0] + 0.07, p[1], p[2]]).collect();
        let mut c = camera([1., -1., 1.]);
        let all: Vec<_> = (0..24).map(|i| turned(&c, i)).collect();
        closer(&mut c, &all, &points, size, 560.);
        let margin = MARGIN * 1080.;
        let mut least = f64::MAX;
        for i in 0..24 {
            for p in &points {
                let [x, y] = pixel(&turned(&c, i), *p, size);
                least = least.min(x - 560.).min(1920. - x).min(y).min(1080. - y);
            }
        }
        assert!((least - margin).abs() < 1e-6, "{least}");
    }

    #[test]
    fn nothing_and_next_to_nothing_do_not_move_the_camera_into_it() {
        let mut c = camera([1., -1., 1.]);
        let seen = [c];
        closer(&mut c, &seen, &[], [800, 600], 0.);
        assert_eq!(c.eye_m, [1., -1., 1.]);
        for points in [vec![[0.; 3]], vec![[0.; 3], [0.1, -0.1, 0.1]], vec![[1., -1., 1.]]] {
            let mut c = camera([1., -1., 1.]);
            closer(&mut c, &seen, &points, [800, 600], 0.);
            assert!(c.near_m >= 0. && c.eye_m.iter().chain(&c.target_m).all(|v| v.is_finite()), "{c:?}");
        }
    }
}
