//! Flat, screen-fixed figures for the ordinary mesh pass: rectangles and filled outlines given in
//! viewport pixels from the top left corner. They face the camera just behind its near distance,
//! so they are unshaded, exact in colour and in front of the scene.
use super::{bind, empty, offset, sub, Screen};
use crate::scene::idtab::{IdError, IdTable, Identity};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, Paint, Rgb, Triangle, Vertex},
    state::ViewState,
};

/// Closed polylines. Winding number zero is outside.
pub type Contours = [Vec<[f64; 2]>];

pub struct Panel {
    screen: Screen,
    mesh: Mesh,
    id: u32,
    layer: u32,
}
impl Panel {
    pub fn new(entity: Uuid, view: &ViewState, ids: &mut IdTable) -> Result<Self, IdError> {
        let id = bind(ids, Identity::Entity(entity))?;
        Ok(Self { screen: Screen::new(view), mesh: empty(entity), id, layer: 0 })
    }
    /// What follows is drawn in front of what came before. At most 64 layers differ.
    pub fn raise(&mut self) {
        self.layer = (self.layer + 1).min(63);
    }
    fn quad(&mut self, corners: [[f64; 2]; 4], colour: Rgb, paint: Paint) {
        let near = self.screen.cam.near_m;
        let depth = near + (self.screen.cam.far_m - near).min(near) * 1e-3 * f64::from(64 - self.layer);
        let centre = offset(self.screen.cam.eye_m, self.screen.dir, depth);
        let [w, h] = self.screen.half;
        let normal = sub([0.; 3], self.screen.dir);
        let first = self.mesh.vertices.len() as u32;
        for [x, y] in corners {
            self.mesh.vertices.push(Vertex::at(self.screen.shift(centre, [x - w, h - y]), normal));
        }
        for corners in [[first, first + 1, first + 2], [first, first + 2, first + 3]] {
            let id = [self.id, self.mesh.triangles.len() as u32];
            self.mesh.triangles.push(Triangle { id, corners, colour, paint });
        }
    }
    pub fn rect(&mut self, at: [f64; 4], colour: Rgb) {
        // Lit, but it faces the light, so it has exactly this colour.
        self.painted(at, colour, Paint::Lit);
    }
    /// A rectangle in the pattern of `paint`.
    pub fn painted(&mut self, [x, y, w, h]: [f64; 4], colour: Rgb, paint: Paint) {
        if w > 0. && h > 0. {
            self.quad([[x, y], [x, y + h], [x + w, y + h], [x + w, y]], colour, paint);
        }
    }
    /// Fills by the nonzero rule: between two neighbouring vertex heights every edge is a straight
    /// line that crosses no other, so each inside span is a trapezoid.
    pub fn fill(&mut self, contours: &Contours, colour: Rgb) {
        let mut edges = Vec::new();
        let mut levels = Vec::new();
        for c in contours {
            for (i, &a) in c.iter().enumerate() {
                let b = c[(i + 1) % c.len()];
                if !a.iter().chain(&b).all(|v| v.is_finite()) {
                    return;
                }
                levels.push(a[1]);
                if a[1] < b[1] {
                    edges.push((a, b, 1));
                } else if a[1] > b[1] {
                    edges.push((b, a, -1));
                }
            }
        }
        levels.sort_by(f64::total_cmp);
        levels.dedup();
        for pair in levels.windows(2) {
            let [top, bottom] = [pair[0], pair[1]];
            let at = |a: [f64; 2], b: [f64; 2], y: f64| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]);
            let mut row: Vec<_> = edges
                .iter()
                .filter(|(a, b, _)| a[1] <= top && b[1] >= bottom)
                .map(|&(a, b, sign)| (at(a, b, top), at(a, b, bottom), sign))
                .collect();
            row.sort_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1)));
            let (mut winding, mut left) = (0, (0., 0.));
            for (x0, x1, sign) in row {
                if winding == 0 {
                    left = (x0, x1);
                }
                winding += sign;
                if winding == 0 {
                    self.quad([[left.0, top], [left.1, bottom], [x1, bottom], [x0, top]], colour, Paint::Lit);
                }
            }
        }
    }
    pub fn into_mesh(self) -> Mesh {
        self.mesh
    }
}
