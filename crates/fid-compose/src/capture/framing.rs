//! How `fit:<standard view>` places the camera: as near as it can be with everything that is shown inside
//! the free part of the picture. A sphere around the parts, which `fit_camera` frames, is mostly empty for a
//! flat or a pointed part, and leaves it small and off the middle.
use fid_view::draw::{cross, dot, sub, unit, Point};
use fid_view::state::{Camera, Projection};

/// Free on every side, as a part of the shorter side of the free area.
const MARGIN: f64 = 0.05;
const STEPS: usize = 4;
/// Largest step between the cameras of a turn that are looked at, in degrees. In half a step a point at the
/// outside moves inwards by less than the margin.
const TURN_STEP: f64 = 15.;

/// The cameras to look at for `count` frames over `angle` degrees: total angle and number for
/// [`fid_capture::anim::turntable`], which leaves out the last one. Every frame when there are few, else the
/// arc that is really passed, once and to its very end.
pub(super) fn turn(angle: f64, count: u32) -> (f64, u32) {
    let frames = f64::from(count.max(1));
    let passed = (angle * (frames - 1.) / frames).clamp(-360., 360.);
    // Never few: a part far from the axis bows out of a short arc too.
    let steps = (passed.abs() / TURN_STEP).ceil().max(8.);
    if frames <= steps + 1. {
        (angle, count)
    } else {
        (passed * (steps + 1.) / steps, steps as u32 + 1)
    }
}

/// Points in boxes, so that the furthest one in a direction is found without looking at all of them: tens of
/// millions are looked at for every camera of a turn.
pub(super) struct Cloud {
    points: Vec<Point>,
    cells: Vec<Cell>,
}
struct Cell {
    corners: [Point; 8],
    from: usize,
    to: usize,
}
impl Cloud {
    /// Boxes along each side.
    const SIDE: usize = 16;

    /// Points that are not finite are left out: they are drawn nowhere.
    pub fn of(points: impl Iterator<Item = Point>) -> Self {
        let points: Vec<Point> = points.filter(|p| p.iter().all(|v| v.is_finite())).collect();
        let ends = |of: &[Point]| {
            of.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(low, high), p| {
                let k = |f: fn(f64, f64) -> f64, a: Point| std::array::from_fn(|i| f(a[i], p[i]));
                (k(f64::min, low), k(f64::max, high))
            })
        };
        let side = if points.len() < 4096 { 1 } else { Self::SIDE };
        // Boundaries with about as many points between any two of them, from a sample, so that a stray point far
        // away does not push all the others into one box.
        let every = (points.len() / 4096).max(1);
        let bounds: [Vec<f64>; 3] = std::array::from_fn(|k| {
            let mut sample: Vec<f64> = points.iter().step_by(every).map(|p| p[k]).collect();
            sample.sort_by(f64::total_cmp);
            (1..side).filter_map(|i| sample.get(i * sample.len() / side).copied()).collect()
        });
        let cell = |p: &Point| {
            let [a, b, c]: [usize; 3] = std::array::from_fn(|k| bounds[k].partition_point(|b| *b <= p[k]));
            (a * side + b) * side + c
        };
        // Where each box begins, and then every point into its box.
        let mut begin = vec![0usize; side * side * side + 1];
        for p in &points {
            if let Some(n) = begin.get_mut(cell(p) + 1) {
                *n += 1;
            }
        }
        for i in 1..begin.len() {
            begin[i] += begin[i - 1];
        }
        let mut next = begin.clone();
        let mut sorted = vec![[0.; 3]; points.len()];
        for p in &points {
            if let Some(at) = next.get_mut(cell(p)) {
                if let Some(place) = sorted.get_mut(*at) {
                    *place = *p;
                }
                *at += 1;
            }
        }
        let cells = begin.windows(2).filter(|w| w[0] < w[1]).map(|w| {
            let (low, high) = ends(sorted.get(w[0]..w[1]).unwrap_or_default());
            let corner = |c: usize| std::array::from_fn(|i| if c >> i & 1 == 1 { high[i] } else { low[i] });
            Cell { corners: std::array::from_fn(corner), from: w[0], to: w[1] }
        });
        Self { cells: cells.collect(), points: sorted }
    }

    /// The largest value of `f`, and where. In a box `f` has to be largest at a corner, as a linear function is
    /// and a quotient of two whose divisor stays positive.
    fn top(&self, f: impl Fn(Point) -> f64) -> (f64, Point) {
        let bound = |c: &Cell| c.corners.iter().map(|p| f(*p)).fold(f64::NEG_INFINITY, f64::max);
        let bounds: Vec<f64> = self.cells.iter().map(bound).collect();
        let first = bounds.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i);
        let mut best = (f64::NEG_INFINITY, [f64::NAN; 3]);
        for i in std::iter::once(first).chain(0..self.cells.len()) {
            let (Some(cell), Some(bound)) = (self.cells.get(i), bounds.get(i)) else { continue };
            if *bound > best.0 {
                for p in self.points.get(cell.from..cell.to).unwrap_or_default() {
                    let v = f(*p);
                    if v > best.0 {
                        best = (v, *p);
                    }
                }
            }
        }
        best
    }
}

/// Whether everything is at least three times as large as all but a few of its points: one in a thousand on
/// each side of each axis.
pub(super) fn strays(points: &[Point]) -> bool {
    let every = (points.len() / 8192).max(1);
    let (mut all, mut most) = (0f64, 0f64);
    for k in 0..3 {
        let of = || points.iter().map(|p| p[k]).filter(|v| v.is_finite());
        let (low, high) = of().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
        let mut sample: Vec<f64> = of().step_by(every).collect();
        sample.sort_by(f64::total_cmp);
        let cut = sample.len().div_ceil(1000);
        let (Some(a), Some(b)) = (sample.get(cut), sample.len().checked_sub(cut + 1).and_then(|i| sample.get(i)))
        else {
            return false;
        };
        all = all.max(high - low);
        most = most.max(b - a);
    }
    points.len() >= 1000 && all > 3. * most
}

/// What is left of a flat convex shape on the side of every plane that its normal points to. A plane is its
/// normal and its offset along it.
pub(super) fn cut(shape: &[Point], planes: &[(Point, f64)]) -> Vec<Point> {
    let mut left = shape.to_vec();
    for (normal, offset) in planes {
        let height: Vec<f64> = left.iter().map(|p| dot(*p, *normal) - offset).collect();
        let mut out = Vec::with_capacity(left.len() + 1);
        for (i, (a, ha)) in left.iter().zip(&height).enumerate() {
            let next = (i + 1) % left.len();
            let (Some(b), Some(hb)) = (left.get(next), height.get(next)) else { continue };
            if *ha >= 0. {
                out.push(*a);
            }
            if (*ha >= 0.) != (*hb >= 0.) {
                let t = ha / (ha - hb);
                out.push(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t));
            }
        }
        left = out;
    }
    left
}

/// Whether a convex shape and a rectangle (left, top, width, height) in the picture have a place in common: no
/// side of either has them on different sides.
pub(super) fn meets([x, y, w, h]: [f64; 4], shape: &[[f64; 2]]) -> bool {
    let corners = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]];
    let apart = |[u, v]: [f64; 2]| {
        let range = |all: &[[f64; 2]]| {
            let along = all.iter().map(|p| p[0] * u + p[1] * v);
            along.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), s| (a.min(s), b.max(s)))
        };
        let ((a, b), (c, d)) = (range(&corners), range(shape));
        b <= c || d <= a
    };
    let across = shape.iter().zip(shape.iter().cycle().skip(1)).map(|(a, b)| [a[1] - b[1], b[0] - a[0]]);
    // A side without a length separates nothing.
    let sides = across.filter(|a| *a != [0.; 2]);
    ![[1., 0.], [0., 1.]].into_iter().chain(sides).any(apart)
}

/// The corners of what a convex shape and a rectangle have in common.
pub(super) fn within([x, y, w, h]: [f64; 4], shape: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let flat: Vec<Point> = shape.iter().map(|p| [p[0], p[1], 0.]).collect();
    let sides = [([1., 0., 0.], x), ([-1., 0., 0.], -(x + w)), ([0., 1., 0.], y), ([0., -1., 0.], -(y + h))];
    cut(&flat, &sides).iter().map(|p| [p[0], p[1]]).collect()
}

/// Points all over a sphere: from every side it takes the same room, so a camera that keeps its distance
/// keeps it in the picture.
pub(super) fn around(centre: Point, radius: f64) -> impl Iterator<Item = Point> {
    let step = |i: i32, k: i32| f64::from(i / 7i32.pow(k as u32) % 7 - 3);
    (0..343).map(move |i| [step(i, 0), step(i, 1), step(i, 2)]).filter(|d| *d != [0.; 3]).map(move |d| {
        let d = unit(d);
        std::array::from_fn(|k| centre[k] + radius * d[k])
    })
}

/// Where the free area ends, as the tangent of the angle from the direction of view: right, left, up, down.
fn limits(fov_y: f64, [w, h]: [u32; 2], [left, right]: [f64; 2]) -> [f64; 4] {
    let (w, h) = (f64::from(w), f64::from(h));
    let per_px = 2. * (fov_y / 2.).tan() / h;
    let margin = MARGIN * (w - left - right).min(h);
    [w / 2. - right - margin, w / 2. - left - margin, h / 2. - margin, h / 2. - margin].map(|px| px * per_px)
}

/// Moves `start` without turning it. `cameras` are `start` itself or `start` turned with the part, and each of
/// them moves with it; `points` are seen by all. `reserved` pixels on the left and on the right are not free. The camera stays
/// where it is when there is nothing to frame.
///
/// In the axes of a camera a point is at `(a, b, z)`. It is left of the right limit `t` when `a - t z <= 0`.
/// Moving the camera by `(x, y, d)` makes that `a - t z <= x - t d`, so of all points only the largest
/// `a - t z` counts, for each of the four limits. Two opposite limits leave room for `x` as long as `d` is not
/// larger than what follows from both.
pub(super) fn closer(start: &mut Camera, cameras: &[Camera], points: &Cloud, size: [u32; 2], reserved: [f64; 2]) {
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
        let at = |p: Point| {
            let v = sub(p, c.eye_m);
            [dot(v, right), dot(v, up), dot(v, ahead)]
        };
        let sides: [fn([f64; 3]) -> f64; 4] = [|v| v[0], |v| -v[0], |v| v[1], |v| -v[1]];
        for (most, (side, t)) in most.iter_mut().zip(sides.into_iter().zip(limit)) {
            let furthest = points.top(|p| {
                let v = at(p);
                side(v) - t * v[2]
            });
            *most = most.max(furthest.0);
        }
        near = near.min(-points.top(|p| -at(p)[2]).0);
        far = far.max(points.top(|p| at(p)[2]).0);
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
            let at = |p: Point| {
                let v = sub(p, *eye);
                let z = dot(v, *forward) - ahead;
                [(dot(v, *right) - across) / z, (dot(v, *up) - above) / z, z]
            };
            let sides: [fn([f64; 3]) -> f64; 4] = [|v| v[0], |v| -v[0], |v| v[1], |v| -v[1]];
            for (end, side) in ends.iter_mut().zip(sides) {
                // A corner of a box can be behind the camera, though no point is.
                let (t, p) = points.top(|p| {
                    let v = at(p);
                    if v[2] > 0. {
                        side(v)
                    } else {
                        f64::INFINITY
                    }
                });
                if t > end.0 {
                    *end = (t, at(p)[2]);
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
                closer(&mut c, &seen, &Cloud::of(part().into_iter()), size, [reserved, 0.]);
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
        closer(&mut c, &all, &Cloud::of(points.iter().copied()), size, [560., 0.]);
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
        closer(&mut c, &seen, &Cloud::of(std::iter::empty()), [800, 600], [0.; 2]);
        assert_eq!(c.eye_m, [1., -1., 1.]);
        for points in [vec![[0.; 3]], vec![[0.; 3], [0.1, -0.1, 0.1]], vec![[1., -1., 1.]]] {
            let mut c = camera([1., -1., 1.]);
            closer(&mut c, &seen, &Cloud::of(points.into_iter()), [800, 600], [0.; 2]);
            assert!(c.near_m >= 0. && c.eye_m.iter().chain(&c.target_m).all(|v| v.is_finite()), "{c:?}");
        }
    }

    /// Any angle and number of frames: no frame of the turn loses a point, though only some are looked at.
    #[test]
    fn no_frame_of_a_turn_leaves_the_picture() {
        use fid_capture::anim::{turntable, Axis};
        use fid_view::state::default_view_state;
        let mut seed = 5u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        let (size, reserved) = ([1280, 720], 370.);
        let axis = Axis::new([0.; 3], [0., 0., 1.]).unwrap();
        for case in 0..400 {
            let angles = [
                5., 15., 15.1, -14., 30., 45., 90., -90., 180., 270., 300., 359., 360., 720., 1080., 1440., 2160.,
                2880., -3240., 3600.,
            ];
            let angle = angles[case % angles.len()];
            let count = [1, 2, 7, 24, 25, 26, 60, 181][case / angles.len() % 8];
            // A bar or a plate beside the axis, which is where a turn makes a difference.
            let half = [0.1 * next().abs() + 0.001, 0.1 * next().abs() + 0.001, 0.1 * next().abs() + 0.001];
            // Some lie far from the axis, where even a short turn is a long way.
            let off = if case % 3 == 0 { 5. } else { 0.2 };
            let centre = [off * next(), off * next(), 0.1 * next()];
            let corner =
                |c: usize| std::array::from_fn(|i| centre[i] + if c >> i & 1 == 1 { half[i] } else { -half[i] });
            let points: Vec<Point> = (0..8).map(corner).collect();
            let mut start = default_view_state(size[0], size[1]);
            start.camera = camera([1. + next(), -1. + next(), 1. + next()]);
            let (total, looked) = turn(angle, count);
            let seen: Vec<_> = turntable(&start, &axis, total, looked).unwrap().iter().map(|v| v.camera).collect();
            closer(&mut start.camera, &seen, &Cloud::of(points.iter().copied()), size, [reserved, 0.]);
            for (i, v) in turntable(&start, &axis, angle, count).unwrap().iter().enumerate() {
                for p in &points {
                    let [x, y] = pixel(&v.camera, *p, size);
                    let inside = x >= reserved && x <= 1280. && (0. ..=720.).contains(&y);
                    assert!(inside, "{angle} degrees, frame {i} of {count}: {x} {y}");
                }
            }
        }
    }

    /// A part far from the axis bows out of a short arc: the first and the last camera do not see it.
    #[test]
    fn a_short_turn_far_from_the_axis_is_looked_at_in_between() {
        use fid_capture::anim::{turntable, Axis};
        use fid_view::state::default_view_state;
        let (size, reserved) = ([1080, 1920], 400.);
        let axis = Axis::new([0.; 3], [0., 0., 1.]).unwrap();
        // Where the middle of the arc is the furthest right, and where it is the furthest up.
        for at in 0..48 {
            let a = (f64::from(at) * 7.5).to_radians();
            // As wide as makes it tight on both sides, beside a turn that goes up the picture.
            let points = [-0.11, 0.11].map(|w| [2.5 * a.cos() + w, 2.5 * a.sin(), 0.]);
            let mut start = default_view_state(size[0], size[1]);
            start.camera = camera([2.5 * a.cos(), 2.5 * a.sin(), 1.]);
            start.camera.target_m = [2.5 * a.cos(), 2.5 * a.sin(), 0.];
            start.camera.up = [0., 1., 0.];
            let (total, looked) = turn(15., 120);
            let seen: Vec<_> = turntable(&start, &axis, total, looked).unwrap().iter().map(|v| v.camera).collect();
            closer(&mut start.camera, &seen, &Cloud::of(points.into_iter()), size, [reserved, 0.]);
            for v in turntable(&start, &axis, 15., 120).unwrap() {
                for p in points {
                    let [x, y] = pixel(&v.camera, p, size);
                    assert!((reserved..=1080.).contains(&x) && (0. ..=1920.).contains(&y), "{at}: {x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_stray_point_is_noticed_and_a_long_part_is_not() {
        let part: Vec<Point> = (0..5000).map(|i| [f64::from(i) * 1e-4, f64::from(i % 7) * 1e-3, 0.]).collect();
        assert!(!strays(&part) && !strays(&part[..500]) && !strays(&[]));
        assert!(strays(&[part, vec![[0., 0., 5.]]].concat()));
    }

    #[test]
    fn a_triangle_meets_a_rectangle_or_passes_it() {
        let panel = [10., 10., 20., 20.];
        // Around all of it, a corner within, across without a corner within.
        for t in [
            [[-90., 0.], [90., 0.], [20., 200.]],
            [[25., 25.], [80., 80.], [80., 90.]],
            [[0., 15.], [50., 15.], [50., 16.]],
        ] {
            assert!(meets(panel, &t), "{t:?}");
        }
        // Beside it, and past a corner although the boxes around both overlap.
        for t in [[[40., 0.], [50., 0.], [50., 90.]], [[28., 50.], [50., 28.], [50., 50.]]] {
            assert!(!meets(panel, &t), "{t:?}");
        }
    }

    #[test]
    fn a_flight_never_goes_behind_the_legend() {
        let centre = [0.02, -0.01, 0.03];
        for (size, left) in [([1920, 1080], 562.), ([1080, 1920], 368.), ([1080, 1080], 368.)] {
            let framed = |eye: Point| {
                let mut view = fid_view::state::default_view_state(size[0], size[1]);
                view.camera = camera(eye);
                let seen = [view.camera];
                closer(&mut view.camera, &seen, &Cloud::of(around(centre, 0.1)), size, [left, 0.]);
                view
            };
            for other in [[1., 0., 0.], [0., 1., 0.]] {
                let ends = [framed([0., -1., 0.]), framed(other)];
                for view in fid_capture::anim::path(&ends, 31, Some(centre)).unwrap() {
                    for p in around(centre, 0.1) {
                        let [x, y] = pixel(&view.camera, p, size);
                        assert!(
                            x > left && x < f64::from(size[0]) && y > 0. && y < f64::from(size[1]),
                            "{size:?} {x} {y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_boxes_find_the_same_points_as_a_search_of_all() {
        let mut seed = 9u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        let points: Vec<Point> = (0..20_000).map(|_| [next(), 0.3 * next(), 0.]).collect();
        let cloud = Cloud::of(points.iter().copied().chain([[f64::NAN; 3], [f64::INFINITY, 0., 0.]]));
        assert!(cloud.cells.len() > 100);
        // A stray point far away leaves the others in as many boxes.
        let stray = Cloud::of(points.iter().copied().chain([[1e3; 3]]));
        let fullest = stray.cells.iter().map(|c| c.to - c.from).max().unwrap();
        assert!(fullest < 2000, "{fullest}");
        for _ in 0..200 {
            let d = [next(), next(), next()];
            let far = |p: Point| dot(p, d) / (2. + p[0]);
            assert_eq!(cloud.top(far).0, points.iter().map(|p| far(*p)).fold(f64::MIN, f64::max));
        }
    }
}
