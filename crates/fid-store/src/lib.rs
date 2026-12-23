//! Local storage for Metrology Maven. Modules land one spec leaf at a time; see `spec/core/sto/`.

pub mod cache;
pub mod cas;
pub mod layout;
mod lost_log;
pub mod privacy;
pub mod schema;
pub mod settings;
pub mod txn;

pub use cache::{Cache, CacheConfig, CacheKey, CacheMode, CacheWarning};
pub use cas::{Address, BlobRef, BlobStore, CasError, ChunkManifest, ObjectRef, Probe, PutOpts};
pub use layout::{
    Area, CopyTarget, FolderId, HexName, LockInfo, Locked, OpenMode, ProjectLocation, StoreError, StoreWarning,
    VerifiedFolder,
};
pub use schema::{Database, Migration, MigrationHooks, MigrationPlan, SchemaError, SchemaVersion};
pub use txn::{AppendClaim, Committed, RowOp, Store, Txn, TxnError, Value, STRAY_HEADS};
