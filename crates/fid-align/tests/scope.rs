//! Acceptance and refusal tests for `ALN.BFIT.LOCAL` (`spec/aln/bfit/local/NODE.md`).
//!
//! The fixture `fixtures/aln/bfit/plate-regions` (a bowed 300 x 200 mm plate cloud of 10,000
//! points in a seeded shuffled order, a 16-triangle reference mesh of the same plate and the
//! named regions R1, R2 and R3) and every expected set, count and digest in its `cases.txt`
//! come from the independent stdlib-Python oracle `make_plate_regions.py` next to it. The
//! refusal tests below are hand-labelled from the rules in the leaf and in
//! `crates/fid-align/src/scope.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use fid_align::scope::{
    resolve_scope, BestfitScope, ResolvedScope, ScopeError, ScopeSide, ScopeView, SelectionQuery, Selector, Side,
    MAX_INLINE_RANGES, MAX_INLINE_RANGES_TOTAL, MAX_QUERY_NODES, MAX_SELECTORS, MIN_POINTS,
};
use fid_geo_sel::query::parse_entity_id;
use fid_geo_sel::{Domain, EntityId, IndexSet, Selection, SelectionBody};
use fid_geo_types::{digest, Aabb, CadBodyRef, FrameRef, GeometryElement, Mesh, PointCloud};
use fid_types::Digest;

// ------------------------------------------------------------------ fixture

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/bfit/plate-regions")
}

fn read(name: &str) -> String {
    fs::read_to_string(fixture_dir().join(name)).unwrap()
}

fn id(text: &str) -> EntityId {
    parse_entity_id(text).unwrap()
}

fn um(v: &str) -> f64 {
    v.parse::<i64>().unwrap() as f64 / 1e6
}

struct Plate {
    frame: FrameRef,
    cloud: GeometryElement,
    cloud_id: EntityId,
    cloud_digest: String,
    mesh: GeometryElement,
    mesh_id: EntityId,
    mesh_digest: String,
    regions: Vec<(String, EntityId, Vec<u64>)>,
    queries: Vec<(String, String)>,
}

/// `# frame <hex> id <uuid> digest <sha256:...>` from a data file's header.
fn header(text: &str) -> (FrameRef, EntityId, String) {
    let line = text.lines().find(|l| l.starts_with("# frame ")).unwrap();
    let w: Vec<&str> = line.split_whitespace().collect();
    let mut frame = [0u8; 16];
    for (k, b) in frame.iter_mut().enumerate() {
        *b = u8::from_str_radix(&w[2][2 * k..2 * k + 2], 16).unwrap();
    }
    (FrameRef::from_bytes(frame), id(w[4]), w[6].to_string())
}

fn plate() -> Plate {
    let cloud_text = read("cloud.txt");
    let (frame, cloud_id, cloud_digest) = header(&cloud_text);
    let pts: Vec<[f64; 3]> = cloud_text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            [um(w[0]), um(w[1]), um(w[2])]
        })
        .collect();
    let cloud = GeometryElement::PointCloud(PointCloud::from_points(frame, &pts).unwrap());

    let mesh_text = read("mesh.txt");
    let (mesh_frame, mesh_id, mesh_digest) = header(&mesh_text);
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    for l in mesh_text.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w[0] {
            "v" => verts.push([um(w[1]), um(w[2]), um(w[3])]),
            "t" => tris.push([w[1].parse().unwrap(), w[2].parse().unwrap(), w[3].parse().unwrap()]),
            other => panic!("mesh line {other}"),
        }
    }
    let mesh = GeometryElement::Mesh(Mesh::from_points(mesh_frame, &verts, &tris).unwrap());

    let regions = read("regions.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w[0].to_string(), id(w[1]), w[2].split(',').map(|v| v.parse().unwrap()).collect())
        })
        .collect();
    let queries = read("cases.txt")
        .lines()
        .filter_map(|l| l.strip_prefix("query "))
        .map(|l| {
            let (name, json) = l.split_once(' ').unwrap();
            (name.to_string(), json.to_string())
        })
        .collect();
    Plate { frame, cloud, cloud_id, cloud_digest, mesh, mesh_id, mesh_digest, regions, queries }
}

impl Plate {
    fn region(&self, name: &str) -> (EntityId, &[u64]) {
        let r = self.regions.iter().find(|r| r.0 == name).unwrap();
        (r.1, &r.2)
    }

    fn query(&self, name: &str) -> Selector {
        let q = self.queries.iter().find(|q| q.0 == name).unwrap();
        Selector::Query(SelectionQuery::from_bytes(q.1.as_bytes().to_vec()).unwrap())
    }

    /// The stored region selections, made on the fixture cloud.
    fn stored(&self) -> Vec<(EntityId, Selection)> {
        self.regions
            .iter()
            .map(|(_, rid, members)| {
                (*rid, Selection::on_element(self.cloud_id, &self.cloud, Domain::Points, members).unwrap())
            })
            .collect()
    }

    fn view(&self) -> View<'_> {
        View {
            measured: ScopeSide { id: self.cloud_id, element: &self.cloud, topology_count: None },
            reference: Some(ScopeSide { id: self.mesh_id, element: &self.mesh, topology_count: None }),
            selections: self.stored(),
        }
    }

    fn selector(&self, token: &str) -> Selector {
        let (kind, arg) = token.split_once(':').unwrap();
        let ids = || arg.split(',').map(|v| v.parse::<u64>().unwrap()).collect::<Vec<_>>();
        match kind {
            "element" => Selector::Element(self.region(arg).0),
            "query" => self.query(arg),
            "points" => Selector::indices(Domain::Points, &ids()).unwrap(),
            "triangles" => Selector::indices(Domain::Triangles, &ids()).unwrap(),
            other => panic!("selector kind {other}"),
        }
    }
}

struct View<'a> {
    measured: ScopeSide<'a>,
    reference: Option<ScopeSide<'a>>,
    selections: Vec<(EntityId, Selection)>,
}

impl ScopeView for View<'_> {
    fn measured(&self) -> ScopeSide<'_> {
        self.measured
    }

    fn reference(&self) -> Option<ScopeSide<'_>> {
        self.reference
    }

    fn selection(&self, id: EntityId) -> Option<&Selection> {
        self.selections.iter().find(|(i, _)| *i == id).map(|(_, s)| s)
    }
}

fn local(measured: Vec<Selector>, reference: Vec<Selector>) -> BestfitScope {
    BestfitScope::Local { measured, reference }
}

fn invalid(err: ScopeError) -> (Side, usize, &'static str, Option<&'static str>) {
    match err {
        ScopeError::SelectorInvalid { side, index, reason, upstream, .. } => (side, index, reason, upstream),
        other => panic!("expected selector_invalid, got {other:?}"),
    }
}

fn uuid(n: u8) -> EntityId {
    let mut b = [0u8; 16];
    b[0] = 0x01;
    b[1] = 0x8f;
    b[6] = 0x70;
    b[8] = 0x80;
    b[15] = n;
    EntityId::from_bytes(b)
}

fn query_bytes(json: &str) -> Selector {
    Selector::Query(SelectionQuery::from_bytes(json.as_bytes().to_vec()).unwrap())
}

/// An `or` of `n` single-ID predicates: `n + 1` AST nodes.
fn wide_query(domain: &str, n: u64, offset: u64) -> String {
    let preds: Vec<String> = (0..n).map(|k| format!("{{\"ids\":{{\"ids\":[{}]}}}}", k + offset)).collect();
    format!("{{\"domain\":\"{domain}\",\"v\":1,\"where\":{{\"or\":[{}]}}}}", preds.join(","))
}

// ------------------------------------------------------------------ oracle cases

#[test]
fn element_digests_match_the_oracle() {
    let p = plate();
    assert_eq!(digest(&p.cloud).to_digest().as_str(), p.cloud_digest);
    assert_eq!(digest(&p.mesh).to_digest().as_str(), p.mesh_digest);
    assert_eq!(p.cloud_digest.len(), 71);
}

#[test]
fn oracle_cases() {
    let p = plate();
    let view = p.view();
    let text = read("cases.txt");
    let mut ran = 0;
    for block in text.split("\n\n").filter(|b| b.starts_with("case ")) {
        let mut name = "";
        let mut scope_kind = "";
        let mut measured = Vec::new();
        let mut reference = Vec::new();
        let mut expect: Vec<(&str, &str)> = Vec::new();
        for line in block.lines() {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "case" => name = rest,
                "scope" => scope_kind = rest,
                "measured" => measured = rest.split_whitespace().map(|t| p.selector(t)).collect(),
                "reference" => reference = rest.split_whitespace().map(|t| p.selector(t)).collect(),
                _ => expect.push((key, rest)),
            }
        }
        let scope = match scope_kind {
            "global" => BestfitScope::Global,
            "local" => local(measured, reference),
            other => panic!("{name}: scope {other}"),
        };
        let got = resolve_scope(&view, &scope);
        for (key, value) in expect {
            match key {
                "error" => {
                    let err = got.clone().expect_err(name);
                    let w: Vec<&str> = value.split_whitespace().collect();
                    assert_eq!(err.code(), w[0], "{name}");
                    match &err {
                        ScopeError::EmptyLocalScope { side } => assert_eq!(side.as_str(), w[1], "{name}"),
                        ScopeError::InsufficientPoints { count, min } => {
                            assert_eq!(count.to_string(), w[1], "{name}");
                            assert_eq!(*min, MIN_POINTS);
                        }
                        other => panic!("{name}: {other:?}"),
                    }
                }
                "count" => assert_eq!(got.as_ref().unwrap().measured_len().to_string(), value, "{name}"),
                "measured_digest" => assert_eq!(got.as_ref().unwrap().measured_digest().as_str(), value, "{name}"),
                "selector_digest" => assert_eq!(got.as_ref().unwrap().selector_digest().as_str(), value, "{name}"),
                "patches" => {
                    let r = got.as_ref().unwrap();
                    match value {
                        "none" => assert!(r.reference_patches().is_none() && r.reference().is_none(), "{name}"),
                        list => {
                            let want: Vec<u64> = list.split(',').map(|v| v.parse().unwrap()).collect();
                            assert_eq!(r.reference_patches().unwrap(), want.as_slice(), "{name}");
                        }
                    }
                }
                "reference_digest" => {
                    let d = got.as_ref().unwrap().reference_digest();
                    assert_eq!(d.as_ref().map_or("none", Digest::as_str), value, "{name}");
                }
                other => panic!("{name}: key {other}"),
            }
        }
        ran += 1;
    }
    assert_eq!(ran, 13, "every oracle case ran");
}

// ------------------------------------------------------------------ acceptance criteria

fn r1_r2(p: &Plate) -> ResolvedScope {
    let s = local(vec![p.selector("element:R1"), p.selector("element:R2")], vec![]);
    resolve_scope(&p.view(), &s).unwrap()
}

#[test]
fn ac1_union_with_overlap_is_sorted_and_unique() {
    let p = plate();
    let r = r1_r2(&p);
    let list = r.measured_indices().unwrap();
    assert_eq!(list.len(), 2900);
    assert!(list.windows(2).all(|w| w[0] < w[1]));
    let mut want: BTreeSet<u64> = p.region("R1").1.iter().copied().collect();
    want.extend(p.region("R2").1.iter().copied());
    assert_eq!(list, want.into_iter().collect::<Vec<_>>().as_slice());
    assert!(!r.is_global());
    let s = r.bestfit_scope();
    assert_eq!(s.measured, Some(list));
    assert_eq!(s.patches, None);
    assert!(!s.is_global());
}

#[test]
fn ac2_reference_patch_set_is_exactly_f3_f7() {
    let p = plate();
    let s = local(vec![p.selector("element:R1")], vec![p.selector("triangles:7"), p.selector("triangles:3")]);
    let r = resolve_scope(&p.view(), &s).unwrap();
    assert_eq!(r.reference_patches().unwrap(), &[3, 7]);
    assert_eq!(r.reference().unwrap().domain(), Domain::Triangles);
    assert_eq!(r.bestfit_scope().patches, Some(&[3u64, 7][..]));
    assert!(r.reference_digest().is_some());
}

#[test]
fn ac3_global_is_every_point_and_no_restriction() {
    let p = plate();
    let r = resolve_scope(&p.view(), &BestfitScope::Global).unwrap();
    assert!(r.is_global());
    assert_eq!(r.measured_len(), 10_000);
    assert_eq!(r.measured().ranges(), &[(0, 10_000)]);
    assert!(r.measured_indices().is_none());
    assert!(r.reference().is_none() && r.reference_patches().is_none() && r.reference_digest().is_none());
    assert!(r.bestfit_scope().is_global());
}

#[test]
fn ac4_selector_matching_nothing_is_empty_local_scope() {
    let p = plate();
    let err = resolve_scope(&p.view(), &local(vec![p.query("far")], vec![])).unwrap_err();
    assert_eq!(err, ScopeError::EmptyLocalScope { side: Side::Measured });
    assert_eq!(err.code(), "empty_local_scope");
    // No measured selector at all is the empty union too.
    let err = resolve_scope(&p.view(), &local(vec![], vec![p.selector("triangles:3")])).unwrap_err();
    assert_eq!(err, ScopeError::EmptyLocalScope { side: Side::Measured });
}

#[test]
fn ac5_five_points_is_insufficient_with_the_count() {
    let p = plate();
    let five: Vec<u64> = p.region("R3").1[..5].to_vec();
    let s = local(vec![Selector::indices(Domain::Points, &five).unwrap()], vec![]);
    let err = resolve_scope(&p.view(), &s).unwrap_err();
    assert_eq!(err, ScopeError::InsufficientPoints { count: 5, min: 6 });
    assert_eq!(err.code(), "insufficient_points");
    assert!(err.to_string().contains("5 measured points"));
    // Six is enough.
    let six: Vec<u64> = p.region("R3").1[..6].to_vec();
    let s = local(vec![Selector::indices(Domain::Points, &six).unwrap()], vec![]);
    assert_eq!(resolve_scope(&p.view(), &s).unwrap().measured_len(), 6);
}

#[test]
fn ac6_order_does_not_change_sets_or_digests() {
    let p = plate();
    let names = ["element:R1", "element:R2", "element:R3", "query:mid"];
    let perms = [[0, 1, 2, 3], [3, 2, 1, 0], [1, 3, 0, 2], [2, 0, 3, 1], [0, 3, 1, 2], [3, 1, 2, 0]];
    let refs = [["triangles:3", "triangles:7", "triangles:0,9"], ["triangles:9,0", "triangles:7", "triangles:3"]];
    let mut first: Option<ResolvedScope> = None;
    for (k, perm) in perms.iter().enumerate() {
        let measured = perm.iter().map(|&i| p.selector(names[i])).collect();
        let reference = refs[k % 2].iter().map(|t| p.selector(t)).collect();
        let r = resolve_scope(&p.view(), &local(measured, reference)).unwrap();
        match &first {
            None => first = Some(r),
            Some(f) => assert_eq!(&r, f, "permutation {k}"),
        }
    }
    let f = first.unwrap();
    assert_eq!(f.reference_patches().unwrap(), &[0, 3, 7, 9]);
    // R1 + R2 (2,900) + R3 (500) + the 400 box points, of which the 5 x 20 in grid columns
    // 33..=37 (x 100.5 to 112.5 mm) already lie in R2.
    assert_eq!(f.measured_len(), 2900 + 500 + 400 - 100);
}

// ------------------------------------------------------------------ selector kinds

#[test]
fn stored_query_selection_equals_the_inline_query() {
    let p = plate();
    let mut view = p.view();
    let q = p.queries.iter().find(|q| q.0 == "mid").unwrap();
    let body = SelectionBody::Query(SelectionQuery::from_bytes(q.1.as_bytes().to_vec()).unwrap());
    let stored = uuid(0x40);
    // A query is a definition: it is evaluated on the current element whatever digest it
    // was saved with.
    view.selections.push((stored, Selection::new(p.cloud_id, digest(&p.mesh), body)));
    let a = resolve_scope(&view, &local(vec![Selector::Element(stored)], vec![])).unwrap();
    let b = resolve_scope(&view, &local(vec![p.query("mid")], vec![])).unwrap();
    assert_eq!(a.measured(), b.measured());
    assert_eq!(a.measured_digest(), b.measured_digest());
    assert_eq!(a.measured_len(), 400);
    // Different selectors, so the selector digests differ.
    assert_ne!(a.selector_digest(), b.selector_digest());
}

#[test]
fn many_scattered_selectors_merge_like_a_set_union() {
    let p = plate();
    // Six selectors of 2,000 single-point ranges each (alternating parities and offsets),
    // enough to pass the merge buffer's slack and force re-coalescing mid-way.
    let mut want = BTreeSet::new();
    let mut measured = Vec::new();
    for k in 0..6u64 {
        let ids: Vec<u64> = (0..2000u64).map(|i| (i * 2 + (k % 2) + 1000 * k) % 10_000).collect();
        want.extend(ids.iter().copied());
        measured.push(Selector::indices(Domain::Points, &ids).unwrap());
    }
    let r = resolve_scope(&p.view(), &local(measured, vec![])).unwrap();
    assert_eq!(r.measured_indices().unwrap(), want.into_iter().collect::<Vec<_>>().as_slice());
}

#[test]
fn mesh_vertices_can_be_the_measured_side() {
    let p = plate();
    let view = View {
        measured: ScopeSide { id: p.mesh_id, element: &p.mesh, topology_count: None },
        reference: None,
        selections: vec![],
    };
    let s = local(vec![Selector::indices(Domain::Points, &[14, 0, 3, 7, 11, 5, 9]).unwrap()], vec![]);
    let r = resolve_scope(&view, &s).unwrap();
    assert_eq!(r.measured_indices().unwrap(), &[0, 3, 5, 7, 9, 11, 14]);
    assert_eq!(resolve_scope(&view, &BestfitScope::Global).unwrap().measured_len(), 15);
}

fn cad_body(p: &Plate) -> GeometryElement {
    let aabb = Aabb::new([0.0, 0.0, 0.0], [0.3, 0.2, 0.0004]).unwrap();
    GeometryElement::CadBody(CadBodyRef::new(p.frame, uuid(0x50).to_bytes(), Digest::from_bytes([7; 32]), aabb))
}

#[test]
fn cad_faces_on_a_cad_reference() {
    let p = plate();
    let body = cad_body(&p);
    let mut view = p.view();
    view.reference = Some(ScopeSide { id: uuid(0x50), element: &body, topology_count: Some(12) });
    let r1 = p.selector("element:R1");
    let s =
        local(vec![r1.clone()], vec![Selector::cad_faces(&[7, 3, 3]).unwrap(), Selector::cad_faces(&[11]).unwrap()]);
    let r = resolve_scope(&view, &s).unwrap();
    assert_eq!(r.reference_patches().unwrap(), &[3, 7, 11]);
    assert_eq!(r.reference().unwrap().domain(), Domain::Faces);
    // Face 12 of a 12-face body.
    let s = local(vec![r1.clone()], vec![Selector::cad_faces(&[3, 12]).unwrap()]);
    let (side, index, reason, upstream) = invalid(resolve_scope(&view, &s).unwrap_err());
    assert_eq!((side, index, reason, upstream), (Side::Reference, 0, "out_of_range", Some("index_out_of_range")));
    // Mesh triangles are not faces of a body.
    let s = local(vec![r1.clone()], vec![p.selector("triangles:3")]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()).2, "domain_mismatch");
    // A query on the body's faces needs a CAD evaluator, which this view does not have.
    let q =
        query_bytes(r#"{"domain":"faces","v":1,"where":{"in_body":{"body":"018f0000-0000-7000-8000-000000000050"}}}"#);
    let (_, _, reason, upstream) = invalid(resolve_scope(&view, &local(vec![r1.clone()], vec![q])).unwrap_err());
    assert_eq!((reason, upstream), ("query_eval", Some("unsupported_predicate")));
    // Without the face count the body cannot be checked.
    view.reference = Some(ScopeSide { id: uuid(0x50), element: &body, topology_count: None });
    let s = local(vec![r1], vec![Selector::cad_faces(&[3]).unwrap()]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Reference, 0, "face_count_unknown", None));
}

// ------------------------------------------------------------------ refusals

#[test]
fn stale_selection_is_refused() {
    let p = plate();
    // The same plate with point 0 moved by one micrometre in z.
    let text = read("cloud.txt");
    let mut pts: Vec<[f64; 3]> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            [um(w[0]), um(w[1]), um(w[2])]
        })
        .collect();
    pts[0][2] += 1e-6;
    let moved = GeometryElement::PointCloud(PointCloud::from_points(p.frame, &pts).unwrap());
    let mut view = p.view();
    let old = uuid(0x41);
    view.selections
        .push((old, Selection::on_element(p.cloud_id, &moved, Domain::Points, &[1, 2, 3, 4, 5, 6]).unwrap()));
    let s = local(vec![p.selector("element:R1"), Selector::Element(old)], vec![]);
    let (side, index, reason, upstream) = invalid(resolve_scope(&view, &s).unwrap_err());
    assert_eq!((side, index, reason, upstream), (Side::Measured, 1, "stale_selection", Some("stale_selection")));
}

#[test]
fn unknown_wrong_target_domain_and_range_refusals() {
    let p = plate();
    let mut view = p.view();
    let r1 = p.selector("element:R1");
    // Unknown element ID.
    let s = local(vec![r1.clone(), Selector::Element(uuid(0x99))], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 1, "unknown_element", None));
    // A selection made on the reference mesh used on the measured side.
    let on_mesh = uuid(0x42);
    view.selections.push((on_mesh, Selection::on_element(p.mesh_id, &p.mesh, Domain::Triangles, &[1, 2]).unwrap()));
    let s = local(vec![Selector::Element(on_mesh)], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 0, "wrong_target", None));
    // ... and on the reference side it is fine.
    let s = local(vec![r1.clone()], vec![Selector::Element(on_mesh)]);
    assert_eq!(resolve_scope(&view, &s).unwrap().reference_patches().unwrap(), &[1, 2]);
    // Triangles on the measured side, points on the reference side, a triangle query on the
    // measured side.
    let s = local(vec![p.selector("triangles:1,2,3,4,5,6")], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 0, "domain_mismatch", None));
    let s = local(vec![r1.clone()], vec![p.selector("triangles:1"), p.selector("points:1")]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Reference, 1, "domain_mismatch", None));
    let q = query_bytes(r#"{"domain":"triangles","v":1,"where":{"all":{}}}"#);
    let s = local(vec![r1.clone(), q], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 1, "domain_mismatch", None));
    // Out of range on both sides.
    let s = local(vec![p.selector("points:1,2,3,4,5,10000")], vec![]);
    let got = invalid(resolve_scope(&view, &s).unwrap_err());
    assert_eq!(got, (Side::Measured, 0, "out_of_range", Some("index_out_of_range")));
    let s = local(vec![r1], vec![p.selector("triangles:16")]);
    let got = invalid(resolve_scope(&view, &s).unwrap_err());
    assert_eq!(got, (Side::Reference, 0, "out_of_range", Some("index_out_of_range")));
}

/// Asserts that `a` and `b` have the same sets and digests.
fn same_result(a: &ResolvedScope, b: &ResolvedScope) {
    assert_eq!(a.measured(), b.measured());
    assert_eq!(a.measured_indices(), b.measured_indices());
    assert_eq!(a.reference(), b.reference());
    assert_eq!(a.reference_patches(), b.reference_patches());
    assert_eq!(a.selector_digest(), b.selector_digest());
    assert_eq!(a.measured_digest(), b.measured_digest());
    assert_eq!(a.reference_digest(), b.reference_digest());
}

#[test]
fn repeated_selectors_merge_into_one_in_every_spelling() {
    let p = plate();
    let view = p.view();
    let (r1, r2) = (p.selector("element:R1"), p.selector("element:R2"));
    let (f3, f7) = (p.selector("triangles:3"), p.selector("triangles:7"));
    let once = resolve_scope(&view, &local(vec![r1.clone(), r2.clone()], vec![f3.clone(), f7.clone()])).unwrap();
    assert_eq!((once.merged_duplicates(Side::Measured), once.merged_duplicates(Side::Reference)), (0, 0));
    let s = local(vec![r1.clone(), r2.clone(), r1.clone(), r2.clone(), r1.clone()], vec![f3.clone(), f7, f3]);
    let twice = resolve_scope(&view, &s).unwrap();
    same_result(&twice, &once);
    assert_eq!((twice.merged_duplicates(Side::Measured), twice.merged_duplicates(Side::Reference)), (3, 1));
    // One index set in two orders.
    let a = resolve_scope(&view, &local(vec![p.selector("points:1,2,3,4,5,6")], vec![])).unwrap();
    let s = local(vec![p.selector("points:1,2,3,4,5,6"), p.selector("points:6,5,4,3,2,1")], vec![]);
    let b = resolve_scope(&view, &s).unwrap();
    same_result(&b, &a);
    assert_eq!(b.merged_duplicates(Side::Measured), 1);
    // One query with its keys in another order: the canonical forms are equal.
    let qa = query_bytes(r#"{"domain":"points","v":1,"where":{"ids":{"ids":[1,2,3,4,5,6]}}}"#);
    let qb = query_bytes(r#"{"where":{"ids":{"ids":[1,2,3,4,5,6]}},"v":1,"domain":"points"}"#);
    let a = resolve_scope(&view, &local(vec![r1.clone(), qa.clone()], vec![])).unwrap();
    let b = resolve_scope(&view, &local(vec![qb, r1.clone(), qa], vec![])).unwrap();
    same_result(&b, &a);
    assert_eq!(b.merged_duplicates(Side::Measured), 1);
    // A refusal names the first caller position of a repeated selector.
    let bad = Selector::Element(uuid(0x99));
    let s = local(vec![r1, bad.clone(), r2, bad], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 1, "unknown_element", None));
}

#[test]
fn reference_selectors_need_a_usable_reference() {
    let p = plate();
    let mut view = p.view();
    view.reference = None;
    let r1 = p.selector("element:R1");
    // Without reference selectors no reference is needed.
    let r = resolve_scope(&view, &local(vec![r1.clone()], vec![])).unwrap();
    assert_eq!(r.measured_len(), 1000);
    assert!(r.reference_patches().is_none());
    let s = local(vec![r1.clone()], vec![p.selector("triangles:3")]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Reference, 0, "no_reference", None));
    // A point cloud has no patches.
    view.reference = Some(ScopeSide { id: p.cloud_id, element: &p.cloud, topology_count: None });
    let s = local(vec![r1.clone()], vec![p.selector("points:3")]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Reference, 0, "reference_kind", None));
    // A reference query that selects no triangle.
    let view = p.view();
    let none = query_bytes(r#"{"domain":"triangles","v":1,"where":{"ids":{"ids":[]}}}"#);
    let err = resolve_scope(&view, &local(vec![r1], vec![none])).unwrap_err();
    assert_eq!(err, ScopeError::EmptyLocalScope { side: Side::Reference });
}

#[test]
fn malformed_and_unsupported_queries_are_refused() {
    let p = plate();
    let view = p.view();
    let r1 = p.selector("element:R1");
    let bad = [
        "{",
        "\u{feff}{\"domain\":\"points\",\"v\":1,\"where\":{\"all\":{}}}",
        r#"{"domain":"points","v":2,"where":{"all":{}}}"#,
        r#"{"domain":"points","v":1,"where":{"all":{}},"extra":1}"#,
    ];
    for (k, text) in bad.iter().enumerate() {
        let s = local(vec![r1.clone(), query_bytes(text)], vec![]);
        let (side, index, reason, upstream) = invalid(resolve_scope(&view, &s).unwrap_err());
        assert_eq!((side, index, reason), (Side::Measured, 1, "bad_query"), "case {k}");
        assert!(upstream.is_some(), "case {k}");
    }
    // A CAD predicate on the measured cloud without a CAD evaluator.
    let q =
        query_bytes(r#"{"domain":"points","v":1,"where":{"in_body":{"body":"018f0000-0000-7000-8000-000000000050"}}}"#);
    let (_, index, reason, upstream) = invalid(resolve_scope(&view, &local(vec![q], vec![])).unwrap_err());
    assert_eq!((index, reason, upstream), (0, "query_eval", Some("unsupported_predicate")));
    // A stored query selection that does not parse.
    let mut view = p.view();
    let broken = uuid(0x43);
    let body = SelectionBody::Query(SelectionQuery::from_bytes(b"[]".to_vec()).unwrap());
    view.selections.push((broken, Selection::new(p.cloud_id, digest(&p.cloud), body)));
    let s = local(vec![Selector::Element(broken)], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()).2, "bad_query");
}

#[test]
fn query_work_is_bounded_per_side_however_it_is_split() {
    let p = plate();
    let mut view = p.view();
    // Two inline queries of 601 nodes each: 1,202 > 1,024.
    let a = query_bytes(&wide_query("points", 600, 0));
    let b = query_bytes(&wide_query("points", 600, 600));
    let s = local(vec![a.clone(), b], vec![]);
    let err = resolve_scope(&view, &s).unwrap_err();
    assert!(err.to_string().contains(&MAX_QUERY_NODES.to_string()), "{err}");
    assert_eq!(invalid(err), (Side::Measured, 1, "query_budget", None));
    // A repeated query is evaluated, and charged, once.
    let r = resolve_scope(&view, &local(vec![a.clone(), a.clone()], vec![])).unwrap();
    assert_eq!((r.measured_len(), r.merged_duplicates(Side::Measured)), (600, 1));
    // One of them alone is within the budget.
    assert_eq!(resolve_scope(&view, &local(vec![a.clone()], vec![])).unwrap().measured_len(), 600);
    // A stored query shares the inline queries' budget.
    let stored = uuid(0x44);
    let q = wide_query("points", 600, 1200);
    let body = SelectionBody::Query(SelectionQuery::from_bytes(q.into_bytes()).unwrap());
    view.selections.push((stored, Selection::new(p.cloud_id, digest(&p.cloud), body)));
    let s = local(vec![Selector::Element(stored), a], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 0, "query_budget", None));
    // The reference side has its own budget.
    let s = local(vec![p.selector("element:R1")], vec![query_bytes(&wide_query("triangles", 10, 0))]);
    assert_eq!(resolve_scope(&view, &s).unwrap().reference_patches().unwrap().len(), 10);
}

#[test]
fn selector_count_and_inline_size_are_bounded() {
    let p = plate();
    let view = p.view();
    let many: Vec<Selector> =
        (0..=MAX_SELECTORS as u64).map(|k| Selector::indices(Domain::Points, &[k]).unwrap()).collect();
    let err = resolve_scope(&view, &local(many.clone(), vec![])).unwrap_err();
    assert_eq!(
        err,
        ScopeError::TooManySelectors { side: Side::Measured, count: MAX_SELECTORS + 1, max: MAX_SELECTORS }
    );
    assert_eq!(err.code(), "too_many_selectors");
    let tris: Vec<Selector> =
        (0..=MAX_SELECTORS as u64).map(|k| Selector::indices(Domain::Triangles, &[k]).unwrap()).collect();
    let err = resolve_scope(&view, &local(vec![p.selector("element:R1")], tris)).unwrap_err();
    assert_eq!(err.code(), "too_many_selectors");
    // Exactly the maximum is accepted.
    let r = resolve_scope(&view, &local(many[..MAX_SELECTORS].to_vec(), vec![])).unwrap();
    assert_eq!(r.measured().ranges(), &[(0, MAX_SELECTORS as u64)]);
    // An inline index set of one range too many.
    let ranges: Vec<(u64, u64)> = (0..=MAX_INLINE_RANGES as u64).map(|k| (2 * k, 2 * k + 1)).collect();
    let big = IndexSet::from_ranges(Domain::Points, &ranges, u64::MAX).unwrap();
    let s = local(vec![p.selector("element:R1"), Selector::Indices(big)], vec![]);
    assert_eq!(invalid(resolve_scope(&view, &s).unwrap_err()), (Side::Measured, 1, "inline_too_large", None));
    // Inline sets each within the per-set cap, but past the per-side total: `full` full sets
    // reach the total exactly, one more crosses it.
    let per = MAX_INLINE_RANGES as u64;
    let full = MAX_INLINE_RANGES_TOTAL / MAX_INLINE_RANGES;
    let sets: Vec<Selector> = (0..=full as u64)
        .map(|j| {
            let ranges: Vec<(u64, u64)> = (0..per).map(|k| (2 * (k + j * per), 2 * (k + j * per) + 1)).collect();
            Selector::Indices(IndexSet::from_ranges(Domain::Points, &ranges, u64::MAX).unwrap())
        })
        .collect();
    let err = resolve_scope(&view, &local(sets.clone(), vec![])).unwrap_err();
    assert!(err.to_string().contains(&MAX_INLINE_RANGES_TOTAL.to_string()), "{err}");
    assert_eq!(invalid(err), (Side::Measured, full, "inline_too_large", None));
    // Within the total, the sets get as far as resolution (and are out of the cloud's range).
    let got = invalid(resolve_scope(&view, &local(sets[..full].to_vec(), vec![])).unwrap_err());
    assert_eq!((got.1, got.2), (0, "out_of_range"));
}

#[test]
fn measured_side_must_have_points_and_global_needs_six() {
    let p = plate();
    let body = cad_body(&p);
    let view = View {
        measured: ScopeSide { id: uuid(0x50), element: &body, topology_count: Some(12) },
        reference: None,
        selections: vec![],
    };
    let err = resolve_scope(&view, &BestfitScope::Global).unwrap_err();
    assert_eq!(err.code(), "measured_unsupported");
    assert!(err.to_string().contains("cad_body_ref"));
    // No point at all is the empty set (REQ-003), before the size check.
    let none = GeometryElement::PointCloud(PointCloud::from_points(p.frame, &[]).unwrap());
    let view = View {
        measured: ScopeSide { id: p.cloud_id, element: &none, topology_count: None },
        reference: None,
        selections: vec![],
    };
    let err = resolve_scope(&view, &BestfitScope::Global).unwrap_err();
    assert_eq!(err, ScopeError::EmptyLocalScope { side: Side::Measured });
    for n in [1usize, 5] {
        let pts: Vec<[f64; 3]> = (0..n).map(|k| [k as f64 * 0.01, 0.002 * (k * k) as f64, 0.0]).collect();
        let small = GeometryElement::PointCloud(PointCloud::from_points(p.frame, &pts).unwrap());
        let view = View {
            measured: ScopeSide { id: p.cloud_id, element: &small, topology_count: None },
            reference: None,
            selections: vec![],
        };
        let err = resolve_scope(&view, &BestfitScope::Global).unwrap_err();
        assert_eq!(err, ScopeError::InsufficientPoints { count: n as u64, min: MIN_POINTS }, "n = {n}");
    }
}

#[test]
fn error_codes_and_messages_are_stable() {
    let cases: Vec<(ScopeError, &str, &str)> = vec![
        (ScopeError::EmptyLocalScope { side: Side::Reference }, "empty_local_scope", "reference selection is empty"),
        (ScopeError::InsufficientPoints { count: 2, min: 6 }, "insufficient_points", "2 measured points"),
        (
            ScopeError::SelectorInvalid {
                side: Side::Measured,
                index: 3,
                reason: "stale_selection",
                upstream: Some("stale_selection"),
                detail: "x".into(),
            },
            "selector_invalid",
            "measured selector 3: stale_selection (stale_selection): x",
        ),
        (ScopeError::TooManySelectors { side: Side::Measured, count: 9, max: 8 }, "too_many_selectors", "9 measured"),
        (ScopeError::AllocationFailed, "allocation_failed", "allocation_failed"),
    ];
    for (err, code, text) in cases {
        assert_eq!(err.code(), code);
        assert!(err.to_string().contains(text), "{err}");
    }
    assert_eq!(Side::Measured.to_string(), "measured");
    assert!(Selector::cad_faces(&[u64::MAX]).is_err());
}
