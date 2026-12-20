//! Test project with a recorded UUIDv7 source and the normal CORE.DEP handles.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]
#[path = "../../../fid-geo-cad/tests/common/mod.rs"]
pub mod fixture;
use fid_canon::CValue as V;
use fid_dep::{EdgeIndex, ElementStates, RecomputeMode};
use fid_geo_cad::{body_digest, encode, Body};
use fid_geo_cmd::{
    geometry::{CadDocument, Context},
    register_element, FramePrincipal, GeoTx, IdOrigin, SelectionRegistry, TreeEntry,
};
use fid_geo_types::{Aabb, CadBodyRef, FrameRef, GeometryElement};
use fid_project::{Bits, Observation, ReplaySource};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

pub const FRAME: FrameRef = FrameRef::from_bytes([1; 16]);
pub struct Project {
    pub tree: BTreeMap<Uuid, TreeEntry>,
    pub edges: EdgeIndex,
    pub states: ElementStates,
    pub blobs: BTreeMap<Digest, Vec<u8>>,
    pub bodies: BTreeMap<Uuid, Body>,
    pub selections: SelectionRegistry,
    pub ids: ReplaySource,
    pub document: CadDocument,
    pub cancel: AtomicBool,
}
pub fn tx<'a>(
    tree: &'a mut BTreeMap<Uuid, TreeEntry>,
    edges: &'a mut EdgeIndex,
    states: &'a mut ElementStates,
    ids: &'a mut ReplaySource,
) -> GeoTx<'a> {
    GeoTx { tree, edges, states, source: ids, namespace: Uuid::from_bytes([9; 16]), mode: RecomputeMode::Manual }
}
impl Project {
    pub fn new() -> Self {
        let ids = ReplaySource::new(
            (0..50)
                .flat_map(|i| {
                    [
                        Observation::NowMs(1_700_000_000_000 + i),
                        Observation::RandomBits(Bits::new(74, u128::from(i)).unwrap()),
                    ]
                })
                .collect(),
        );
        Self {
            tree: BTreeMap::new(),
            edges: EdgeIndex::new(),
            states: ElementStates::new(),
            blobs: BTreeMap::new(),
            bodies: BTreeMap::new(),
            selections: SelectionRegistry::new(),
            ids,
            document: CadDocument::default(),
            cancel: AtomicBool::new(false),
        }
    }
    pub fn tx(&mut self) -> GeoTx<'_> {
        tx(&mut self.tree, &mut self.edges, &mut self.states, &mut self.ids)
    }
    pub fn add(&mut self, element: GeometryElement) -> Uuid {
        register_element(&mut self.tx(), element, IdOrigin::New).unwrap().id
    }
    pub fn body(&mut self, body: Body) -> Uuid {
        let id = Uuid::from_bytes(*body.id());
        self.blobs.insert(body_digest(&body), encode(&body));
        register_element(&mut self.tx(), geometry(&body), IdOrigin::Imported(id.to_string())).unwrap();
        self.bodies.insert(id, body);
        id
    }
    pub fn run<T>(&mut self, perform: impl FnOnce(&mut CadDocument, &mut Context<'_, '_>) -> T) -> T {
        let mut tx = tx(&mut self.tree, &mut self.edges, &mut self.states, &mut self.ids);
        let principal = FramePrincipal::Agent { id: "agent".into(), branch: "agent/geometry".into() };
        let mut ctx = Context {
            tx: &mut tx,
            source: &self.blobs,
            topology: &self.bodies,
            selections: &self.selections,
            principal: &principal,
            cancel: &self.cancel,
            recording: true,
        };
        perform(&mut self.document, &mut ctx)
    }
    pub fn cli(&mut self, args: &[&str]) -> Result<V, fid_geo_cmd::CommandError> {
        self.run(|d, c| d.invoke_cli(c, args).map(|bytes| fid_canon::parse(&bytes).unwrap()))
    }
    pub fn mcp(&mut self, tool: &str, args: &str) -> Result<V, fid_geo_cmd::CommandError> {
        self.run(|d, c| d.invoke_mcp(c, tool, args.as_bytes()).map(|bytes| fid_canon::parse(&bytes).unwrap()))
    }
}

pub fn geometry(body: &Body) -> GeometryElement {
    GeometryElement::CadBody(CadBodyRef::new(
        FRAME,
        *body.id(),
        body_digest(body),
        Aabb::new([0.; 3], [1.; 3]).unwrap(),
    ))
}
pub fn field<'a>(v: &'a V, key: &str) -> &'a V {
    let V::Obj(m) = v else { panic!("expected an object") };
    m.get(key).unwrap()
}
pub fn rows(v: &V) -> &[V] {
    let V::Arr(rows) = v else { panic!("expected an array") };
    rows
}
pub fn s(v: &V) -> &str {
    let V::Str(s) = v else { panic!("expected a string") };
    s
}
pub fn check_manifest(commands: &[&str]) {
    let defs = fid_geo_cmd::command_defs().unwrap();
    for name in commands {
        let d = defs.iter().find(|d| d.id == *name && d.major == 1).unwrap();
        assert_eq!(fid_registry::mcp_projection(d), fid_registry::Projection::Exposed);
        assert_eq!(fid_registry::tool_name(&d.id, d.major), name.replace('.', "_"));
    }
}
