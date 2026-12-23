//! Data-only, camera-relative glyphs for the ordinary mesh pass.
pub mod actor;
pub mod panel;
pub mod path;
pub mod stylus;
use crate::scene::idtab::{IdError, IdTable, Identity};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Mesh, Point},
    state::{Camera, Projection, ViewState},
};

fn bind(ids: &mut IdTable, identity: Identity) -> Result<u32, IdError> {
    match ids.render_id_of(identity) {
        Some(id) => Ok(id.get()),
        None => Ok(ids.register(Some(identity))?.get()),
    }
}
fn empty(entity: Uuid) -> Mesh {
    Mesh {
        entity,
        vertices: Vec::new(),
        triangles: Vec::new(),
        mode: Default::default(),
        cap_id: None,
        exaggeration: 1,
    }
}
fn offset(p: Point, d: Point, t: f64) -> Point {
    std::array::from_fn(|i| p[i] + t * d[i])
}
fn lerp(a: Point, b: Point, t: f64) -> Point {
    offset(a, sub(b, a), t)
}
struct Screen {
    cam: Camera,
    right: Point,
    up: Point,
    dir: Point,
    half: [f64; 2],
}
impl Screen {
    fn new(view: &ViewState) -> Self {
        let cam = view.camera;
        let dir = unit(sub(cam.target_m, cam.eye_m));
        let right = unit(cross(dir, cam.up));
        Self {
            cam,
            right,
            up: cross(right, dir),
            dir,
            half: [f64::from(view.viewport.width_px) / 2., f64::from(view.viewport.height_px) / 2.],
        }
    }
    fn depth(&self, p: Point) -> f64 {
        dot(sub(p, self.cam.eye_m), self.dir)
    }
    fn visible(&self, p: Point) -> bool {
        (self.cam.near_m..=self.cam.far_m).contains(&self.depth(p))
    }
    fn scale(&self, p: Point) -> f64 {
        match self.cam.projection {
            Projection::Ortho { height_m } => height_m / (2. * self.half[1]),
            Projection::Perspective { fov_y_rad } => self.depth(p) * (fov_y_rad / 2.).tan() / self.half[1],
        }
    }
    fn project(&self, p: Point) -> [f64; 2] {
        let rel = sub(p, self.cam.eye_m);
        [dot(rel, self.right) / self.scale(p), dot(rel, self.up) / self.scale(p)]
    }
    fn shift(&self, p: Point, [x, y]: [f64; 2]) -> Point {
        let m = self.scale(p);
        offset(offset(p, self.right, m * x), self.up, m * y)
    }
}
