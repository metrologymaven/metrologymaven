//! Descriptors are available without graphics dependencies in CLI/MCP.
use crate::{journal_error, obj, EntrySource};
use fid_bus::error::BusError;
use fid_canon::CValue as V;
use fid_journal::diff::{BranchDiff, EntityDelta};
use fid_types::Digest;
#[cfg(feature = "gui")]
pub mod review;

pub type Bounds = [[f64; 3]; 2];
#[derive(Clone, Debug, PartialEq)]
pub struct VisualDiffDescriptor {
    pub source_head: Digest,
    pub target_head: Digest,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub focus_bounds: Option<Bounds>,
}
impl VisualDiffDescriptor {
    pub fn from_diff(diff: &BranchDiff, entries: &dyn EntrySource) -> Result<Self, BusError> {
        let ids = |rows: &[EntityDelta]| rows.iter().map(|d| d.id.clone()).collect();
        let mut out = Self {
            source_head: diff.source.head.ok_or_else(journal_error)?,
            // A target without an entry has the head that the journal gives for that.
            target_head: diff.target.head.unwrap_or(Digest::TOMBSTONE),
            added: ids(&diff.added),
            changed: ids(&diff.changed),
            removed: ids(&diff.removed),
            focus_bounds: None,
        };
        for d in diff.added.iter().chain(&diff.changed).chain(&diff.removed) {
            for head in [out.source_head, out.target_head] {
                if let Some(aabb) = entries.bounds(head, &d.id) {
                    out.extend(aabb)?;
                }
            }
        }
        Ok(out)
    }
    pub fn extend(&mut self, extent: Bounds) -> Result<(), BusError> {
        for (low, high) in extent[0].into_iter().zip(extent[1]) {
            if !low.is_finite() || !high.is_finite() || low > high {
                return Err(journal_error());
            }
        }
        let bounds = self.focus_bounds.get_or_insert(extent);
        for i in 0..3 {
            bounds[0][i] = bounds[0][i].min(extent[0][i]);
            bounds[1][i] = bounds[1][i].max(extent[1][i]);
        }
        Ok(())
    }
    pub fn to_value(&self) -> V {
        let ids = |v: &[String]| V::Arr(v.iter().cloned().map(V::Str).collect());
        let bounds = self
            .focus_bounds
            .map_or(V::Null, |b| V::Arr(b.iter().map(|p| V::Arr(p.iter().copied().map(V::Num).collect())).collect()));
        obj([
            ("source_head", V::Str(self.source_head.to_string())),
            ("target_head", V::Str(self.target_head.to_string())),
            ("added", ids(&self.added)),
            ("removed", ids(&self.removed)),
            ("changed", ids(&self.changed)),
            ("focus_bounds", bounds),
        ])
    }
}
