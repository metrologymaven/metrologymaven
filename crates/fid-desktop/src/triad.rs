//! The directions X, Y and Z of the project in the corner of the 3D view. It is an image over the
//! view, so it follows the camera without painting the panels again.
use fid_shell::Rgb8;
use fid_view::draw::{dot, sub, unit};
use fid_view::state::Camera;

/// The strokes of the letters X, Y and Z in a box from -1 to 1, y up.
const LETTERS: [&[[f64; 4]]; 3] = [
    &[[-0.7, -1., 0.7, 1.], [-0.7, 1., 0.7, -1.]],
    &[[-0.7, 1., 0., 0.], [0.7, 1., 0., 0.], [0., 0., 0., -1.]],
    &[[-0.7, 1., 0.7, 1.], [0.7, 1., -0.7, -1.], [-0.7, -1., 0.7, -1.]],
];

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Right, up and depth of each axis on the screen, each from -1 to 1.
pub(crate) fn directions(camera: &Camera) -> [[f64; 3]; 3] {
    let forward = unit(sub(camera.target_m, camera.eye_m));
    let right = unit(cross(forward, camera.up));
    let up = cross(right, forward);
    [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|axis| [dot(axis, right), dot(axis, up), dot(axis, forward)])
}

/// A square image with straight alpha, `side` pixels wide, on a plate when `plate` has a colour.
pub(crate) fn image(camera: &Camera, colours: [Rgb8; 3], plate: Option<Rgb8>, side: u32) -> Vec<u8> {
    let size = f64::from(side);
    let (middle, reach, letter, half) = (size / 2., size * 0.3, size * 0.05, size * 0.016);
    let mut axes: Vec<(f64, [u8; 3], Vec<[f64; 4]>)> = Vec::new();
    for (([x, y, depth], colour), strokes) in directions(camera).into_iter().zip(colours).zip(LETTERS) {
        let mut lines = vec![[middle, middle, middle + x * reach, middle - y * reach]];
        // An axis that points at the eye has its letter in the middle.
        let (cx, cy) = (middle + x * reach * 1.35, middle - y * reach * 1.35);
        lines.extend(
            strokes.iter().map(|[a, b, c, d]| [cx + a * letter, cy - b * letter, cx + c * letter, cy - d * letter]),
        );
        axes.push((depth, colour.to_array(), lines));
    }
    // The nearest axis last, so that it lies on top.
    axes.sort_by(|a, b| b.0.total_cmp(&a.0));
    let ground = plate.map_or([0; 4], |c| {
        let [r, g, b] = c.to_array();
        [r, g, b, 255]
    });
    let mut out = ground.repeat(side as usize * side as usize);
    for (i, px) in out.chunks_exact_mut(4).enumerate() {
        let at = [(i % side as usize) as f64 + 0.5, (i / side as usize) as f64 + 0.5];
        for (_, colour, lines) in &axes {
            let near = lines.iter().map(|l| distance(at, *l)).fold(f64::INFINITY, f64::min);
            let cover = (half + 0.5 - near).clamp(0., 1.);
            if let ([r, g, b, a], true) = (&mut *px, cover > 0.) {
                let under = f64::from(*a) / 255. * (1. - cover);
                let alpha = cover + under;
                for (c, new) in [r, g, b].into_iter().zip(colour) {
                    *c = ((f64::from(*new) * cover + f64::from(*c) * under) / alpha).round() as u8;
                }
                *a = (alpha * 255.).round() as u8;
            }
        }
    }
    out
}

fn distance([x, y]: [f64; 2], [ax, ay, bx, by]: [f64; 4]) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let long = dx * dx + dy * dy;
    let t = if long > 0. { (((x - ax) * dx + (y - ay) * dy) / long).clamp(0., 1.) } else { 0. };
    (x - ax - t * dx).hypot(y - ay - t * dy)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_axes_point_where_the_camera_sees_them() {
        let mut camera = fid_view::state::default_view_state(100, 100).camera;
        // From above, with Y up on the screen.
        (camera.eye_m, camera.target_m, camera.up) = ([0., 0., 1.], [0.; 3], [0., 1., 0.]);
        let red = |h: &str| Rgb8::parse_hex(h).unwrap();
        let colours = [red("#ff0000"), red("#00ff00"), red("#0000ff")];
        let image = image(&camera, colours, None, 100);
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&image[(y * 100 + x) * 4..][..4]).unwrap();
        assert_eq!(at(70, 50), [255, 0, 0, 255]);
        assert_eq!(at(50, 30), [0, 255, 0, 255]);
        assert_eq!(at(30, 50)[3], 0);
        assert_eq!(at(5, 5)[3], 0);
        let plate = super::image(&camera, colours, Some(red("#102030")), 100);
        assert_eq!(plate[..4], [0x10, 0x20, 0x30, 255]);
    }
}
