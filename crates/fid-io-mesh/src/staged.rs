//! Reads any payload staged by an importer of this crate back into a GEO element in metres.
//!
//! STL, PLY and OBJ payloads hold source coordinates: the unit is the one resolved at import and
//! recorded in the provenance (`IO.REG.PROV`). A 3MF payload holds metres and the transforms of its
//! build item and components, which are applied here.
//!
//! An STL file has no shared vertices, and its payload keeps the three vertices of each triangle as
//! read. A mesh of loose triangles has no neighbours, so no holes, no connected parts and no normal
//! at an edge. Reading it back therefore joins the vertices with equal coordinates: no vertex moves
//! and no triangle changes shape.

use crate::tmf::{self, Transform};
use crate::{stl, BuiltGeometry, BuiltMesh, BuiltPointSet, MeshImportCounts, SourcePrecision};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{AttributeSet, FrameRef, Mesh, PointBuffer, PointSet};
use fid_io_reg::env::import::{Counted, ElementSize};
use fid_io_reg::report::{Code, ReportBuilder};
use fid_io_reg::{Budget, IoError, Position, UntrustedText};
use std::collections::BTreeMap;

/// The magic bytes of a staged point set (`IO.MESH.PLY` vertex-only files).
pub const POINTS_MAGIC: &[u8; 8] = b"FIDPTS01";

/// A staged element read back.
#[derive(Debug, Clone)]
pub enum Staged {
    /// A `geo.mesh` payload.
    Mesh(Mesh),
    /// A `geo.point_set` payload.
    Points(PointSet),
}

impl Staged {
    /// The source of the PLY writer, which takes meshes and point sets.
    pub fn into_built(self) -> BuiltGeometry {
        let counts = |vertices, faces| MeshImportCounts {
            vertices,
            faces,
            degenerate_faces: 0,
            non_manifold_edges: 0,
            unreferenced_vertices: if faces == 0 { vertices } else { 0 },
        };
        let source_precision = SourcePrecision::F64;
        let custom_attrs = BTreeMap::new();
        match self {
            Staged::Mesh(mesh) => {
                let counts = counts(mesh.vertex_count(), mesh.triangle_count());
                BuiltGeometry::Mesh(BuiltMesh { mesh, source_precision, counts, custom_attrs })
            }
            Staged::Points(points) => {
                let counts = counts(points.len(), 0);
                BuiltGeometry::PointSet(BuiltPointSet { points, source_precision, counts, custom_attrs })
            }
        }
    }
}

/// The size of a mesh in the unit of its coordinates.
pub(crate) fn mesh_size(mesh: &Mesh) -> ElementSize {
    placed_size(mesh, &[])
}

/// The size of a mesh where the transforms of a 3MF item place it.
pub(crate) fn placed_size(mesh: &Mesh, frames: &[Transform]) -> ElementSize {
    let at = |i| mesh.vertex(i).map(|p| moved(p, frames));
    ElementSize::around(Counted::Triangles, mesh.triangle_count(), (0..mesh.vertex_count()).filter_map(at))
}

/// What is wrong with the triangles of an imported mesh. All of them are kept.
pub(crate) fn warn_of_faults(counts: &MeshImportCounts, report: &mut ReportBuilder) {
    let faults = [
        (
            "degenerate_faces",
            counts.degenerate_faces,
            "triangles have no area (corners at one point, or all on one line). They were imported as they are",
        ),
        (
            "non_manifold_edges",
            counts.non_manifold_edges,
            "edges have more than two triangles. They were imported as they are",
        ),
    ];
    for (code, count, what) in faults {
        if let (1.., Ok(code)) = (count, Code::new(code)) {
            report.warn(&code, None, &UntrustedText::new(&format!("{count} {what}; mesh.repair@1 can mend the mesh")));
        }
    }
}

fn moved(p: [f64; 3], frames: &[Transform]) -> [f64; 3] {
    frames.iter().rev().fold(p, |p, m| apply(m, p))
}

fn malformed(byte: usize, reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(u64::try_from(byte).unwrap_or(u64::MAX)), reason }
}

fn eight(bytes: &[u8], at: usize) -> Result<[u8; 8], IoError> {
    at.checked_add(8)
        .and_then(|end| bytes.get(at..end))
        .and_then(|s| s.try_into().ok())
        .ok_or(IoError::TruncatedFile { at: Position::byte(u64::try_from(at).unwrap_or(u64::MAX)) })
}

/// Reads the payload of an element that `import.mesh_stl@1`, `import.mesh_ply@1`,
/// `import.mesh_obj@1` or `import.mesh_3mf@1` staged, in metres and in `frame`.
pub fn decode(bytes: &[u8], unit: LengthUnit, frame: FrameRef, budget: &mut Budget) -> Result<Staged, IoError> {
    match bytes.get(..8) {
        Some(b"FIDSTL01" | b"FIDSTL02") => {
            let read = stl::decode_staged_geometry(bytes, unit, frame, SourcePrecision::F64, budget)?;
            // Joined by place, bodies that touch are one, with more than two triangles at an edge.
            if bytes.starts_with(stl::JOINED_BY_PLACE) && read.mesh.facts().nonmanifold_edges > 0 {
                let Staged::Mesh(loose) = decode_as_in_file(bytes, unit, frame, budget)? else {
                    return Err(malformed(0, "loose_mesh"));
                };
                return joined(loose, budget).map(Staged::Mesh);
            }
            joined(read.mesh, budget).map(Staged::Mesh)
        }
        Some(b"FID3MF01") => {
            let item = tmf::decode_item(bytes, budget).map_err(|e| malformed(0, e.code))?;
            placed(&item.geometry, &item.frames, frame, budget).map(Staged::Mesh)
        }
        Some(m) if m == POINTS_MAGIC => points(bytes, unit, frame, budget).map(Staged::Points),
        _ => Err(malformed(0, "unknown_staged_payload")),
    }
}

/// As [`decode`], with the corners of an STL file as they are in the file: three vertices of its own for each
/// triangle, also where the import has given those at one place one number. For a reader that has to find out
/// itself which triangles are neighbours: two bodies that touch have corners at one place too. (Where a file has
/// 0 and -0 at one place, both have the sign of the first.)
pub fn decode_as_in_file(
    bytes: &[u8],
    unit: LengthUnit,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<Staged, IoError> {
    if !bytes.starts_with(stl::JOINED_BY_PLACE) {
        return match bytes.get(..8) {
            Some(b"FIDSTL01") => stl::decode_staged_geometry(bytes, unit, frame, SourcePrecision::F64, budget)
                .map(|read| Staged::Mesh(read.mesh)),
            _ => decode(bytes, unit, frame, budget),
        };
    }
    let mesh = stl::decode_staged_geometry(bytes, unit, frame, SourcePrecision::F64, budget)?.mesh;
    let count = mesh.triangle_count();
    budget.charge_alloc(count.saturating_mul(4 * 24), Position::byte(0))?;
    let room = usize::try_from(count).map_err(|_| malformed(16, "face_count_overflow"))?;
    let (mut points, mut faces) = (Vec::with_capacity(room.saturating_mul(3)), Vec::with_capacity(room));
    for (t, i) in mesh.triangles().zip(0u64..) {
        for v in t {
            points.push(mesh.vertex(v).ok_or(malformed(0, "vertex_missing"))?);
        }
        faces.push([3 * i, 3 * i + 1, 3 * i + 2]);
    }
    Mesh::from_points(frame, &points, &faces).map(Staged::Mesh).map_err(|_| malformed(0, "loose_mesh"))
}

/// A mesh of loose triangles, as an STL file has them, with its equal vertices joined, in order of first use. Where
/// more than two triangles would then meet at an edge, only those are joined that are one corner of a surface, so
/// that bodies that touch keep vertices of their own. Any other mesh is as it was: its vertices have the numbers of
/// its file, and whoever asks for the side of a point joins its pieces for that ([`fid_geo_dist::surface`]).
fn joined(mesh: Mesh, budget: &mut Budget) -> Result<Mesh, IoError> {
    // One that was turned round has the corners of each triangle in another order.
    let loose = mesh.triangles().zip(0u64..).all(|([a, b, c], i)| {
        let own = 3 * i..3 * i + 3;
        a != b && b != c && c != a && [a, b, c].iter().all(|v| own.contains(v))
    });
    if !loose || mesh.vertex_count() != 3 * mesh.triangle_count() || mesh.vertex_attrs() != &AttributeSet::default() {
        return Ok(mesh);
    }
    budget.charge_alloc(mesh.vertex_count().saturating_mul(96), Position::byte(0))?;
    let too_many = || malformed(0, "too_many_vertices");
    let by_place = merged(&mesh, &fid_geo_dist::surface::places(&mesh).ok_or_else(too_many)?)?;
    if by_place.facts().nonmanifold_edges == 0 {
        return Ok(by_place);
    }
    merged(&mesh, &fid_geo_dist::surface::joined(&mesh).ok_or_else(too_many)?.same)
}

/// The mesh with one vertex for all those that have the same `first`.
fn merged(mesh: &Mesh, first: &[u32]) -> Result<Mesh, IoError> {
    let mut kept = Vec::new();
    let mut place: Vec<u64> = Vec::with_capacity(first.len());
    for (start, i) in first.iter().zip(0u32..) {
        if *start == i {
            place.push(u64::try_from(kept.len()).unwrap_or(u64::MAX));
            kept.push(mesh.vertex(u64::from(i)).ok_or(malformed(0, "vertex_missing"))?);
        } else {
            place.push(place.get(*start as usize).copied().ok_or(malformed(0, "vertex_missing"))?);
        }
    }
    let to = |v: u64| usize::try_from(v).ok().and_then(|v| place.get(v)).copied();
    let faces: Vec<[u64; 3]> = mesh.triangles().filter_map(|[a, b, c]| Some([to(a)?, to(b)?, to(c)?])).collect();
    Mesh::from_points(mesh.frame(), &kept, &faces).map_err(|_| malformed(0, "joined_mesh"))
}

fn points(bytes: &[u8], unit: LengthUnit, frame: FrameRef, budget: &mut Budget) -> Result<PointSet, IoError> {
    let count = u64::from_le_bytes(eight(bytes, 8)?);
    let size = count.checked_mul(24).ok_or(malformed(8, "point_count_overflow"))?;
    if size.checked_add(16) != u64::try_from(bytes.len()).ok() {
        return Err(IoError::TruncatedFile { at: Position::byte(u64::try_from(bytes.len()).unwrap_or(u64::MAX)) });
    }
    budget.charge_alloc(size, Position::byte(16))?;
    let n = usize::try_from(count).map_err(|_| malformed(8, "point_count_overflow"))?;
    let (mut x, mut y, mut z) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    let scale = stl::unit_scale_to_metres(unit);
    let mut at = 16;
    for _ in 0..n {
        for column in [&mut x, &mut y, &mut z] {
            let v = f64::from_le_bytes(eight(bytes, at)?) * scale;
            if !v.is_finite() {
                return Err(malformed(at, "non_finite_coordinate"));
            }
            column.push(v);
            at += 8;
        }
    }
    PointSet::new(frame, PointBuffer::new(x, y, z), AttributeSet::default()).map_err(|_| malformed(16, "point_set"))
}

/// 3MF multiplies a row vector by its 4x3 matrix.
fn apply(m: &Transform, p: [f64; 3]) -> [f64; 3] {
    let [a, b, c, d, e, f, g, h, i, tx, ty, tz] = *m;
    let [x, y, z] = p;
    [x * a + y * d + z * g + tx, x * b + y * e + z * h + ty, x * c + y * f + z * i + tz]
}

fn mirrors(m: &Transform) -> bool {
    let [a, b, c, d, e, f, g, h, i, ..] = *m;
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g) < 0.0
}

/// The mesh in the coordinates of the build: `frames` go from the outside to the inside. A chain
/// that mirrors reverses the triangles, so that they still face outwards.
fn placed(built: &BuiltMesh, frames: &[Transform], frame: FrameRef, budget: &mut Budget) -> Result<Mesh, IoError> {
    let mesh = &built.mesh;
    let at = Position::byte(0);
    budget.charge_alloc(mesh.vertex_count().saturating_add(mesh.triangle_count()).saturating_mul(24), at)?;
    let mut points = Vec::with_capacity(usize::try_from(mesh.vertex_count()).unwrap_or(0));
    for i in 0..mesh.vertex_count() {
        let p = mesh.vertex(i).ok_or(malformed(0, "vertex_missing"))?;
        points.push(moved(p, frames));
    }
    let flip = frames.iter().filter(|m| mirrors(m)).count() % 2 == 1;
    let faces: Vec<[u64; 3]> = mesh.triangles().map(|[a, b, c]| if flip { [a, c, b] } else { [a, b, c] }).collect();
    Mesh::from_points(frame, &points, &faces).map_err(|_| malformed(0, "placed_mesh"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_io_reg::Principal;

    const WORLD: FrameRef = FrameRef::from_bytes([0; 16]);

    fn budget() -> Budget {
        Budget::new(Principal::Human, &Default::default()).unwrap()
    }

    #[test]
    fn meshes_and_points_come_back_in_metres() {
        let mesh = Mesh::from_points(WORLD, &[[0., 0., 0.], [1., 0., 0.], [0., 2., 0.]], &[[0, 1, 2]]).unwrap();
        let bytes = stl::encode_staged_mesh_payload(&mesh);
        let Staged::Mesh(back) = decode(&bytes, LengthUnit::In, WORLD, &mut budget()).unwrap() else { panic!() };
        assert_eq!(back.vertex(2), Some([0., 2. * 0.0254, 0.]));
        assert_eq!(back.triangles().collect::<Vec<_>>(), [[0, 1, 2]]);

        let mut points = POINTS_MAGIC.to_vec();
        points.extend(1u64.to_le_bytes());
        [4.0f64, 5.0, 6.0].iter().for_each(|v| points.extend(v.to_le_bytes()));
        let Staged::Points(back) = decode(&points, LengthUnit::M, WORLD, &mut budget()).unwrap() else { panic!() };
        assert_eq!(back.point(0), Some([4., 5., 6.]));
        points.pop();
        assert!(decode(&points, LengthUnit::M, WORLD, &mut budget()).is_err());
        assert!(decode(b"FIDXXX01", LengthUnit::M, WORLD, &mut budget()).is_err());
    }

    #[test]
    fn loose_triangles_are_joined_at_equal_corners_only() {
        let corners = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 0., 0.], [1., 1., 0.], [-0., 1., 0.]];
        let mesh = Mesh::from_points(WORLD, &corners, &[[0, 1, 2], [3, 4, 5]]).unwrap();
        let bytes = stl::encode_staged_mesh_payload(&mesh);
        let Staged::Mesh(back) = decode(&bytes, LengthUnit::M, WORLD, &mut budget()).unwrap() else { panic!() };
        assert_eq!(back.vertex_count(), 4);
        assert_eq!(back.triangles().collect::<Vec<_>>(), [[0, 1, 2], [1, 3, 2]]);
        // A mesh whose triangles share vertices keeps two at one place, as at a seam.
        let mesh = Mesh::from_points(WORLD, &corners, &[[0, 1, 2], [3, 4, 5], [0, 1, 4]]).unwrap();
        let bytes = stl::encode_staged_mesh_payload(&mesh);
        let Staged::Mesh(back) = decode(&bytes, LengthUnit::M, WORLD, &mut budget()).unwrap() else { panic!() };
        assert_eq!(back.vertex_count(), 6);
    }

    /// The build transform is outside the component's: the component's applies first. A mirror
    /// reverses the triangle.
    #[test]
    fn transforms_apply_from_the_inside_out() {
        let built = crate::BuiltMesh {
            mesh: Mesh::from_points(WORLD, &[[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], &[[0, 1, 2]]).unwrap(),
            ..tiny()
        };
        let shift: Transform = [1., 0., 0., 0., 1., 0., 0., 0., 1., 10., 0., 0.];
        let mirror: Transform = [-1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];
        let mesh = placed(&built, &[shift, mirror], WORLD, &mut budget()).unwrap();
        assert_eq!(mesh.vertex(0), Some([9., 0., 0.]));
        assert_eq!(mesh.triangles().collect::<Vec<_>>(), [[0, 2, 1]]);
    }

    fn tiny() -> crate::BuiltMesh {
        let mut b = crate::MeshBuilder::new(SourcePrecision::F64);
        let at = Position::byte(0);
        for p in [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
            b.push_vertex(p, &mut budget(), at).unwrap();
        }
        b.push_face_u64([0, 1, 2], &mut budget(), at).unwrap();
        b.build_mesh(WORLD, &mut budget(), at).unwrap()
    }
}
