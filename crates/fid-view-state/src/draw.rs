//! CPU-side presentation primitives, shared with the independent raster oracle.
//! Positions and deviations are metres. Colours are linear RGB. Never values of record.
use crate::state::{Camera, Projection, ViewState};
use fid_types::Digest;
use fid_uuid::Uuid;
use sha2::{Digest as _, Sha256};

pub type Point = [f64; 3];
pub type Rgb = [f32; 3];
pub type Id = [u32; 2];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum MeshDisplayMode {
    #[default]
    Shaded,
    ShadedEdges,
    Wireframe,
    HiddenLine,
    MatCap,
    Zebra,
    Curvature,
}

/// How the colour of a triangle is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Paint {
    /// A material: darker where the surface turns away from the viewer.
    #[default]
    Lit = 0,
    /// Data: the colour of a legend, the same on every slope.
    Flat = 1,
    /// Data beyond the range of its colour map: hatched with a darker line.
    Hatched = 3,
    /// No data: a chequer of the colour and [`NO_DATA_SECOND`].
    NoData = 5,
    /// Data outside its tolerance limits: the colour under crossed lines, [`outside_mark`].
    Outside = 9,
    /// Data below nominal, under level lines, [`level_mark`], so that a grey print shows on which side it lies.
    Below = 129,
    /// The same outside its tolerance limits: the crossed lines of [`Paint::Outside`] over the level ones.
    OutsideBelow = 137,
    /// Data of one band that the realistic look shows as a material. Lit like [`Paint::Lit`], but its back is that of
    /// data.
    Metal = 64,
}
impl Paint {
    /// Whether light falls on it.
    pub fn is_lit(self) -> bool {
        matches!(self, Self::Lit | Self::Metal)
    }
}

/// The crossed lines of [`Paint::Outside`] at a pixel of the picture, as linear grey; none where the
/// colour of the band is seen. The lines are dark with a light edge, so that they are seen on every
/// colour and in a grey print. They are fixed to the pixels: zooming neither thins nor merges them.
pub fn outside_mark(x: u32, y: u32) -> Option<f32> {
    let across = [(x % 12 + y % 12) % 12, (x % 12 + 12 - y % 12) % 12];
    if across.iter().any(|a| *a < 2) {
        Some(0.)
    } else {
        across.iter().any(|a| matches!(*a, 2 | 11)).then_some(1.)
    }
}

/// How many pixels deep a step in the picture is at least, for a contour to be drawn on it: a body
/// ends there before something that lies farther away.
pub const CONTOUR_STEP_PX: f64 = 12.;

/// The width of a contour in a picture of a height, in pixels: 2.5 at 1080, and wider than the lines
/// inside a body at every size.
pub fn contour_width(height: u32) -> f32 {
    (height as f32 * (2.5 / 1080.)).clamp(2.5, 8.)
}

/// The level lines of [`Paint::Below`] in a row of the picture, as linear grey; none where the colour of the band is
/// seen. Black on a light colour and white on a dark one. `width` is half the width of a line in pixels, which a
/// renderer takes from the size of the picture.
pub fn level_mark(y: u32, width: u32, colour: Rgb) -> Option<f32> {
    let tone = 0.2126 * colour[0] + 0.7152 * colour[1] + 0.0722 * colour[2];
    (y / width.max(1) % 7 < 2).then_some(if tone < 0.16 { 1. } else { 0. })
}

/// The second colour of the chequer of [`Paint::NoData`], in each linear channel (sRGB `0x60`).
pub const NO_DATA_SECOND: f32 = 0.116_970_67;

#[derive(Debug, Clone, Copy)]
pub struct Vertex {
    pub position: Point,
    pub normal: Point,
    pub deviation_m: f64,
}
impl Vertex {
    pub fn at(position: Point, normal: Point) -> Self {
        Self { position, normal, deviation_m: 0.0 }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Triangle {
    pub id: Id,
    pub corners: [u32; 3],
    pub colour: Rgb,
    pub paint: Paint,
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub entity: Uuid,
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<Triangle>,
    pub mode: MeshDisplayMode,
    /// Some only for closed solids with a ClipCap ID allocated by the scene.
    pub cap_id: Option<u32>,
    pub exaggeration: u16,
}

impl Mesh {
    pub fn triangle(&self, t: &Triangle) -> Option<[Vertex; 3]> {
        let [a, b, c] = t.corners.map(|i| self.vertices.get(i as usize).copied());
        Some([a?, b?, c?])
    }
    pub fn digest(&self) -> Digest {
        let mut hash = Sha256::new();
        hash.update(self.entity.as_bytes());
        hash.update(self.exaggeration.to_le_bytes());
        hash.update((self.mode as u32).to_le_bytes());
        hash.update(self.cap_id.unwrap_or(0).to_le_bytes());
        hash.update((self.vertices.len() as u64).to_le_bytes());
        for v in &self.vertices {
            for x in v.position.into_iter().chain(v.normal).chain([v.deviation_m]) {
                hash.update(x.to_le_bytes());
            }
        }
        hash.update((self.triangles.len() as u64).to_le_bytes());
        for t in &self.triangles {
            for x in t.corners.into_iter().chain(t.id) {
                hash.update(x.to_le_bytes());
            }
            for c in t.colour {
                hash.update(c.to_le_bytes());
            }
        }
        Digest::from_bytes(hash.finalize().into())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Sprite {
    pub id: Id,
    pub position: Point,
    pub colour: Rgb,
    pub size_px: u16,
}

#[derive(Debug, Default, Clone)]
pub struct Scene {
    pub meshes: Vec<Mesh>,
    pub points: Vec<(Uuid, Vec<Sprite>)>,
    /// Lines of nominal shapes. A picture with any must say so: nothing was measured there.
    pub lines: Vec<NominalLines>,
}

/// Where roundings of the nominal shape begin and end, on the surface that was compared with it.
#[derive(Debug, Clone, PartialEq)]
pub struct NominalLines {
    /// The body that they lie on. They are drawn only where it is seen.
    pub entity: Uuid,
    pub segments: Vec<NominalLine>,
    /// How far the surface may lie before or behind them along the view, in metres.
    pub within_m: f64,
}

/// A piece of such a line, in the frame of the body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NominalLine {
    pub ends: [Point; 2],
    /// The normal of the nominal shape there.
    pub normal: Point,
}
impl NominalLine {
    /// Whether its side of the shape is turned to the viewer. One on the far side of a thin wall lies
    /// close behind what is seen, and it is not part of that.
    pub fn is_turned_to(&self, camera: &Camera) -> bool {
        let to_viewer = match camera.projection {
            Projection::Perspective { .. } => sub(camera.eye_m, self.ends[0]),
            Projection::Ortho { .. } => sub(camera.eye_m, camera.target_m),
        };
        dot(self.normal, to_viewer) > 0.
    }
}

/// The width of a line of a nominal shape in a picture of a height, in pixels.
pub fn nominal_line_width(height: u32) -> f32 {
    (height as f32 * (1.2 / 1080.)).clamp(1.2, 1.5)
}
/// How much of the light under such a line is taken: it is paler than what is seen of the surface.
pub const NOMINAL_LINE_STRENGTH: f32 = 0.55;
/// Pixels by which the surface may lie farther from such a line than its own distance says.
pub const NOMINAL_LINE_NEAR_PX: f32 = 2.;

impl Scene {
    pub fn digest(&self) -> Digest {
        let mut hash = Sha256::new();
        hash.update(b"fid.display.1");
        hash.update((self.meshes.len() as u64).to_le_bytes());
        for m in &self.meshes {
            hash.update(m.digest().as_str().as_bytes());
        }
        for (id, cloud) in &self.points {
            hash.update(id.as_bytes());
            hash.update((cloud.len() as u64).to_le_bytes());
            for p in cloud {
                for x in p.id {
                    hash.update(x.to_le_bytes());
                }
                for x in p.position {
                    hash.update(x.to_le_bytes());
                }
                for x in p.colour {
                    hash.update(x.to_le_bytes());
                }
                hash.update(p.size_px.to_le_bytes());
            }
        }
        for l in &self.lines {
            hash.update(b"nominal lines");
            hash.update(l.entity.as_bytes());
            hash.update(l.within_m.to_le_bytes());
            hash.update((l.segments.len() as u64).to_le_bytes());
            for x in l.segments.iter().flat_map(|s| [s.ends[0], s.ends[1], s.normal]).flatten() {
                hash.update(x.to_le_bytes());
            }
        }
        Digest::from_bytes(hash.finalize().into())
    }
}

pub fn opacity(view: &ViewState, entity: Uuid) -> f64 {
    if view.visibility.iter().any(|v| v.entity == entity && !v.visible) {
        return 0.0;
    }
    view.transparency.iter().find(|v| v.entity == entity).map_or(1.0, |v| v.alpha)
}
pub fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
pub fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn unit(a: Point) -> Point {
    let len = dot(a, a).sqrt();
    if len == 0.0 {
        [0.; 3]
    } else {
        a.map(|x| x / len)
    }
}
