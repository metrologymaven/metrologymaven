#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A project tree, a folder of source files and a store for the parts of imported clouds.

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_ooc::{ChunkStore, OocError};
use fid_io_reg::env::import::ImportError;
use fid_io_reg::env::import::{
    register_import_events, BlobSink, ImportEnv, ImportOutput, ImportParams, ImportRun, MemoryBlobs, PreparedImport,
};
use fid_io_reg::prov::{PrincipalCommit, PrincipalKind};
use fid_io_reg::roots::{RootAccess, RootId, RootSet};
use fid_io_reg::{Principal, Registry};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, Uuid};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Bench {
    pub dir: PathBuf,
    pub reg: Registry,
    pub roots: RootSet,
    pub tree: Tree,
    pub ns: Uuid,
    pub blobs: MemoryBlobs,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
pub fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}
pub fn principal() -> PrincipalCommit {
    PrincipalCommit { kind: PrincipalKind::Agent, commit: CanonDigest([0x3c; 32]), on_behalf_of_commit: None }
}

impl Bench {
    pub fn new(tag: &str, commands: &[&dyn ImportRun]) -> Bench {
        let dir = std::env::temp_dir().join(format!("fid-io-cloud-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("in")).unwrap();
        fs::create_dir_all(dir.join("out")).unwrap();
        let mut roots = RootSet::new();
        roots.insert(RootId::new("in").unwrap(), RootAccess::Import, dir.join("in"));
        roots.insert(RootId::new("out").unwrap(), RootAccess::Export, dir.join("out"));
        let mut reg = Registry::new();
        fid_io_cloud::register(&mut reg).unwrap();
        let mut types = ElementTypeRegistry::new();
        let schema = obj([("type", text("object"))]);
        types.register(ElementTypeDef::new(fid_io_cloud::doc::ELEMENT_TYPE, schema, "cloud").unwrap()).unwrap();
        let ids: Vec<_> = commands.iter().map(|c| c.command_id().unwrap()).collect();
        register_import_events(&mut types, &ids.iter().collect::<Vec<_>>()).unwrap();
        let ns = Uuid::parse("11111111-2222-5333-8444-555555555555").unwrap();
        let tree = Tree::new(ns, Arc::new(types)).unwrap();
        Bench { dir, reg, roots, tree, ns, blobs: MemoryBlobs::default() }
    }

    pub fn put(&self, name: &str, bytes: &[u8]) {
        fs::write(self.dir.join("in").join(name), bytes).unwrap();
    }

    pub fn fixture(&self, path: &str) {
        let from = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/cloud/")).join(path);
        self.put(from.file_name().unwrap().to_str().unwrap(), &fs::read(&from).unwrap());
    }

    pub fn env<'a>(&'a self, tree: &'a Tree) -> ImportEnv<'a> {
        ImportEnv::new(&self.reg, &self.roots, Principal::Agent, principal(), tree, self.ns)
    }

    pub fn prepare(&mut self, command: &dyn ImportRun, params: &ImportParams) -> Result<PreparedImport, ImportError> {
        let mut blobs = std::mem::take(&mut self.blobs);
        let made = command.prepare(&self.env(&self.tree), params, Some(&mut blobs as &mut dyn BlobSink));
        self.blobs = blobs;
        made
    }

    pub fn commit(&mut self, plan: PreparedImport) -> ImportOutput {
        plan.commit(&mut self.tree).unwrap()
    }

    /// The payload documents of an import, in entity order.
    pub fn payloads(&self, plan: &PreparedImport) -> Vec<Vec<u8>> {
        let CValue::Arr(list) = fid_canon::parse(plan.manifest()).unwrap() else { panic!("manifest") };
        let digest = |v: &CValue| match v {
            CValue::Str(s) => Digest::parse(s).unwrap(),
            other => panic!("{other:?}"),
        };
        list.iter().map(|d| self.blobs.blobs[&digest(d)].clone()).collect()
    }
}

/// The stored parts of an import as a chunk store.
pub struct Blobs<'a>(pub &'a BTreeMap<Digest, Vec<u8>>);
impl ChunkStore for Blobs<'_> {
    fn put_blob(&self, _: &[u8]) -> Result<[u8; 32], OocError> {
        Err(OocError::Store { code: "read_only", detail: String::new() })
    }
    fn get_blob(&self, address: &[u8; 32], size: u64) -> Result<Vec<u8>, OocError> {
        let found = self.0.get(&Digest::from_bytes(*address)).filter(|b| b.len() as u64 == size);
        found.cloned().ok_or(OocError::Store { code: "not_found", detail: String::new() })
    }
}

/// A repeatable sequence of numbers (splitmix64).
pub struct Seeded(pub u64);
impl Seeded {
    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// In `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }
}
