//! The search index of a cloud, built once and kept while the project holds the cloud.
use super::*;
use fid_geo_index::PointTree;
use std::sync::{Arc, Mutex, Weak};

/// By element, with the points it was built from: another version under the same ID gets its own.
type Kept = BTreeMap<Uuid, (Weak<PointCloud>, Arc<PointTree>)>;

/// The indexes built so far. Copies of a project share them.
#[derive(Clone, Default)]
pub struct Indexes(Arc<Mutex<Kept>>);

impl Project {
    /// The index of all points of the cloud `id`. It has the bytes that building it again would give.
    pub(crate) fn index(&self, id: Uuid) -> Result<Arc<PointTree>> {
        let data = &self.cloud(id)?.data;
        // Without the lock an index is only built again.
        if let Ok(kept) = self.indexes.0.lock() {
            if let Some((_, tree)) = kept.get(&id).filter(|(of, _)| std::ptr::eq(of.as_ptr(), Arc::as_ptr(data))) {
                return Ok(tree.clone());
            }
        }
        let tree = Arc::new(PointTree::build(data.buffer(), 1).map_err(|e| Error::new(e.code()))?);
        if let Ok(mut kept) = self.indexes.0.lock() {
            kept.retain(|_, (of, _)| of.strong_count() > 0);
            kept.insert(id, (Arc::downgrade(data), tree.clone()));
        }
        Ok(tree)
    }
}
