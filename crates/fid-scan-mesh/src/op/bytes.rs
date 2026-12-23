//! Meshes, points and results of operations as bytes, so that a host can keep a result beside a project instead of
//! computing it again. Every number is kept with all of its bits.
//!
//! Bytes are never believed. [`MeshOpOutput::read_back`] gives a result only when all of it is, by digest, what the
//! caller recorded when the operation ran ([`MeshOpOutput::state_digest`]).
use super::{derived_digest, sha256, MeshOpOutput, Shift, Synthesized};
use crate::quality::{AngleStats, MeshQualityReport};
use crate::ShapeChange;
use fid_geo_types::{AttributeSet, FrameRef, Mesh, MeshOptions, PointBuffer, TriangleAttrs};
use fid_types::{CommandId, Determinism, Digest};

/// Reads from the front of bytes that can be damaged: `None` as soon as they are not what was written.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a>(pub &'a [u8]);
impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    pub fn number(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    pub fn real(&mut self) -> Option<f64> {
        self.number().map(f64::from_bits)
    }
    pub fn digest(&mut self) -> Option<Digest> {
        self.array().map(Digest::from_bytes)
    }
    /// Bytes after their number.
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = usize::try_from(self.number()?).ok()?;
        self.take(n)
    }
    /// Rows of `N` bytes after their number.
    fn rows<const N: usize, T>(&mut self, read: impl Fn([u8; N]) -> T) -> Option<Vec<T>> {
        let n = usize::try_from(self.number()?).ok()?;
        let (rows, _) = self.take(n.checked_mul(N)?)?.as_chunks::<N>();
        Some(rows.iter().map(|r| read(*r)).collect())
    }
    fn some<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        match self.array()? {
            [0] => Some(None),
            [1] => read(self).map(Some),
            _ => None,
        }
    }
    fn reals(&mut self) -> Option<Vec<f64>> {
        self.rows(f64::from_le_bytes)
    }
    fn columns(&mut self) -> Option<[Vec<f64>; 3]> {
        Some([self.reals()?, self.reals()?, self.reals()?])
    }
}

pub fn put_number(out: &mut Vec<u8>, n: u64) {
    out.extend(n.to_le_bytes());
}
pub fn put_real(out: &mut Vec<u8>, x: f64) {
    put_number(out, x.to_bits());
}
pub fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_number(out, b.len() as u64);
    out.extend(b);
}
fn put_rows<const N: usize, T>(out: &mut Vec<u8>, rows: &[T], write: impl Fn(&T) -> [u8; N]) {
    put_number(out, rows.len() as u64);
    out.reserve(rows.len() * N);
    rows.iter().for_each(|r| out.extend(write(r)));
}
fn put_some<T>(out: &mut Vec<u8>, v: Option<&T>, write: impl FnOnce(&mut Vec<u8>, &T)) {
    out.push(u8::from(v.is_some()));
    if let Some(v) = v {
        write(out, v);
    }
}
fn put_reals(out: &mut Vec<u8>, v: &[f64]) {
    put_rows(out, v, |x| x.to_le_bytes());
}

/// Points with everything that is known of each.
pub fn put_points(out: &mut Vec<u8>, points: &PointBuffer, more: &AttributeSet) {
    let AttributeSet { normal, intensity, colour, scanner_id, timestamp_ns, quality, scan_origins, grid } = more;
    [&points.x, &points.y, &points.z].into_iter().for_each(|c| put_reals(out, c));
    put_some(out, normal.as_ref(), |out, n| n.iter().for_each(|c| put_reals(out, c)));
    put_some(out, intensity.as_ref(), |out, v| put_rows(out, v, |x| x.to_le_bytes()));
    put_some(out, colour.as_ref(), |out, v| put_rows(out, v, |x| *x));
    put_some(out, scanner_id.as_ref(), |out, v| put_rows(out, v, |x| x.to_le_bytes()));
    put_some(out, timestamp_ns.as_ref(), |out, v| put_rows(out, v, |x| x.to_le_bytes()));
    put_some(out, quality.as_ref(), |out, v| put_rows(out, v, |x| x.to_le_bytes()));
    put_number(out, scan_origins.len() as u64);
    for (id, at) in scan_origins {
        put_number(out, u64::from(*id));
        at.iter().for_each(|x| put_real(out, *x));
    }
    put_some(out, grid.as_ref(), |out, (rows, cols)| [*rows, *cols].iter().for_each(|n| put_number(out, *n)));
}
pub fn read_points(r: &mut Reader<'_>) -> Option<(PointBuffer, AttributeSet)> {
    let [x, y, z] = r.columns()?;
    let normal = r.some(Reader::columns)?;
    let intensity = r.some(|r| r.rows(f32::from_le_bytes))?;
    let colour = r.some(|r| r.rows(|c| c))?;
    let scanner_id = r.some(|r| r.rows(u32::from_le_bytes))?;
    let timestamp_ns = r.some(|r| r.rows(i64::from_le_bytes))?;
    let quality = r.some(|r| r.rows(u16::from_le_bytes))?;
    let mut scan_origins = Vec::new();
    for _ in 0..r.number()? {
        scan_origins.push((u32::try_from(r.number()?).ok()?, [r.real()?, r.real()?, r.real()?]));
    }
    let grid = r.some(|r| Some((r.number()?, r.number()?)))?;
    let more = AttributeSet { normal, intensity, colour, scanner_id, timestamp_ns, quality, scan_origins, grid };
    Some((PointBuffer::new(x, y, z), more))
}

pub fn put_mesh(out: &mut Vec<u8>, mesh: &Mesh) {
    out.extend(mesh.frame().to_bytes());
    put_points(out, mesh.vertices(), mesh.vertex_attrs());
    // Half the size where the vertices are few enough, which is always so in practice.
    let narrow = u32::try_from(mesh.vertex_count()).is_ok();
    out.push(u8::from(narrow));
    put_number(out, mesh.triangle_count());
    for v in mesh.triangles().flatten() {
        match u32::try_from(v) {
            Ok(v) if narrow => out.extend(v.to_le_bytes()),
            _ => out.extend(v.to_le_bytes()),
        }
    }
    let TriangleAttrs { scanner_id, quality } = mesh.triangle_attrs();
    put_some(out, scanner_id.as_ref(), |out, v| put_rows(out, v, |x| x.to_le_bytes()));
    put_some(out, quality.as_ref(), |out, v| put_rows(out, v, |x| x.to_le_bytes()));
}
pub fn read_mesh(r: &mut Reader<'_>) -> Option<Mesh> {
    let frame = FrameRef::from_bytes(r.array()?);
    let (points, more) = read_points(r)?;
    let triangles: Vec<[u64; 3]> = match r.array()? {
        [1] => r.rows(|b: [u8; 12]| {
            let (v, _) = b.as_chunks::<4>();
            std::array::from_fn(|k| v.get(k).map_or(u64::MAX, |v| u64::from(u32::from_le_bytes(*v))))
        })?,
        [0] => r.rows(|b: [u8; 24]| {
            let (v, _) = b.as_chunks::<8>();
            std::array::from_fn(|k| v.get(k).map_or(u64::MAX, |v| u64::from_le_bytes(*v)))
        })?,
        _ => return None,
    };
    let scanner_id = r.some(|r| r.rows(u32::from_le_bytes))?;
    let quality = r.some(|r| r.rows(u16::from_le_bytes))?;
    let options = MeshOptions { triangle_attrs: TriangleAttrs { scanner_id, quality }, ..Default::default() };
    Mesh::with_options(frame, points, more, triangles, options).ok()
}

pub fn put_change(out: &mut Vec<u8>, c: &ShapeChange) {
    let ShapeChange { max_displacement, removed_points, removed_triangles, added_points, added_triangles } = c;
    put_real(out, *max_displacement);
    [removed_points, removed_triangles, added_points, added_triangles].iter().for_each(|n| put_number(out, **n));
}
pub fn read_change(r: &mut Reader<'_>) -> Option<ShapeChange> {
    Some(ShapeChange {
        max_displacement: r.real()?,
        removed_points: r.number()?,
        removed_triangles: r.number()?,
        added_points: r.number()?,
        added_triangles: r.number()?,
    })
}

pub fn put_shifts(out: &mut Vec<u8>, shifts: &[Shift]) {
    put_number(out, shifts.len() as u64);
    for s in shifts {
        out.extend(s.key.to_bytes());
        put_real(out, s.everywhere);
        put_reals(out, &s.amount);
        put_reals(out, &s.reach);
    }
}
pub fn read_shifts(r: &mut Reader<'_>) -> Option<Vec<Shift>> {
    let mut out = Vec::new();
    for _ in 0..r.number()? {
        out.push(Shift { key: r.digest()?, everywhere: r.real()?, amount: r.reals()?, reach: r.reals()? });
    }
    Some(out)
}

fn put_quality(out: &mut Vec<u8>, q: &MeshQualityReport) {
    let AngleStats { count, min, p1, p5, median } = &q.min_angle;
    let counts = [
        q.triangles,
        q.vertices,
        q.edges,
        q.boundary_edges,
        q.boundary_loops,
        q.nonmanifold_edges,
        q.nonmanifold_vertices,
        q.components,
        q.degenerate,
        *count,
    ];
    counts.iter().for_each(|n| put_number(out, *n));
    [min, p1, p5, median].into_iter().for_each(|x| put_some(out, x.as_ref(), |out, x| put_real(out, *x)));
}
fn read_quality(r: &mut Reader<'_>) -> Option<MeshQualityReport> {
    // The fields of a literal are evaluated in the order in which they are written here.
    Some(MeshQualityReport {
        triangles: r.number()?,
        vertices: r.number()?,
        edges: r.number()?,
        boundary_edges: r.number()?,
        boundary_loops: r.number()?,
        nonmanifold_edges: r.number()?,
        nonmanifold_vertices: r.number()?,
        components: r.number()?,
        degenerate: r.number()?,
        min_angle: AngleStats {
            count: r.number()?,
            min: r.some(Reader::real)?,
            p1: r.some(Reader::real)?,
            p5: r.some(Reader::real)?,
            median: r.some(Reader::real)?,
        },
    })
}

/// The digest of a displacement history together with whatever it belongs to.
pub fn history_digest(of: &[Digest], shifts: &[Shift]) -> Digest {
    let mut bytes = b"fid.scan.history@1".to_vec();
    of.iter().for_each(|d| bytes.extend(d.to_bytes()));
    put_shifts(&mut bytes, shifts);
    Digest::from_bytes(sha256(&bytes))
}

impl MeshOpOutput {
    /// The digest of the whole result: of the mesh with its flags, of the record and of the displacements, which
    /// neither of those names.
    pub fn state_digest(&self) -> Digest {
        history_digest(&[self.output, self.record_digest], &self.shifts)
    }

    /// All of the result as bytes; `None` when it cannot be written.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        put_mesh(&mut out, &self.mesh);
        put_bytes(&mut out, &self.flags.to_bytes().ok()?);
        put_bytes(&mut out, self.op.to_string().as_bytes());
        put_bytes(&mut out, self.determinism.as_str().as_bytes());
        put_number(&mut out, self.inputs.len() as u64);
        self.inputs.iter().for_each(|d| out.extend(d.to_bytes()));
        put_bytes(&mut out, &self.params_json);
        put_some(&mut out, self.seed.as_ref(), |out, s| put_number(out, *s));
        put_number(&mut out, self.quality_before.len() as u64);
        self.quality_before.iter().chain([&self.quality_after]).for_each(|q| put_quality(&mut out, q));
        put_bytes(&mut out, self.quality_threshold.as_bytes());
        put_change(&mut out, &self.change);
        put_shifts(&mut out, &self.shifts);
        Some(out)
    }

    /// The result that [`MeshOpOutput::to_bytes`] wrote. `None` unless all of it, with every digest calculated anew, is
    /// the one whose [`MeshOpOutput::state_digest`] was `recorded` when the operation ran.
    pub fn read_back(r: &mut Reader<'_>, recorded: Digest) -> Option<MeshOpOutput> {
        let words = |b: &[u8]| std::str::from_utf8(b).ok().map(str::to_owned);
        let mesh = read_mesh(r)?;
        let flags = Synthesized::of_bytes(r.bytes()?, mesh.triangle_count())?;
        let op = CommandId::parse(&words(r.bytes()?)?).ok()?;
        let class = words(r.bytes()?)?;
        let determinism = Determinism::ALL.iter().copied().find(|d| d.as_str() == class)?;
        let mut inputs = Vec::new();
        for _ in 0..r.number()? {
            inputs.push(r.digest()?);
        }
        let params_json = r.bytes()?.to_vec();
        let seed = r.some(Reader::number)?;
        let mut quality_before = Vec::new();
        for _ in 0..r.number()? {
            quality_before.push(read_quality(r)?);
        }
        let quality_after = read_quality(r)?;
        let quality_threshold = words(r.bytes()?)?;
        let change = read_change(r)?;
        let shifts = read_shifts(r)?;
        let output = derived_digest(&mesh, &flags).ok()?;
        let mut out = MeshOpOutput {
            mesh,
            flags,
            op,
            determinism,
            inputs,
            params_json,
            seed,
            quality_before,
            quality_after,
            quality_threshold,
            change,
            shifts,
            output,
            record_json: Vec::new(),
            record_digest: Digest::TOMBSTONE,
        };
        out.record_json = out.render_record().ok()?;
        out.record_digest = Digest::from_bytes(sha256(&out.record_json));
        (out.state_digest() == recorded).then_some(out)
    }
}
