//! Display clipping. Inside means dot(normal, point) >= offset.
use fid_view_state::{
    draw::{dot, Point},
    state::ClipPlane,
};

pub const MAX_PLANES: usize = 8;
pub const CAP_COLOUR: [f32; 3] = [0.7, 0.4, 0.1];
pub const HATCH_COLOUR: [f32; 3] = [0.25, 0.12, 0.04];

pub fn local_plane(plane: &ClipPlane, origin: Point) -> [f32; 4] {
    let [x, y, z] = plane.normal.map(|n| n as f32);
    [x, y, z, (dot(plane.normal, origin) - plane.offset_m) as f32]
}
pub fn clip_box(lower: Point, upper: Point) -> Option<[ClipPlane; 6]> {
    if (0..3).any(|i| !lower[i].is_finite() || !upper[i].is_finite() || lower[i] >= upper[i]) {
        return None;
    }
    Some(std::array::from_fn(|i| {
        let axis = i / 2;
        let mut normal = [0.; 3];
        normal[axis] = if i % 2 == 0 { 1.0 } else { -1.0 };
        ClipPlane { id: i as u32 + 1, normal, offset_m: if i % 2 == 0 { lower[axis] } else { -upper[axis] } }
    }))
}
