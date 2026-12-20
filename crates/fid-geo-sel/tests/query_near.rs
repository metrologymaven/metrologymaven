//! GEO.SEL.QUERY.NEAR. Generate the large fixture in memory from its seed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/mod.rs"]
mod common;

use fid_geo_cad::{body_digest, Body};
use fid_geo_dist::{BatchConfig, BodyTarget, Projection, ProjectionOptions};
use fid_geo_frame::{AuthoredQuantity, Unit};
use fid_geo_sel::query::{
    ElementResolver, EvalError, NearEvaluatorImpl, NearPred, NearRef, ResolvedTarget, TopologyId,
};
use fid_geo_sel::{Domain, EntityId, IndexSet, Selection, SelectionBody};
use fid_geo_types::{digest, Aabb, CadBodyRef, FrameRef, GeometryElement as G, Mesh, PointCloud, PointSet};
use std::sync::atomic::AtomicBool;

const FRAME: FrameRef = FrameRef::from_bytes([1; 16]);
const TARGET: EntityId = EntityId::from_bytes([2; 16]);
const SEL: EntityId = EntityId::from_bytes([3; 16]);

struct Resolver(G, Option<Body>, Option<Selection>);
impl ElementResolver for Resolver {
    fn element(&self, id: EntityId) -> Option<ResolvedTarget<'_>> {
        (id == TARGET).then_some(ResolvedTarget { element: &self.0, body: self.1.as_ref() })
    }
    fn selection(&self, id: EntityId) -> Option<&Selection> {
        self.2.as_ref().filter(|_| id == SEL)
    }
}
fn points(p: &[[f64; 3]]) -> G {
    G::PointSet(PointSet::from_points(FRAME, p).unwrap())
}
fn cad(name: &str) -> Resolver {
    let b = common::build(name);
    let r = CadBodyRef::new(FRAME, *b.id(), body_digest(&b), Aabb::new([-1.; 3], [1.; 3]).unwrap());
    Resolver(G::CadBody(r), Some(b), None)
}
fn query(r: &Resolver, g: &G, domain: Domain, of: NearRef, mm: &str, threads: usize) -> Result<Vec<u64>, EvalError> {
    let distance = AuthoredQuantity::parse(mm, Unit::from_symbol("mm").unwrap()).unwrap();
    let eval = NearEvaluatorImpl { resolver: r };
    let config = BatchConfig { threads, block: 64 };
    let s =
        eval.near_with_config(g, domain, &NearPred { of: &of, distance: &distance }, &config, &AtomicBool::new(false))?;
    Ok(s.iter().collect())
}
#[test]
fn inclusive_face_and_refusals() {
    let negative=br#"{"v":1,"domain":"points","where":{"near":{"of":{"element":"00000000-0000-7000-8000-000000000001"},"distance":{"text":"-1","unit":"mm"}}}}"#;
    // A valid length in a negative distance slot violates the v1 grammar.
    // Evaluating a programmatically built negative predicate is a bad quantity.
    let error = fid_geo_sel::query::parse_query(negative).unwrap_err();
    assert_eq!(error.code(), "bad_query");
    assert_eq!(error.pointer(), Some("/where/near/distance"));
    let r = cad("plate_with_hole");
    let queries = points(&[[0.02, 0.02, -0.002], [0.02, 0.02, -0.002001], [0.2, 0.2, 1.]]);
    let face = |s: &str| NearRef::Face { body: TARGET, id: TopologyId::new(s.to_owned()).unwrap() };
    assert_eq!(query(&r, &queries, Domain::Points, face("f-plate"), "2", 1).unwrap(), vec![0]);
    assert_eq!(
        query(&r, &queries, Domain::Points, face("#missing"), "2", 1).unwrap_err().code(),
        "unresolved_reference"
    );
    assert_eq!(query(&r, &queries, Domain::Faces, face("f-plate"), "2", 1).unwrap_err().code(), "domain_mismatch");
    assert_eq!(query(&r, &queries, Domain::Points, face("f-plate"), "-1", 1).unwrap_err().code(), "bad_quantity");
    let other = G::PointSet(PointSet::from_points(FrameRef::from_bytes([9; 16]), &[[0.; 3]]).unwrap());
    assert_eq!(query(&r, &other, Domain::Points, face("f-plate"), "2", 1).unwrap_err().code(), "frame_mismatch");
}
#[test]
fn restricted_cloud_and_triangle_centroids() {
    let target = points(&[[0.; 3], [1.; 3]]);
    let selection = Selection::new(
        TARGET,
        digest(&target),
        SelectionBody::IndexSet(IndexSet::from_indices(Domain::Points, &[1], 2).unwrap()),
    );
    let mut r = Resolver(target, None, Some(selection));
    let mesh = G::Mesh(
        Mesh::from_points(FRAME, &[[0.; 3], [3., 0., 0.], [0., 3., 0.], [0., 0., 3.]], &[[0, 1, 2], [1, 2, 3]])
            .unwrap(),
    );
    assert_eq!(query(&r, &mesh, Domain::Triangles, NearRef::Selection(SEL), "0", 1).unwrap(), vec![1]);
    r.0 = points(&[[2.; 3], [1.; 3]]);
    assert_eq!(
        query(&r, &mesh, Domain::Triangles, NearRef::Selection(SEL), "0", 1).unwrap_err().code(),
        "stale_selection"
    );
}
#[test]
fn seeded_targets_match_brute_force_in_one_and_eight_threads() {
    let spec = include_str!("../../../fixtures/geo/sel/query/near_cases/seed.txt");
    let mut seed = spec.trim().parse::<u64>().unwrap();
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let cloud = (0..100_000).map(|_| [next(), next(), next()]).collect::<Vec<_>>();
    let cloud_target = Resolver(G::PointCloud(PointCloud::from_points(FRAME, &cloud).unwrap()), None, None);
    let triangles = (0..10_000).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect::<Vec<_>>();
    let vertices = (0..10_000)
        .flat_map(|i| {
            let z = i as f64 * 0.01;
            [[0., 0., z], [1., 0., z], [0., 1., z]]
        })
        .collect::<Vec<_>>();
    let mesh = Resolver(G::Mesh(Mesh::from_points(FRAME, &vertices, &triangles).unwrap()), None, None);
    let cylinder = cad("cylinder_window");
    let body = BodyTarget::new(cylinder.1.as_ref().unwrap(), FRAME).unwrap();
    let mut xyz = vec![[0.2, 0.2, 0.0005], [0.2, 0.2, 0.001], [0.05, 0., 0.02], cloud[777]];
    xyz.extend((0..66).map(|_| [next() * 0.4, next() * 0.4, next()]));
    let g = points(&xyz);
    for (mm, d) in [("0.5", 0.0005), ("2", 0.002)] {
        for (i, r) in [&cloud_target, &mesh, &cylinder].into_iter().enumerate() {
            let want=xyz.iter().enumerate().filter_map(|(j,&p)|{
                let hit=match i{
                    0=>cloud.iter().any(|q|fid_geo_index::dist2(p,*q)<=d*d),
                    1=> (0..10_000).any(|k|(p[2]-k as f64*0.01).abs()<=d),
                    _=>matches!(body.set().project_brute(p,&ProjectionOptions::default()).unwrap(),Projection::Hit(h) if h.distance<=d),
                };
                hit.then_some(j as u64)
            }).collect::<Vec<_>>();
            for threads in [1, 8] {
                assert_eq!(
                    query(r, &g, Domain::Points, NearRef::Element(TARGET), mm, threads).unwrap(),
                    want,
                    "target {i}, {mm} mm"
                );
            }
        }
    }
}
