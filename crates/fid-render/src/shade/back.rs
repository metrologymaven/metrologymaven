//! The back of a surface: the side from which the corners of a triangle run with the clock. It is drawn duller than the
//! front, and in a comparison grey and hatched, because the values belong to the front.
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, opacity, sub, unit, Mesh, Paint, Point},
    state::{Projection, ViewState},
};
use std::collections::HashMap;

/// What the key of a comparison says when a back may be seen...
pub const WORDS: &str = "Grey with slanted lines: back of a surface";
/// ...and when there is also a part without values in it, whose back has its own colour.
pub const WORDS_BESIDE: &str = "Grey with slanted lines, or dull: back of a surface";

/// The words that fit these parts.
pub fn words(parts: &[Mesh]) -> &'static str {
    let is_lit = |m: &Mesh| m.triangles.iter().any(|t| t.paint == Paint::Lit);
    if parts.iter().any(is_lit) {
        WORDS_BESIDE
    } else {
        WORDS
    }
}

/// Longest side of the small picture that [`is_seen`] looks at.
const SIDE: f64 = 480.;

/// Whether a back is seen in this view, outside the rectangle `covered` (left, top, width and height in pixels) and
/// not hidden by a surface in front. It looks at one point for each pixel of a small picture of the same view.
/// `None` when it was cancelled.
pub fn is_seen(
    parts: &[Mesh],
    view: &ViewState,
    covered: Option<[f64; 4]>,
    cancelled: &dyn Fn() -> bool,
) -> Option<bool> {
    let seen = look(parts, view, &|_| false, cancelled, &|x, y| {
        covered.is_none_or(|[l, t, w, h]| !(x >= l && x <= l + w && y >= t && y <= t + h))
    })?;
    Some(seen.back > 0)
}

/// How much is seen of what, in pixels of a small picture of a view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    pub front: u64,
    pub back: u64,
}

/// Counts what is seen of the surfaces of a scene from their front and from behind, what stands behind another surface left
/// out. `is_reversed` says of an element that its corners run around the back. `None` when it was cancelled.
pub fn count(
    parts: &[Mesh],
    view: &ViewState,
    is_reversed: &dyn Fn(Uuid) -> bool,
    cancelled: &dyn Fn() -> bool,
) -> Option<Seen> {
    look(parts, view, is_reversed, cancelled, &|_, _| true)
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Nothing,
    Front,
    Back,
}

/// `counts` says of a place in the picture, in its pixels, whether a back counts there.
fn look(
    parts: &[Mesh],
    view: &ViewState,
    is_reversed: &dyn Fn(Uuid) -> bool,
    cancelled: &dyn Fn() -> bool,
    counts: &dyn Fn(f64, f64) -> bool,
) -> Option<Seen> {
    let c = &view.camera;
    let dir = unit(sub(c.target_m, c.eye_m));
    let right = unit(cross(dir, c.up));
    let up = cross(right, dir);
    let size = [view.viewport.width_px, view.viewport.height_px].map(f64::from);
    let less = (SIDE / size[0].max(size[1])).min(1.);
    let [w, h] = size.map(|v| (v * less).ceil().max(1.));
    let ortho = matches!(c.projection, Projection::Ortho { .. });
    let ahead = |p: Point| dot(sub(p, c.eye_m), dir);
    // The renderer has no far end in perspective.
    let is_between = |far: f64| far >= c.near_m && (!ortho || far <= c.far_m);
    // Place in the picture, and how near it is: linear over a triangle in the picture in both projections.
    let project = |p: Point| -> Point {
        let (d, far) = (sub(p, c.eye_m), ahead(p));
        let (px, near) = match c.projection {
            Projection::Ortho { height_m } => (h / height_m, -far),
            Projection::Perspective { fov_y_rad } => (h / (2. * far * (fov_y_rad / 2.).tan()), 1. / far),
        };
        [w / 2. + dot(d, right) * px, h / 2. - dot(d, up) * px, near]
    };
    let counts = |x: f64, y: f64| counts(x * size[0] / w, y * size[1] / h);
    let mut nearest = vec![(f64::NEG_INFINITY, Side::Nothing); w as usize * h as usize];
    let mut through_backs = 0;
    // Corners and pixels that were looked at since it was last asked whether to go on.
    let mut looked = 0;
    // What is seen through hides nothing and comes last.
    for through in [false, true] {
        for m in parts {
            let alpha = opacity(view, m.entity);
            if alpha <= 0. || (alpha < 1.) != through {
                continue;
            }
            // Where a solid is cut its cut is filled.
            let is_filled = m.cap_id.is_some() && !view.clips.is_empty();
            let is_reversed = is_reversed(m.entity);
            for v in m.triangles.iter().filter_map(|t| m.triangle(t)) {
                looked += 1;
                if looked > 1 << 20 {
                    looked = 0;
                    if cancelled() {
                        return None;
                    }
                }
                let whole = v.map(|v| v.position);
                // Behind the eye nothing has a place in the picture. An orthographic view asks each point below.
                let cut = if ortho || whole.iter().all(|p| ahead(*p) >= c.near_m) {
                    whole.to_vec()
                } else {
                    before(&whole, |p| ahead(p) - c.near_m)
                };
                let Some((&first, rest)) = cut.split_first() else { continue };
                for pair in rest.windows(2) {
                    let world = [first, pair[0], pair[1]];
                    let [a, b, c] = world.map(project);
                    let across =
                        |a: Point, b: Point, x: f64, y: f64| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
                    let area = across(a, b, c[0], c[1]);
                    if area == 0. || !area.is_finite() {
                        continue;
                    }
                    // Rows count downwards, so the front runs the other way round.
                    let turned = (area > 0.) != is_reversed;
                    let span = |k: usize, max: f64| {
                        let lo = (a[k].min(b[k]).min(c[k]) - 0.5).ceil().clamp(0., max);
                        let hi = (a[k].max(b[k]).max(c[k]) + 0.5).floor().clamp(0., max);
                        lo as usize..hi as usize
                    };
                    let (rows, columns) = (span(1, h), span(0, w));
                    looked += rows.len() * columns.len();
                    for y in rows {
                        for x in columns.clone() {
                            let at = [x as f64 + 0.5, y as f64 + 0.5];
                            let share = [(b, c), (c, a), (a, b)].map(|(p, q)| across(p, q, at[0], at[1]) / area);
                            if share.iter().any(|s| *s < 0.) {
                                continue;
                            }
                            let near = share[0] * a[2] + share[1] * b[2] + share[2] * c[2];
                            let far = if ortho { -near } else { 1. / near };
                            let real = if ortho { share } else { [0, 1, 2].map(|k| share[k] * [a, b, c][k][2] * far) };
                            let p: Point = std::array::from_fn(|k| {
                                real[0] * world[0][k] + real[1] * world[1][k] + real[2] * world[2][k]
                            });
                            let is_cut = view.clips.iter().any(|c| dot(c.normal, p) < c.offset_m);
                            if is_cut || ortho && !is_between(far) {
                                continue;
                            }
                            let Some(there) = nearest.get_mut(y * w as usize + x) else { continue };
                            // On the outline front and back are equally near, and that is no back.
                            let near = if turned { near - near.abs() * 1e-9 } else { near };
                            if near <= there.0 {
                                continue;
                            }
                            let is_back = turned && !is_filled && counts(at[0], at[1]);
                            if !through {
                                *there = (near, if is_back { Side::Back } else { Side::Front });
                            } else if is_back {
                                through_backs += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    let of = |side| nearest.iter().filter(|p| p.1 == side).count() as u64;
    Some(Seen { front: of(Side::Front), back: of(Side::Back) + through_backs })
}

/// What of a convex shape is where `side` is not negative, its corners in the same order.
fn before(shape: &[Point], side: impl Fn(Point) -> f64) -> Vec<Point> {
    let mut out = Vec::with_capacity(4);
    for (i, &a) in shape.iter().enumerate() {
        let b = shape[(i + 1) % shape.len()];
        let (da, db) = (side(a), side(b));
        if da >= 0. {
            out.push(a);
        }
        if (da >= 0.) != (db >= 0.) {
            let t = da / (da - db);
            out.push(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t));
        }
    }
    out
}

/// Whether an edge of the mesh is not run along once each way by its triangles, so that there is a way to its back.
/// `None` when it was cancelled.
pub fn has_border(m: &Mesh, cancelled: &dyn Fn() -> bool) -> Option<bool> {
    let mut open: HashMap<[[u64; 3]; 2], i32> = HashMap::new();
    for (i, t) in m.triangles.iter().enumerate() {
        if i % (1 << 18) == 0 && cancelled() {
            return None;
        }
        let Some(v) = m.triangle(t) else { return Some(true) };
        let p = v.map(|v| v.position.map(|x| (x + 0.).to_bits()));
        for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
            if a == b {
                continue;
            }
            let (edge, way) = if a < b { ([a, b], 1) } else { ([b, a], -1) };
            let n = open.entry(edge).or_default();
            *n += way;
            if *n == 0 {
                open.remove(&edge);
            }
        }
    }
    Some(!open.is_empty())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use fid_render_oracle::fixtures::{cube, ortho, plane};
    use fid_view_state::state::{ClipPlane, TransparencyEntry};

    fn seen(parts: &[Mesh], view: &ViewState) -> bool {
        is_seen(parts, view, None, &|| false).unwrap()
    }
    fn border(m: &Mesh) -> bool {
        has_border(m, &|| false).unwrap()
    }
    const LENS: Projection = Projection::Perspective { fov_y_rad: 0.8 };

    /// What stands in front hides a back, unless it is seen through or cut away.
    #[test]
    fn a_back_behind_something_is_not_seen() {
        let mut view = ortho(320, 240);
        let mut sheet = plane(1, 0., [1.; 3]);
        sheet.triangles.iter_mut().for_each(|t| t.corners.swap(1, 2));
        assert!(seen(std::slice::from_ref(&sheet), &view));
        assert_eq!(is_seen(std::slice::from_ref(&sheet), &view, Some([0., 0., 320., 240.]), &|| false), Some(false));
        let both = [sheet, plane(2, 1., [1.; 3])];
        for projection in [view.camera.projection, LENS] {
            view.camera.projection = projection;
            assert!(!seen(&both, &view));
        }
        let mut cut = view.clone();
        cut.clips.push(ClipPlane { id: 1, normal: [0., 0., -1.], offset_m: -0.5 });
        assert!(seen(&both, &cut));
        let mut clear = view;
        clear.transparency.push(TransparencyEntry { entity: both[1].entity, alpha: 0.5 });
        assert!(seen(&both, &clear));
        clear.transparency[0].alpha = 1.;
        assert!(!seen(&both, &clear));
    }

    #[test]
    fn a_whole_part_shows_no_back_but_from_within() {
        let mut view = ortho(320, 240);
        let sheet = plane(1, 0., [1.; 3]);
        assert!(!seen(std::slice::from_ref(&sheet), &view) && border(&sheet));
        let mut below = view.clone();
        below.camera.eye_m[2] = -3.;
        assert!(seen(&[sheet], &below));
        let whole = cube();
        assert!(!border(&whole));
        for eye in [[0., 0., 3.], [3., 2., 1.], [-2., 2.5, -3.]] {
            for projection in [view.camera.projection, LENS] {
                (view.camera.eye_m, view.camera.projection) = (eye, projection);
                assert!(!seen(std::slice::from_ref(&whole), &view), "{eye:?}");
            }
        }
        view.camera.eye_m = [0., 0., 3.];
        let mut open = whole.clone();
        open.triangles.retain(|t| t.id[0] != 105);
        assert!(border(&open) && seen(&[open], &view));
        // A small one that is turned inwards, beside a large one that is not.
        let mut small = whole.clone();
        small.vertices.iter_mut().for_each(|v| v.position = v.position.map(|x| x * 0.2 + 0.0));
        small.vertices.iter_mut().for_each(|v| v.position[2] += 1.4);
        small.triangles.iter_mut().for_each(|t| t.corners.swap(0, 1));
        assert!(!border(&small) && seen(&[whole.clone(), small], &view));
        // The near end cuts the part open, in both projections.
        for projection in [ortho(320, 240).camera.projection, LENS] {
            view.camera.projection = projection;
            view.camera.near_m = 3.;
            assert!(seen(std::slice::from_ref(&whole), &view));
        }
        view.camera.near_m = 0.01;
        view.camera.eye_m = [0., 0., 0.5];
        assert!(seen(&[whole], &view));
    }

    /// Fronts that reach behind the eye are fronts, and far ends count only where the renderer has them.
    #[test]
    fn near_and_far_ends_are_those_of_the_picture() {
        let mut view = ortho(320, 240);
        view.camera.projection = LENS;
        (view.camera.eye_m, view.camera.target_m, view.camera.up) = ([0., 0., 0.1], [1., 0., 0.], [0., 0., 1.]);
        view.camera.near_m = 0.01;
        let mut sheet = plane(1, 0., [1.; 3]);
        assert!(!seen(std::slice::from_ref(&sheet), &view));
        sheet.triangles.iter_mut().for_each(|t| t.corners.swap(1, 2));
        assert!(seen(std::slice::from_ref(&sheet), &view));
        let mut far = ortho(320, 240);
        far.camera.far_m = 1.;
        assert!(!seen(std::slice::from_ref(&sheet), &far));
        far.camera.projection = LENS;
        assert!(seen(std::slice::from_ref(&sheet), &far));
        sheet.triangles = sheet.triangles.repeat(200);
        assert_eq!(is_seen(&[sheet], &far, None, &|| true), None);
    }
}
