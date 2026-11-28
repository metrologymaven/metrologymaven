//! GEO.CAD.ASSY.FLAT acceptance tests.
//!
//! The expected plans come from outside the Rust code: `fixtures/geo/cad/assy/flat_expected.json`,
//! written by the independent stdlib Python reference
//! `fixtures/geo/cad/assy/make_flat_fixtures.py` (exact rational composition and
//! classification, plus the IEEE-754 bit patterns of the pinned evaluation order) from the
//! hand-written trees `three_level.json`, `mirrored.json` and `cycle.json`. The other cases
//! are hand-labelled from the spec's rules.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_cad::assy::flat::{COMPONENT_COST, INSTANCE_COST, MAX_ASSEMBLY_DEPTH, MAX_OCCURRENCES, REJECTED_COST};
use fid_geo_cad::{
    classify_placement, flatten, flatten_with, AsmNode, AssemblyTree, BodyId, EmptyReason, FlatError, FlattenLimits,
    FlattenPlan, FrameParent, FrameSpec, Instance, InstancePath, Label, Occurrence, Placement, PlacementError,
    PlacementReason, Rejected, TopologyId,
};
use fid_geo_frame::{Matrix3, Rigid, Similarity, Transform};
use fid_num::rng::{shuffle, Address, Cursor};

mod common;

use common::*;

const I3: Matrix3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const RZ90: Matrix3 = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
const BODY: BodyId = [0xa1; 16];

// ---------------------------------------------------------------- fixture reading

fn label(s: &str) -> TopologyId {
    TopologyId::Imported(Label::new(s).unwrap())
}

fn m3(j: &J) -> Matrix3 {
    let r = j.arr();
    assert_eq!(r.len(), 3);
    [r[0].v3(), r[1].v3(), r[2].v3()]
}

fn placement(j: &J) -> Placement {
    if let Some(m) = j.opt("matrix4") {
        let rows: Vec<[f64; 4]> = m
            .arr()
            .iter()
            .map(|r| {
                let v = r.fs();
                [v[0], v[1], v[2], v[3]]
            })
            .collect();
        Placement::from_matrix4(&[rows[0], rows[1], rows[2], rows[3]]).unwrap()
    } else {
        let p = j.get("parts");
        Placement::from_parts(&m3(p.get("rotation")), p.get("translation").v3(), p.get("scale").v3())
    }
}

fn body_id(s: &str) -> BodyId {
    unhex(s).try_into().unwrap()
}

fn tree_of(fx: &J) -> AssemblyTree {
    let nodes = fx
        .get("nodes")
        .arr()
        .iter()
        .map(|n| match n.opt("body") {
            Some(b) => AsmNode::Body { body: body_id(b.str()) },
            None => AsmNode::Assembly {
                children: n
                    .get("assembly")
                    .arr()
                    .iter()
                    .map(|o| Occurrence {
                        label: label(o.get("label").str()),
                        placement: placement(o.get("placement")),
                        target: o.get("target").u(),
                    })
                    .collect(),
            },
        })
        .collect();
    AssemblyTree { nodes, root: fx.get("root").u() }
}

fn fixture(name: &str) -> AssemblyTree {
    tree_of(&load(&format!("../assy/{name}")))
}

fn expected(name: &str) -> J {
    load("../assy/flat_expected.json").get("plans").get(name).clone()
}

fn labels_of(p: &InstancePath) -> Vec<String> {
    p.components()
        .iter()
        .map(|c| match c {
            TopologyId::Imported(l) => l.as_str().to_string(),
            TopologyId::Derived(_) => panic!("derived component"),
        })
        .collect()
}

fn strs(j: &J) -> Vec<String> {
    j.arr().iter().map(|s| s.str().to_string()).collect()
}

fn bits_hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

/// Checks every instance, frame and rejected entry of `plan` against the oracle.
fn check_plan(plan: &FlattenPlan, want: &J) {
    let insts = want.get("instances").arr();
    assert_eq!(plan.instances().len(), insts.len());
    assert_eq!(plan.frames().len(), insts.len());
    for ((inst, frame), w) in plan.instances().iter().zip(plan.frames()).zip(insts) {
        assert_eq!(labels_of(inst.instance_path()), strs(w.get("instance_path")));
        assert_eq!(hex(inst.definition()), w.get("definition").str());
        assert_eq!(inst.id().to_string(), w.get("instance_id").str());
        assert_eq!(frame.id().to_string(), w.get("frame_id").str());
        assert_eq!(inst.frame(), frame.id());
        assert_eq!(frame.parent(), FrameParent::AssemblyRoot);
        let t = frame.transform();
        assert_eq!(t.is_rigid(), w.get("kind").str() == "rigid", "{:?}", w.get("instance_path"));
        let rot: Vec<String> = t.rotation().iter().flatten().map(|x| bits_hex(*x)).collect();
        // AC-5: the same bit patterns (signs of zeros included) on every platform.
        assert_eq!(rot, strs(w.get("rotation")), "{:?}", w.get("instance_path"));
        let tr: Vec<String> = t.translation().iter().map(|x| bits_hex(*x)).collect();
        assert_eq!(tr, strs(w.get("translation")));
        assert_eq!(bits_hex(t.scale()), w.get("scale").str());
    }
    let rej = want.get("rejected").arr();
    assert_eq!(plan.rejected().len(), rej.len());
    for (r, w) in plan.rejected().iter().zip(rej) {
        assert_eq!(labels_of(r.instance_path()), strs(w.get("instance_path")));
        assert_eq!(hex(r.definition()), w.get("definition").str());
        assert_eq!(r.reason().code(), w.get("reason").str());
    }
    assert_eq!(plan.occurrences(), want.get("occurrences").u());
    assert_eq!(plan.unreachable_nodes(), want.get("unreachable_nodes").u());
}

// ---------------------------------------------------------------- AC-1, AC-5

/// AC-1: five instances whose frame transforms equal the exact composition (the oracle checks
/// that every expected double is the exact rational value, so bit equality is a relative error
/// of 0, inside 1e-15). AC-5: the bit patterns are committed, so every CI platform compares
/// with the same bits.
#[test]
fn ac1_ac5_three_level() {
    let plan = flatten(&fixture("three_level.json")).unwrap();
    check_plan(&plan, &expected("three_level.json"));
    assert_eq!(plan.instances().len(), 5);
    assert!(plan.rejected().is_empty());
    // The occurrence of B under the uniform scale 2 is a similarity.
    let kinds: Vec<bool> = plan.frames().iter().map(|f| f.transform().is_rigid()).collect();
    assert_eq!(kinds, [true, true, true, false, false]);
    assert!(plan.frames().iter().all(|f| f.transform().scale() == 1.0 || f.transform().scale() == 2.0));
    // Nominal size: five instances with two-component paths of three-byte labels.
    assert_eq!(plan.plan_bytes(), 5 * (INSTANCE_COST + 2 * (COMPONENT_COST + 3)));
}

// ---------------------------------------------------------------- AC-2

#[test]
fn ac2_mirror_and_non_uniform_scale_rejected() {
    let plan = flatten(&fixture("mirrored.json")).unwrap();
    check_plan(&plan, &expected("mirrored.json"));
    let reasons: Vec<PlacementReason> = plan.rejected().iter().map(Rejected::reason).collect();
    assert_eq!(
        reasons,
        [PlacementReason::Improper { det: -1.0 }, PlacementReason::NonUniformScale { ratios: [0.5, 0.5, 2.0] }]
    );
    assert_eq!(Rejected::CODE, "unsupported_placement");
    // The mirror inside a mirror composes to a proper rotation and is placed.
    let placed: Vec<Vec<String>> = plan.instances().iter().map(|i| labels_of(i.instance_path())).collect();
    assert_eq!(placed, [vec!["m3".to_string()], vec!["m4".to_string(), "m5".to_string()]]);
    assert_eq!(plan.unreachable_nodes(), 1);
    assert_eq!(
        plan.plan_bytes(),
        2 * REJECTED_COST + 2 * (COMPONENT_COST + 2) + INSTANCE_COST * 2 + 3 * (COMPONENT_COST + 2)
    );
}

// ---------------------------------------------------------------- AC-3

#[test]
fn ac3_cycle() {
    let want = expected("cycle.json");
    assert_eq!(want.get("error").str(), "AssemblyCycle");
    let e = flatten(&fixture("cycle.json")).unwrap_err();
    assert_eq!(e.code(), "AssemblyCycle");
    let FlatError::AssemblyCycle { instance_path } = &e else { panic!("expected AssemblyCycle, got {e:?}") };
    assert_eq!(labels_of(instance_path), strs(want.get("instance_path")));
    assert_eq!(e.to_string(), "assembly cycle at \"c1\"/\"c2\"");
}

// ---------------------------------------------------------------- AC-4

/// Every bit of a plan, for byte comparison.
fn encode(plan: &FlattenPlan) -> Vec<u8> {
    let mut out = Vec::new();
    let put_path = |out: &mut Vec<u8>, p: &InstancePath| out.extend_from_slice(&p.to_bytes());
    for (inst, frame) in plan.instances().iter().zip(plan.frames()) {
        out.extend_from_slice(&inst.id().to_bytes());
        out.extend_from_slice(inst.definition());
        out.extend_from_slice(&inst.frame().to_bytes());
        put_path(&mut out, inst.instance_path());
        out.extend_from_slice(&frame.id().to_bytes());
        let t = frame.transform();
        out.push(u8::from(t.is_rigid()));
        for x in t.rotation().iter().flatten().chain(t.translation().iter()).chain([t.scale()].iter()) {
            out.extend_from_slice(&x.to_bits().to_le_bytes());
        }
    }
    for r in plan.rejected() {
        put_path(&mut out, r.instance_path());
        out.extend_from_slice(r.definition());
        out.extend_from_slice(r.reason().code().as_bytes());
    }
    out.extend_from_slice(&(plan.occurrences() as u64).to_le_bytes());
    out.extend_from_slice(&(plan.unreachable_nodes() as u64).to_le_bytes());
    out.extend_from_slice(&(plan.plan_bytes() as u64).to_le_bytes());
    out
}

/// The same tree with its nodes permuted by `perm` (new index `k` holds old node `perm[k]`)
/// and every assembly's occurrences reversed.
fn permuted(tree: &AssemblyTree, perm: &[usize]) -> AssemblyTree {
    let mut new_of = vec![0; perm.len()];
    for (k, &old) in perm.iter().enumerate() {
        new_of[old] = k;
    }
    let nodes = perm
        .iter()
        .map(|&old| match &tree.nodes[old] {
            AsmNode::Body { body } => AsmNode::Body { body: *body },
            AsmNode::Assembly { children } => AsmNode::Assembly {
                children: children.iter().rev().map(|o| Occurrence { target: new_of[o.target], ..o.clone() }).collect(),
            },
        })
        .collect();
    AssemblyTree { nodes, root: new_of[tree.root] }
}

#[test]
fn ac4_input_order_independent() {
    for name in ["three_level.json", "mirrored.json"] {
        let tree = fixture(name);
        let base = encode(&flatten(&tree).unwrap());
        let mut rng = Cursor::new(Address { seed: 9, stream: 0 }, 0);
        for _ in 0..8 {
            let mut perm: Vec<usize> = (0..tree.nodes.len()).collect();
            shuffle(&mut perm, &mut rng).unwrap();
            let shuffled = permuted(&tree, &perm);
            assert_eq!(encode(&flatten(&shuffled).unwrap()), base, "{name} {perm:?}");
        }
    }
}

// ---------------------------------------------------------------- classification

fn affine(l: Matrix3, t: [f64; 3]) -> Placement {
    let row = |i: usize| [l[i][0], l[i][1], l[i][2], t[i]];
    Placement::from_matrix4(&[row(0), row(1), row(2), [0.0, 0.0, 0.0, 1.0]]).unwrap()
}

fn scaled(s: f64) -> Matrix3 {
    I3.map(|r| r.map(|x| x * s))
}

#[test]
fn classify_rigid_and_similarity() {
    let t = [0.25, -0.5, 1.0];
    let rigid = classify_placement(&affine(RZ90, t)).unwrap();
    assert_eq!(rigid, Transform::Rigid(Rigid::new(RZ90, t).unwrap()));
    // Scale 3 about RZ90: s² = 9, s = 3, R = L / 3 exactly.
    let l = RZ90.map(|r| r.map(|x| 3.0 * x));
    let sim = classify_placement(&affine(l, t)).unwrap();
    assert_eq!(sim, Transform::Similarity(Similarity::new(Rigid::new(RZ90, t).unwrap(), 3.0).unwrap()));
    // A transform round-trips through a placement.
    for tr in [rigid, sim] {
        assert_eq!(classify_placement(&Placement::from_transform(&tr)).unwrap(), tr);
    }
}

#[test]
fn classify_rejections_in_pinned_order() {
    let zero = [0.0; 3];
    let shear = [[1.0, 0.6, 0.0], [0.0, 0.8, 0.0], [0.0, 0.0, 1.0]];
    match classify_placement(&affine(shear, zero)) {
        Err(PlacementReason::NotOrthonormal { residual }) => assert!((0.8..0.9).contains(&residual), "{residual}"),
        other => panic!("{other:?}"),
    }
    let mirror = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
    assert_eq!(classify_placement(&affine(mirror, zero)), Err(PlacementReason::Improper { det: -1.0 }));
    // A scaled mirror is still a mirror once the scale is divided out.
    let big_mirror = mirror.map(|r| r.map(|x| 4.0 * x));
    assert_eq!(classify_placement(&affine(big_mirror, zero)), Err(PlacementReason::Improper { det: -1.0 }));
    let stretch = Placement::from_parts(&I3, zero, [1.0, 1.0, 2.0]);
    assert_eq!(classify_placement(&stretch), Err(PlacementReason::NonUniformScale { ratios: [0.5, 0.5, 2.0] }));
    // Sheared and non-uniform: the scale test comes first.
    let both = [[1.0, 0.5, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    match classify_placement(&affine(both, zero)) {
        Err(PlacementReason::NonUniformScale { ratios }) => {
            // c = (1, 1.25, 1), mean 13/12.
            assert!((ratios[1] - 15.0 / 13.0).abs() < 1e-15 && (ratios[0] - 12.0 / 13.0).abs() < 1e-15, "{ratios:?}");
        }
        other => panic!("{other:?}"),
    }
    let mut nan = I3;
    nan[1][2] = f64::NAN;
    assert_eq!(classify_placement(&affine(nan, zero)), Err(PlacementReason::NonFinite));
    assert_eq!(classify_placement(&affine(I3, [0.0, f64::INFINITY, 0.0])), Err(PlacementReason::NonFinite));
    assert_eq!(classify_placement(&affine(I3, [f64::NEG_INFINITY, 0.0, 0.0])), Err(PlacementReason::NonFinite));
    // Out of range: a zero matrix, a scale below 2^-1022 and a scale above f64::MAX.
    assert_eq!(classify_placement(&affine([[0.0; 3]; 3], zero)), Err(PlacementReason::ScaleOutOfRange { scale: 0.0 }));
    match classify_placement(&affine(scaled(1e-310), zero)) {
        Err(PlacementReason::ScaleOutOfRange { scale }) => assert!(scale > 0.0 && scale < f64::MIN_POSITIVE),
        other => panic!("{other:?}"),
    }
    // A proper rotation with entries of magnitude 2/3 and 1/3 times 1.35 f64::MAX: every entry
    // is finite, the scale is not.
    let (a, b) = (f64::MAX * 0.9, f64::MAX * 0.45);
    let huge = [[-a, -a, b], [-a, b, -a], [b, -a, -a]];
    assert_eq!(classify_placement(&affine(huge, zero)), Err(PlacementReason::ScaleOutOfRange { scale: f64::INFINITY }));
    // The smallest normal scale is accepted: 2^-1022 exactly.
    let floor = f64::MIN_POSITIVE;
    let sim = classify_placement(&affine(scaled(floor), zero)).unwrap();
    assert_eq!(sim.scale(), floor);
    assert_eq!(sim.rotation(), I3);
}

/// The decisions are made on `L 2^-e`, so extreme scales get the reasons of the spec, and a
/// valid similarity of any representable scale is placed.
#[test]
fn classify_extreme_scales() {
    let zero = [0.0; 3];
    let diag = |x: f64, z: f64| [[x, 0.0, 0.0], [0.0, x, 0.0], [0.0, 0.0, z]];
    for (x, z) in [(1e200, 2e200), (1e-160, 2e-160), (1e-310, 2e-310)] {
        match classify_placement(&affine(diag(x, z), zero)) {
            Err(PlacementReason::NonUniformScale { ratios }) => {
                for (r, want) in ratios.iter().zip([0.5, 0.5, 2.0]) {
                    assert!((r - want).abs() <= 4.0 * f64::EPSILON, "{x}: {ratios:?}");
                }
            }
            other => panic!("{x}: {other:?}"),
        }
    }
    for k in [1e200, 1e-160, f64::MAX] {
        match classify_placement(&affine(scaled(-k), zero)) {
            Err(PlacementReason::Improper { det }) => assert!((det + 1.0).abs() < 1e-15, "{k}: {det}"),
            other => panic!("{k}: {other:?}"),
        }
    }
    for k in [1e200, 1e-160, f64::MAX] {
        let t = [1.0, 2.0, 3.0];
        let sim = classify_placement(&affine(RZ90.map(|r| r.map(|x| k * x)), t)).unwrap();
        assert!(!sim.is_rigid());
        // The mean of the squared column norms and its root round, so within a few ulps.
        assert!((sim.scale() / k - 1.0).abs() <= 4.0 * f64::EPSILON, "{k}: {}", sim.scale());
        for (r, w) in sim.rotation().iter().flatten().zip(RZ90.iter().flatten()) {
            assert!((r - w).abs() <= 4.0 * f64::EPSILON, "{k}: {:?}", sim.rotation());
        }
        assert_eq!(sim.translation(), t);
        let s2 = classify_placement(&affine(scaled(k), t)).unwrap();
        assert!((s2.scale() / k - 1.0).abs() <= 4.0 * f64::EPSILON, "{k}: {}", s2.scale());
    }
}

#[test]
fn classify_uniform_tolerance() {
    // Column norms² 1, 1 and 1 + 4e-12 relative to their mean: above 1e-12, non-uniform.
    let s = 1.0 + 2e-12;
    let l = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, s]];
    assert!(matches!(classify_placement(&affine(l, [0.0; 3])), Err(PlacementReason::NonUniformScale { .. })));
    // A uniform scale of 1 + 1e-9: not rigid (L fails the rotation check), a similarity.
    let k = 1.0 + 1e-9;
    let sim = classify_placement(&affine(scaled(k), [0.0; 3])).unwrap();
    assert!(!sim.is_rigid());
    assert!((sim.scale() - k).abs() <= 4.0 * f64::EPSILON);
}

#[test]
fn placement_constructors() {
    let row = [0.0, 0.0, 0.0, 1.0];
    let m = [[0.0, -1.0, 0.0, 0.5], [1.0, 0.0, 0.0, 0.25], [0.0, 0.0, 1.0, 0.125], row];
    let p = Placement::from_matrix4(&m).unwrap();
    assert_eq!(p.linear(), RZ90);
    assert_eq!(p.translation(), [0.5, 0.25, 0.125]);
    // A negative zero in the bottom row counts as zero.
    let mut neg = m;
    neg[3] = [-0.0, 0.0, -0.0, 1.0];
    assert_eq!(Placement::from_matrix4(&neg), Ok(p));
    for bad in [[0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 0.0, 2.0], [0.0, f64::NAN, 0.0, 1.0], [0.0, 0.0, 0.0, f64::INFINITY]] {
        let mut b = m;
        b[3] = bad;
        let e = Placement::from_matrix4(&b).unwrap_err();
        assert_eq!(e, PlacementError::NotAffine);
        assert_eq!(e.code(), "NotAffine");
        assert_eq!(e.to_string(), "placement matrix bottom row is not 0 0 0 1");
    }
    // Scale in the target's own axes first: L = R diag(s).
    let q = Placement::from_parts(&RZ90, [1.0, 2.0, 3.0], [2.0, 3.0, 4.0]);
    assert_eq!(q.linear(), [[0.0, -3.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 4.0]]);
    assert_eq!(q.translation(), [1.0, 2.0, 3.0]);
}

#[test]
fn reason_codes_and_display() {
    for (r, code, text) in [
        (PlacementReason::NotOrthonormal { residual: 0.5 }, "NotOrthonormal", "NotOrthonormal (residual 5e-1)"),
        (PlacementReason::Improper { det: -1.0 }, "Improper", "Improper (det -1)"),
        (
            PlacementReason::NonUniformScale { ratios: [0.5, 0.5, 2.0] },
            "NonUniformScale",
            "NonUniformScale (squared column norms / mean 0.5, 0.5, 2)",
        ),
        (PlacementReason::NonFinite, "NonFinite", "NonFinite"),
        (PlacementReason::ScaleOutOfRange { scale: 0.0 }, "ScaleOutOfRange", "ScaleOutOfRange (scale 0e0)"),
    ] {
        assert_eq!(r.code(), code);
        assert_eq!(r.to_string(), text);
    }
}

// ---------------------------------------------------------------- walk errors and limits

fn rigid_at(x: f64) -> Placement {
    Placement::from_parts(&I3, [x, 0.0, 0.0], [1.0; 3])
}

fn child(name: &str, target: usize) -> Occurrence {
    Occurrence { label: label(name), placement: rigid_at(0.5), target }
}

fn asm(children: Vec<Occurrence>) -> AsmNode {
    AsmNode::Assembly { children }
}

fn body() -> AsmNode {
    AsmNode::Body { body: BODY }
}

/// A chain of `depth` nested assemblies (node 0 the root) whose last one holds a body.
fn chain(depth: usize) -> AssemblyTree {
    let mut nodes: Vec<AsmNode> = (0..depth).map(|i| asm(vec![child(&format!("a{i}"), i + 1)])).collect();
    nodes.push(asm(vec![child("leaf", depth + 1)]));
    nodes.push(body());
    AssemblyTree { nodes, root: 0 }
}

/// `levels` assemblies, each placing the next twice (labels `l`, `r`); the last places a body
/// twice: `2^(levels + 1) - 2` occurrences in all.
fn doubling(levels: usize) -> AssemblyTree {
    let mut nodes: Vec<AsmNode> = (0..levels).map(|i| asm(vec![child("l", i + 1), child("r", i + 1)])).collect();
    nodes.push(body());
    AssemblyTree { nodes, root: 0 }
}

#[test]
fn empty_trees() {
    let e = flatten(&AssemblyTree::default()).unwrap_err();
    assert_eq!(e, FlatError::EmptyTree { reason: EmptyReason::NoNodes });
    assert_eq!(e.code(), "EmptyTree");
    assert_eq!(e.to_string(), "empty assembly tree: no_nodes");
    let e = flatten(&AssemblyTree { nodes: vec![body()], root: 0 }).unwrap_err();
    assert_eq!(e, FlatError::EmptyTree { reason: EmptyReason::RootIsBody });
    assert_eq!(EmptyReason::RootIsBody.code(), "root_is_body");
    // A root whose only sub-assembly is empty: no body occurrence at all.
    let t = AssemblyTree { nodes: vec![asm(vec![child("a", 1)]), asm(vec![])], root: 0 };
    assert_eq!(flatten(&t).unwrap_err(), FlatError::EmptyTree { reason: EmptyReason::NoBodyOccurrence });
    assert_eq!(EmptyReason::NoBodyOccurrence.code(), "no_body_occurrence");
}

#[test]
fn unknown_nodes_and_duplicate_labels() {
    let e = flatten(&AssemblyTree { nodes: vec![body()], root: 3 }).unwrap_err();
    assert_eq!(e, FlatError::UnknownNode { index: 3 });
    assert_eq!(e.code(), "UnknownNode");
    assert_eq!(e.to_string(), "unknown node index 3");
    let t = AssemblyTree { nodes: vec![asm(vec![child("a", 1)]), body(), asm(vec![child("x", 9)])], root: 0 };
    // Node 2 is never reached, but its dangling target still fails.
    assert_eq!(flatten(&t).unwrap_err(), FlatError::UnknownNode { index: 9 });
    let t = AssemblyTree { nodes: vec![asm(vec![child("a", 1), child("b", 1), child("a", 1)]), body()], root: 0 };
    let e = flatten(&t).unwrap_err();
    assert_eq!(e, FlatError::DuplicateLabel { label: label("a") });
    assert_eq!(e.code(), "DuplicateLabel");
    assert_eq!(e.to_string(), "two occurrences of one assembly share label \"a\"");
}

#[test]
fn depth_limit() {
    // A body at depth 64 (63 nested assemblies plus the leaf occurrence) is placed.
    let plan = flatten(&chain(MAX_ASSEMBLY_DEPTH - 1)).unwrap();
    assert_eq!(plan.instances()[0].instance_path().components().len(), MAX_ASSEMBLY_DEPTH);
    // The composition is exact: 64 translations of 0.5 along x.
    assert_eq!(plan.frames()[0].transform().translation(), [32.0, 0.0, 0.0]);
    let e = flatten(&chain(MAX_ASSEMBLY_DEPTH)).unwrap_err();
    assert_eq!(e, FlatError::TooDeep { depth: MAX_ASSEMBLY_DEPTH + 1 });
    assert_eq!(e.code(), "TooDeep");
    assert_eq!(e.to_string(), "occurrence at depth 65, above the limit");
    let lim = FlattenLimits { max_depth: 2, ..FlattenLimits::default() };
    assert_eq!(flatten_with(&chain(1), &lim).unwrap().instances().len(), 1);
    assert_eq!(flatten_with(&chain(2), &lim).unwrap_err(), FlatError::TooDeep { depth: 3 });
    // A cycle is found before the walk, whatever the depth limit.
    let long = AssemblyTree {
        nodes: vec![asm(vec![child("a", 1)]), asm(vec![child("b", 2)]), asm(vec![child("c", 1)])],
        root: 0,
    };
    for e in [flatten_with(&long, &lim).unwrap_err(), flatten(&long).unwrap_err()] {
        assert_eq!(cycle_labels(&e), ["a", "b", "c"]);
    }
}

fn cycle_labels(e: &FlatError) -> Vec<String> {
    match e {
        FlatError::AssemblyCycle { instance_path } => labels_of(instance_path),
        other => panic!("expected AssemblyCycle, got {other:?}"),
    }
}

/// REQ-003: a cycle fails even where nothing places it.
#[test]
fn unreachable_cycles() {
    // The root places a body; node 2 places itself and nothing places node 2.
    let self_loop = AssemblyTree {
        nodes: vec![asm(vec![child("a", 1)]), body(), asm(vec![child("s", 2), child("t", 1)])],
        root: 0,
    };
    assert_eq!(cycle_labels(&flatten(&self_loop).unwrap_err()), ["s"]);
    // Nodes 2 and 3 place each other; nothing places either.
    let two = AssemblyTree {
        nodes: vec![asm(vec![child("a", 1)]), body(), asm(vec![child("p", 3)]), asm(vec![child("q", 2)])],
        root: 0,
    };
    assert_eq!(cycle_labels(&flatten(&two).unwrap_err()), ["p", "q"]);
    // An acyclic unreachable part is only counted.
    let fine = AssemblyTree {
        nodes: vec![asm(vec![child("a", 1)]), body(), asm(vec![child("p", 3)]), asm(vec![child("q", 1)])],
        root: 0,
    };
    assert_eq!(flatten(&fine).unwrap().unreachable_nodes(), 2);
    // An unreachable cycle of 300 assemblies: the error keeps the last 256 labels.
    let mut nodes = vec![asm(vec![child("a", 1)]), body()];
    for i in 0..300 {
        let next = 2 + (i + 1) % 300;
        nodes.push(asm(vec![child(&format!("c{i:03}"), next)]));
    }
    let labels = cycle_labels(&flatten(&AssemblyTree { nodes, root: 0 }).unwrap_err());
    assert_eq!(labels.len(), 256);
    assert_eq!(labels.first().map(String::as_str), Some("c044"));
    assert_eq!(labels.last().map(String::as_str), Some("c299"));
}

/// Several bad nodes: the smallest unknown index and the smallest repeated label are reported,
/// whatever the order of the nodes.
#[test]
fn pre_walk_errors_do_not_depend_on_order() {
    let bad_a = asm(vec![child("x", 9)]);
    let bad_b = asm(vec![child("y", 7)]);
    let nodes = vec![asm(vec![child("r", 1)]), body(), bad_a.clone(), bad_b.clone()];
    let swapped = vec![asm(vec![child("r", 1)]), body(), bad_b, bad_a];
    for n in [nodes, swapped] {
        assert_eq!(flatten(&AssemblyTree { nodes: n, root: 0 }).unwrap_err(), FlatError::UnknownNode { index: 7 });
    }
    let dup_m = asm(vec![child("m", 1), child("m", 1)]);
    let dup_k = asm(vec![child("k", 1), child("k", 1)]);
    let nodes = vec![asm(vec![child("r", 1)]), body(), dup_m.clone(), dup_k.clone()];
    let swapped = vec![asm(vec![child("r", 1)]), body(), dup_k, dup_m];
    for n in [nodes, swapped] {
        assert_eq!(
            flatten(&AssemblyTree { nodes: n, root: 0 }).unwrap_err(),
            FlatError::DuplicateLabel { label: label("k") }
        );
    }
    // An unknown target is reported before a repeated label, in either order.
    let nodes =
        vec![asm(vec![child("r", 1)]), body(), asm(vec![child("k", 1), child("k", 1)]), asm(vec![child("z", 5)])];
    assert_eq!(flatten(&AssemblyTree { nodes, root: 0 }).unwrap_err(), FlatError::UnknownNode { index: 5 });
}

#[test]
fn occurrence_limit_bounds_shared_sub_assemblies() {
    // 9 levels: 2^10 - 2 = 1022 occurrences and 512 instances, every occurrence counted.
    let plan = flatten(&doubling(9)).unwrap();
    assert_eq!(plan.occurrences(), 1022);
    assert_eq!(plan.instances().len(), 512);
    // 16 levels would visit 2^17 - 2 = 131070 occurrences: stopped at the limit.
    let e = flatten(&doubling(16)).unwrap_err();
    assert_eq!(e, FlatError::TooManyOccurrences { limit: MAX_OCCURRENCES });
    assert_eq!(e.code(), "TooManyOccurrences");
    assert_eq!(e.to_string(), "more than 100000 occurrences");
    let lim = FlattenLimits { max_occurrences: 6, ..FlattenLimits::default() };
    assert_eq!(flatten_with(&doubling(2), &lim).unwrap().occurrences(), 6);
    assert_eq!(flatten_with(&doubling(3), &lim).unwrap_err(), FlatError::TooManyOccurrences { limit: 6 });
}

#[test]
fn plan_byte_budget() {
    let tree = doubling(2); // four instances with two one-byte components each
    let each = INSTANCE_COST + 2 * (COMPONENT_COST + 1);
    let plan = flatten(&tree).unwrap();
    assert_eq!(plan.plan_bytes(), 4 * each);
    let lim = FlattenLimits { max_plan_bytes: 4 * each, ..FlattenLimits::default() };
    assert_eq!(flatten_with(&tree, &lim).unwrap().instances().len(), 4);
    let lim = FlattenLimits { max_plan_bytes: 4 * each - 1, ..FlattenLimits::default() };
    let e = flatten_with(&tree, &lim).unwrap_err();
    assert_eq!(e, FlatError::TooLarge { limit: 4 * each - 1 });
    assert_eq!(e.code(), "TooLarge");
    assert_eq!(e.to_string(), format!("plan larger than {} bytes", 4 * each - 1));
    // A rejected occurrence is charged too.
    let mirror = Placement::from_parts(&I3, [0.0; 3], [1.0, 1.0, -1.0]);
    let t = AssemblyTree {
        nodes: vec![asm(vec![Occurrence { label: label("m"), placement: mirror, target: 1 }]), body()],
        root: 0,
    };
    assert_eq!(flatten(&t).unwrap().plan_bytes(), REJECTED_COST + COMPONENT_COST + 1);
    let lim = FlattenLimits { max_plan_bytes: REJECTED_COST, ..FlattenLimits::default() };
    assert_eq!(flatten_with(&t, &lim).unwrap_err(), FlatError::TooLarge { limit: REJECTED_COST });
}

#[test]
fn limits_cannot_be_raised() {
    let d = FlattenLimits::default();
    for lim in [
        FlattenLimits { max_depth: d.max_depth + 1, ..d },
        FlattenLimits { max_occurrences: d.max_occurrences + 1, ..d },
        FlattenLimits { max_plan_bytes: d.max_plan_bytes + 1, ..d },
    ] {
        let e = flatten_with(&chain(1), &lim).unwrap_err();
        assert_eq!(e, FlatError::BadLimits);
        assert_eq!(e.code(), "BadLimits");
        assert_eq!(e.to_string(), "a flatten limit is above its default");
    }
    assert_eq!(flatten_with(&chain(1), &d), flatten(&chain(1)));
}

#[test]
fn rejected_occurrences_still_walk_and_count() {
    // A NaN sub-assembly placement: every body below it is rejected as NonFinite, the rest placed.
    let bad = Placement::from_parts(&I3, [f64::NAN, 0.0, 0.0], [1.0; 3]);
    let t = AssemblyTree {
        nodes: vec![
            asm(vec![Occurrence { label: label("bad"), placement: bad, target: 1 }, child("ok", 2)]),
            asm(vec![child("x", 2), child("y", 2)]),
            body(),
            body(),
        ],
        root: 0,
    };
    let plan = flatten(&t).unwrap();
    let reasons: Vec<&str> = plan.rejected().iter().map(|r| r.reason().code()).collect();
    assert_eq!(reasons, ["NonFinite", "NonFinite"]);
    assert_eq!(plan.instances().len(), 1);
    assert_eq!(plan.occurrences(), 4);
    assert_eq!(plan.unreachable_nodes(), 1);
}

#[test]
fn cost_constants_cover_their_structs() {
    use std::hint::black_box;
    assert!(black_box(INSTANCE_COST) >= size_of::<Instance>() + size_of::<FrameSpec>());
    assert!(black_box(REJECTED_COST) >= size_of::<Rejected>());
    assert!(black_box(COMPONENT_COST) >= size_of::<TopologyId>());
}
