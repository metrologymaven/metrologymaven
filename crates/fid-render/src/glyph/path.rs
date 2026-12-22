//! Constant-width measurement paths with a pick identity per program step.
use super::{bind, empty, lerp, sub, Screen};
use crate::scene::idtab::{DerivedId, IdError, IdTable, Identity, ViewOp};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, Point, Rgb, Triangle, Vertex},
    state::ViewState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveKind {
    Rapid,
    Approach,
    Touch,
    Scan,
    Retract,
}
#[derive(Clone, Copy, Debug)]
pub struct Stroke {
    pub token: &'static str,
    pub colour: Rgb,
    pub run_px: f64,
    pub gap_px: f64,
}
impl MoveKind {
    pub fn stroke(self) -> Stroke {
        let (token, colour, run_px, gap_px) = match self {
            Self::Rapid => ("move.rapid", [0.34, 0.62, 0.92], 15., 5.),
            Self::Approach => ("move.approach", [0.96, 0.55, 0.15], 9., 3.),
            Self::Touch => ("move.touch", [0.68, 0.32, 0.90], 3., 3.),
            Self::Scan => ("move.scan", [0.04, 0.75, 0.75], 24., 4.),
            Self::Retract => ("move.retract", [0.92, 0.27, 0.43], 6., 6.),
        };
        Stroke { token, colour, run_px, gap_px }
    }
}
pub struct Segment {
    pub from: usize,
    pub to: usize,
    pub kind: MoveKind,
    pub step: Uuid,
}
pub struct PathPolyline {
    pub vertices: Vec<Point>,
    pub segments: Vec<Segment>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidPath,
    Identity(IdError),
}

#[derive(Clone, Copy)]
pub struct Pen {
    pub width_px: f64,
}
impl Default for Pen {
    fn default() -> Self {
        Self { width_px: 2. }
    }
}
impl Pen {
    pub fn draw(&self, path: &PathPolyline, view: &ViewState, ids: &mut IdTable) -> Result<Vec<Mesh>, Error> {
        if !self.width_px.is_finite()
            || self.width_px <= 0.
            || path.vertices.iter().flatten().any(|x| !x.is_finite())
            || path.segments.iter().any(|s| s.from >= path.vertices.len() || s.to >= path.vertices.len())
        {
            return Err(Error::InvalidPath);
        }
        let screen = Screen::new(view);
        path.segments
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let id = bind(ids, Identity::Derived(DerivedId { source: s.step, op: ViewOp::Leader }))
                    .map_err(Error::Identity)?;
                let mut mesh = empty(s.step);
                line(
                    &mut mesh,
                    &screen,
                    [path.vertices[s.from], path.vertices[s.to]],
                    self.width_px,
                    s.kind.stroke(),
                    [id, i as u32],
                );
                Ok(mesh)
            })
            .collect()
    }
}
fn restrict(range: &mut [f64; 2], x: f64, dx: f64, min: f64, max: f64) -> bool {
    if dx == 0. {
        return x >= min && x <= max;
    }
    let a = (min - x) / dx;
    let b = (max - x) / dx;
    range[0] = range[0].max(a.min(b));
    range[1] = range[1].min(a.max(b));
    range[0] < range[1]
}
/// Clip before expanding dashes so a segment crossing the near plane has bounded work.
pub(super) fn line(mesh: &mut Mesh, screen: &Screen, [a, b]: [Point; 2], width: f64, stroke: Stroke, id: [u32; 2]) {
    phased(mesh, screen, [a, b], width, stroke, id, 0.);
}
pub(super) fn phased(
    mesh: &mut Mesh,
    screen: &Screen,
    [a, b]: [Point; 2],
    width: f64,
    stroke: Stroke,
    id: [u32; 2],
    phase: f64,
) {
    let mut limits = [0., 1.];
    if !restrict(&mut limits, screen.depth(a), screen.depth(b) - screen.depth(a), screen.cam.near_m, screen.cam.far_m) {
        return;
    }
    let [a, b] = limits.map(|u| lerp(a, b, u));
    let [x, y] = screen.project(a);
    let [mut dx, mut dy] = screen.project(b);
    dx -= x;
    dy -= y;
    let length = dx.hypot(dy);
    if !length.is_finite() || length <= f64::EPSILON {
        return;
    }
    let mut visible = [0., 1.];
    let [w, h] = screen.half.map(|n| n + width);
    if !restrict(&mut visible, x, dx, -w, w) || !restrict(&mut visible, y, dy, -h, h) {
        return;
    }
    let perpendicular = [-dy / length, dx / length];
    let (sa, sb) = (screen.scale(a), screen.scale(b));
    let at = |px: f64| {
        let fraction = px / length;
        lerp(a, b, fraction * sa / ((1. - fraction) * sb + fraction * sa))
    };
    let total = length * (visible[1] - visible[0]);
    let start = visible[0] * length;
    let cycle = stroke.run_px + stroke.gap_px;
    let mut cursor = -(start + phase).rem_euclid(cycle);
    let normal = sub([0.; 3], screen.dir);
    while cursor < total {
        let end = (cursor + stroke.run_px).min(total);
        if end > 0. {
            let i = mesh.vertices.len() as u32;
            for p in [at(start + cursor.max(0.)), at(start + end)] {
                for sign in [-0.5, 0.5] {
                    mesh.vertices.push(Vertex::at(screen.shift(p, perpendicular.map(|d| d * sign * width)), normal));
                }
            }
            for corners in [[i, i + 2, i + 1], [i + 1, i + 2, i + 3]] {
                mesh.triangles.push(Triangle { id, corners, colour: stroke.colour, paint: Default::default() });
            }
        }
        cursor += cycle;
    }
}
