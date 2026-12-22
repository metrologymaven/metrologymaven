//! Project the convex components independently. Preserve dash phase over the tessellation.
use super::{Mesh, Point, Screen, Vertex};
use crate::glyph::{
    path::{phased, Stroke},
    sub,
};
type Sample = ([f64; 2], Point);

pub(super) fn hull(screen: &Screen, vertices: &[Vertex]) -> Vec<Sample> {
    let mut points: Vec<_> =
        vertices.iter().map(|v| v.position).filter(|&p| screen.visible(p)).map(|p| (screen.project(p), p)).collect();
    points.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])));
    points.dedup_by(|a, b| a.0 == b.0);
    let mut boundary = Vec::new();
    fn extend(out: &mut Vec<Sample>, chain: impl Iterator<Item = Sample>) {
        let start = out.len();
        for p in chain {
            while out.len() >= start + 2 {
                let [x, y] = out[out.len() - 2].0;
                let [u, v] = out[out.len() - 1].0;
                if (u - x) * (p.0[1] - y) > (v - y) * (p.0[0] - x) {
                    break;
                }
                out.pop();
            }
            out.push(p);
        }
        out.pop();
    }
    extend(&mut boundary, points.iter().copied());
    extend(&mut boundary, points.iter().copied().rev());
    if let Some(&p) = boundary.first() {
        boundary.push(p);
    }
    boundary
}
pub(super) fn draw(mesh: &mut Mesh, screen: &Screen, id: u32, contours: Vec<Vec<Sample>>) {
    let stroke = Stroke { token: "probe.approximate", colour: [0.96, 0.82, 1.], run_px: 6., gap_px: 4. };
    let mut top: Option<Sample> = None;
    for contour in contours {
        let mut phase = 0.;
        for pair in contour.windows(2) {
            let [x, y] = pair[0].0;
            if top.is_none_or(|p| p.0[1] < y) {
                top = Some(pair[0]);
            }
            phased(mesh, screen, [pair[0].1, pair[1].1], 2., stroke, [id, u32::MAX], phase);
            phase += (pair[1].0[0] - x).hypot(pair[1].0[1] - y);
        }
    }
    if let Some(([x, y], p)) = top {
        let anchor = screen.shift(
            p,
            [
                x.clamp(-(screen.half[0] - 45.).max(0.), (screen.half[0] - 45.).max(0.)) - x - 44.,
                (screen.half[1] - y - 12.).min(6.),
            ],
        );
        label(mesh, screen, anchor, id);
    }
}
/// Five-row bitmap for the literal APPROXIMATE. Always travels with the ghost geometry.
fn label(mesh: &mut Mesh, screen: &Screen, p: Point, id: u32) {
    let a = [2, 5, 7, 5, 5];
    let cap_p = [6, 5, 6, 4, 4];
    let glyphs = [
        a,
        cap_p,
        cap_p,
        [6, 5, 6, 5, 5],
        [2, 5, 5, 5, 2],
        [5, 5, 2, 5, 5],
        [7, 2, 2, 2, 7],
        [5, 7, 7, 5, 5],
        a,
        [7, 2, 2, 2, 2],
        [7, 4, 6, 4, 7],
    ];
    for (letter, rows) in glyphs.iter().enumerate() {
        for (r, mask) in rows.iter().enumerate() {
            for c in 0..3 {
                if mask & (4 >> c) == 0 {
                    continue;
                }
                let (x, y) = ((letter * 8 + c * 2) as f64, (8 - r * 2) as f64);
                let i = mesh.vertices.len() as u32;
                for q in [[x, y], [x + 2., y], [x, y + 2.], [x + 2., y + 2.]] {
                    mesh.vertices.push(Vertex::at(screen.shift(p, q), sub([0.; 3], screen.dir)));
                }
                for corners in [[i, i + 1, i + 2], [i + 1, i + 3, i + 2]] {
                    mesh.triangles.push(super::Triangle {
                        id: [id, u32::MAX],
                        corners,
                        colour: [1.; 3],
                        paint: Default::default(),
                    });
                }
            }
        }
    }
}
