//! What an operation did to the shape (REQ-SCAN.MESHOP.PROV-006).
use super::{MeshOpError, VerifiedMeshView};
use crate::number::es_number;

/// The change of shape of one operation. A count is of what has no counterpart on the other side.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ShapeChange {
    /// The largest distance in metres that a vertex moved, or, after thinning, between the surfaces at
    /// the vertices of both.
    pub max_displacement: f64,
    pub removed_points: u64,
    pub removed_triangles: u64,
    pub added_points: u64,
    /// Triangles that cover area no input triangle covers.
    pub added_triangles: u64,
}

impl ShapeChange {
    /// Whether the surface is another one. Points added on the surface alone do not change it.
    pub fn is_some(&self) -> bool {
        self.max_displacement > 0. || self.removed_points > 0 || self.removed_triangles > 0 || self.added_triangles > 0
    }
    pub(super) fn json(&self) -> Result<String, MeshOpError> {
        Ok(format!(
            "{{\"added_points\":\"{}\",\"added_triangles\":\"{}\",\"max_displacement\":\"{}\",\
             \"removed_points\":\"{}\",\"removed_triangles\":\"{}\"}}",
            self.added_points,
            self.added_triangles,
            es_number(self.max_displacement).ok_or(MeshOpError::NonFinite)?,
            self.removed_points,
            self.removed_triangles
        ))
    }
}

/// Which input vertices and triangles went into the output so far, one list per input, and what else
/// was counted.
#[derive(Debug)]
pub(super) struct Tally {
    vertices: Vec<Vec<bool>>,
    triangles: Vec<Vec<bool>>,
    /// Per output vertex: whether it stands for an input vertex.
    known: Vec<bool>,
    /// How far each output vertex moved.
    moves: Vec<f64>,
    displacement: f64,
    pub created: u64,
}

fn mark(list: Option<&mut Vec<bool>>, i: u64) -> bool {
    match list.and_then(|l| l.get_mut(usize::try_from(i).ok()?)) {
        Some(slot) => {
            *slot = true;
            true
        }
        None => false,
    }
}
fn blank(n: u64) -> Result<Vec<bool>, MeshOpError> {
    let n = usize::try_from(n).map_err(|_| MeshOpError::AllocationFailed)?;
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| MeshOpError::AllocationFailed)?;
    v.resize(n, false);
    Ok(v)
}

impl Tally {
    pub fn new(inputs: &[VerifiedMeshView<'_>]) -> Result<Tally, MeshOpError> {
        Ok(Tally {
            vertices: inputs.iter().map(|v| blank(v.mesh().vertex_count())).collect::<Result<_, _>>()?,
            triangles: inputs.iter().map(|v| blank(v.mesh().triangle_count())).collect::<Result<_, _>>()?,
            known: Vec::new(),
            moves: Vec::new(),
            displacement: 0.,
            created: 0,
        })
    }
    pub fn vertex_added(&mut self) -> Result<(), MeshOpError> {
        super::grow(&mut self.known)?;
        self.known.push(false);
        super::grow(&mut self.moves)?;
        self.moves.push(0.);
        Ok(())
    }
    /// False when one of them is out of range.
    pub fn stands_for(&mut self, input: usize, v: u64, output: u64) -> bool {
        mark(self.vertices.get_mut(input), v) && mark(Some(&mut self.known), output)
    }
    pub fn used(&mut self, input: usize, triangle: u64) -> bool {
        mark(self.triangles.get_mut(input), triangle)
    }
    pub fn moved(&mut self, distance: f64) -> Result<(), MeshOpError> {
        if !distance.is_finite() {
            return Err(MeshOpError::NonFinite);
        }
        if distance > self.displacement {
            self.displacement = distance;
        }
        Ok(())
    }
    pub fn moved_to(&mut self, output: u64, distance: f64) -> Result<(), MeshOpError> {
        self.moved(distance)?;
        if let Some(m) = usize::try_from(output).ok().and_then(|o| self.moves.get_mut(o)) {
            if distance > *m {
                *m = distance;
            }
        }
        Ok(())
    }
    pub fn moves(&self) -> &[f64] {
        &self.moves
    }
    pub fn finish(&self) -> ShapeChange {
        let without = |lists: &[Vec<bool>]| lists.iter().flatten().filter(|m| !**m).count() as u64;
        ShapeChange {
            max_displacement: self.displacement,
            removed_points: without(&self.vertices),
            removed_triangles: without(&self.triangles),
            added_points: self.known.iter().filter(|k| !**k).count() as u64,
            added_triangles: self.created,
        }
    }
}
