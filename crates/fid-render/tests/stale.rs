//! Acceptance criteria AC-1 .. AC-4 of spec leaf VIZ.RENDER.SCENE.STALE, plus its error paths.
//! Expected graphs and batches come from `fixtures/viz/scene-doc-small` (written by the
//! independent Python scripts `make_fixture.py` and `make_stale.py`, which implement the
//! projectors, the line layout and the stale rules separately) or are hand-labelled from the
//! spec's rules; none is produced by running this crate. No GPU is used.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_frame::FrameId;
use fid_geo_types::Aabb;
use fid_kdec::Outcome as KernelOutcome;
use fid_render::scene::idtab::{EntityId, RenderId, ViewOp};
use fid_render::scene::proj::{
    ChangeBatch, DisplayStatus, Document, ElementKind, ElementView, KernelStatus, NodeDraw, NodeKind, NodeSink,
    ProjError, Projector, ProjectorRegistry, SceneError, SceneGraph, StatusCode, StyleToken, MAX_ELEMENTS,
};
use fid_render::scene::stale::{marked_status, next_status, Evidence, StatusStyles, StyleError, StyleResolver};
use fid_types::Digest;
use std::path::PathBuf;

const LABEL_DZ: f64 = 0.005;

fn fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/scene-doc-small").join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn uuid(text: &str) -> EntityId {
    EntityId::parse(text).unwrap_or_else(|_| panic!("bad uuid {text}"))
}

fn rid(n: u32) -> RenderId {
    RenderId::new(n).unwrap()
}

fn style(s: &str) -> StyleToken {
    StyleToken::new(s).unwrap()
}

fn parse_doc(text: &str) -> Vec<ElementView> {
    text.lines()
        .map(|line| {
            let f: Vec<&str> = line.split(' ').collect();
            assert_eq!(f.len(), 14, "bad line {line}");
            let n: Vec<f64> = f[5..].iter().map(|x| x.parse().unwrap()).collect();
            ElementView {
                entity: uuid(f[0]),
                kind: ElementKind::new(f[1]).unwrap(),
                frame: FrameId::parse(f[2]).unwrap(),
                status: DisplayStatus::parse(f[3]).unwrap(),
                data_digest: Digest::parse(f[4]).unwrap(),
                origin_m: [n[0], n[1], n[2]],
                bounds_m: Aabb::new([n[3], n[4], n[5]], [n[6], n[7], n[8]]).unwrap(),
            }
        })
        .collect()
}

fn doc(name: &str) -> Document {
    Document::new(parse_doc(&fixture(name))).unwrap()
}

fn entities(name: &str) -> Vec<EntityId> {
    fixture(name).lines().map(uuid).collect()
}

fn parse_batch(text: &str) -> ChangeBatch {
    let mut b = ChangeBatch::default();
    for line in text.lines() {
        let mut f = line.split(' ');
        let name = f.next().unwrap();
        let ids: Vec<RenderId> = f.map(|x| rid(x.parse().unwrap())).collect();
        match name {
            "added" => b.added = ids,
            "updated" => b.updated = ids,
            "retired" => b.retired = ids,
            _ => panic!("bad batch line {line}"),
        }
    }
    b
}

/// Render IDs 5..=40: the 12 characteristics' primary, label and leader nodes (hand-labelled:
/// the 4 geometry elements come first in tree order, one node each).
fn char_rids() -> Vec<RenderId> {
    (5..=40).map(rid).collect()
}

struct Geom(&'static str);

impl Projector for Geom {
    fn kind(&self) -> ElementKind {
        ElementKind::new(self.0).unwrap()
    }
    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        out.primary(NodeDraw {
            origin_m: el.origin_m,
            bounds_m: el.bounds_m,
            style: style(&format!("geom.{}", self.0)),
        })
    }
}

struct Characteristic;

impl Projector for Characteristic {
    fn kind(&self) -> ElementKind {
        ElementKind::new("characteristic").unwrap()
    }
    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        let o = el.origin_m;
        let p = [o[0], o[1], o[2] + LABEL_DZ];
        out.primary(NodeDraw { origin_m: o, bounds_m: el.bounds_m, style: style("char") })?;
        out.derived(
            ViewOp::Label,
            NodeDraw { origin_m: p, bounds_m: Aabb::new(p, p).unwrap(), style: style("char.label") },
        )?;
        let lo = [0, 1, 2].map(|k| if p[k] < o[k] { p[k] } else { o[k] });
        let hi = [0, 1, 2].map(|k| if p[k] > o[k] { p[k] } else { o[k] });
        out.derived(
            ViewOp::Leader,
            NodeDraw { origin_m: o, bounds_m: Aabb::new(lo, hi).unwrap(), style: style("char.leader") },
        )
    }
}

fn registry() -> ProjectorRegistry {
    let mut r = ProjectorRegistry::new();
    for k in ["part", "mesh", "point_set"] {
        r.register(Box::new(Geom(k))).unwrap();
    }
    r.register(Box::new(Characteristic)).unwrap();
    r
}

fn full() -> SceneGraph {
    let (g, out) = SceneGraph::project(&registry(), &doc("doc.txt")).unwrap();
    assert!(out.diagnostics.is_empty());
    assert_eq!(g.stale_count(), 0);
    g
}

/// The full graph with the alignment change marked (AC-1).
fn marked() -> SceneGraph {
    let mut g = full();
    g.mark_outdated(&entities("stale-outdated.txt")).unwrap();
    g
}

#[test]
fn ac1_alignment_change_marks_all_characteristics_and_labels_stale() {
    let mut g = full();
    let outdated = entities("stale-outdated.txt");
    let out = g.mark_outdated(&outdated).unwrap();
    assert_eq!(out.batch, parse_batch(&fixture("stale-expect-mark-batch.txt")));
    assert_eq!(out.batch.updated, char_rids());
    assert_eq!(out.stale_count, 36);
    assert_eq!(g.stale_count(), 36);
    assert_eq!(g.serialise().unwrap(), fixture("stale-expect-marked.txt"));
    assert_eq!(g.digest().unwrap().as_str(), fixture("stale-expect-marked.digest").trim_end());
    // All 12 characteristic nodes and their labels (and leaders) are stale; geometry is not.
    let d = doc("doc.txt");
    let mut labels = 0;
    for n in g.nodes() {
        let el = d.get(n.identity.entity()).unwrap();
        let is_char = el.kind.as_str() == "characteristic";
        assert_eq!(n.status.is_stale(), is_char, "node {}", n.id);
        if is_char {
            assert_eq!(
                n.status,
                DisplayStatus::Stale { since_digest: n.data_digest, evidence: Evidence::of(&el.status) }
            );
        } else {
            assert_eq!(n.status, el.status);
        }
        labels += usize::from(n.kind == NodeKind::Derived(ViewOp::Label) && n.status.is_stale());
    }
    assert_eq!(labels, 12);
    // Every mark is kept, including the alignment, which has no node.
    assert!(outdated.iter().all(|e| g.is_outdated(*e)));
    assert_eq!(g.outdated().count(), 13);
    // Marking again changes nothing (since digests are kept).
    let again = g.mark_outdated(&outdated).unwrap();
    assert!(again.batch.is_empty());
    assert_eq!(again.stale_count, 36);
    assert_eq!(g.serialise().unwrap(), fixture("stale-expect-marked.txt"));
}

#[test]
fn ac2_recompute_with_new_digests_restores_kernel_statuses() {
    let mut g = marked();
    let re = doc("stale-doc-recomputed.txt");
    let out = g.recomputed(&registry(), &re, &entities("stale-dirty.txt"), &entities("stale-outdated.txt")).unwrap();
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.batch, parse_batch(&fixture("stale-expect-recompute-batch.txt")));
    assert_eq!(out.stale_count, 0);
    assert_eq!(g.stale_count(), 0);
    assert_eq!(g.outdated().count(), 0);
    assert_eq!(g.serialise().unwrap(), fixture("stale-expect-recomputed.txt"));
    assert_eq!(g.digest().unwrap().as_str(), fixture("stale-expect-recomputed.digest").trim_end());
    // Kernel-supplied statuses, copied from the recomputed document.
    for n in g.nodes() {
        assert_eq!(n.status, re.get(n.identity.entity()).unwrap().status);
    }
}

#[test]
fn new_digest_while_still_outdated_stays_stale() {
    // Marks not cleared: the nodes take the delivered data but stay stale since the old digest.
    let mut g = marked();
    let re = doc("stale-doc-recomputed.txt");
    let out = g.recomputed(&registry(), &re, &entities("stale-dirty.txt"), &[]).unwrap();
    assert_eq!(out.batch.updated, char_rids());
    assert_eq!(out.stale_count, 36);
    assert_eq!(g.serialise().unwrap(), fixture("stale-expect-held.txt"));
    // Recompute then clears the marks; the cleared elements are re-delivered even with an
    // empty dirty set, so they leave Stale in that same batch.
    let out = g.recomputed(&registry(), &re, &[], &entities("stale-outdated.txt")).unwrap();
    assert_eq!(out.batch.updated, char_rids());
    assert_eq!(out.stale_count, 0);
    assert_eq!(g.stale_count(), 0);
    assert_eq!(g.serialise().unwrap(), fixture("stale-expect-recomputed.txt"));
}

/// Test styles standing in for VIZ.OVERLAY.STATUS, with switches for broken variants.
#[derive(Debug, Default)]
struct Styles {
    current_as_stale: Option<&'static str>,
    stale_as: Option<&'static str>,
    claimed_as_measured: bool,
    stale_ignores_evidence: bool,
}

impl StatusStyles for Styles {
    fn kernel(&self, k: &KernelStatus) -> StyleToken {
        let base = match k.outcome {
            KernelOutcome::Conforms => "status.conforms",
            KernelOutcome::Nonconforms => "status.nonconforms",
            KernelOutcome::Indeterminate => "status.indeterminate",
            KernelOutcome::NotDecidable(_) => "status.not_decidable",
        };
        if let (Some(s), false) =
            (self.current_as_stale, matches!(k.outcome, KernelOutcome::Conforms | KernelOutcome::Nonconforms))
        {
            if s != "not_evaluated" && base.ends_with(s) {
                return style("status.stale");
            }
        }
        if Evidence::of_kernel(k).any() && !self.claimed_as_measured {
            style(&format!("{base}.claimed"))
        } else {
            style(base)
        }
    }
    fn stale(&self, e: Evidence) -> StyleToken {
        match self.stale_as {
            Some(s) => style(s),
            None if e.any() && !self.stale_ignores_evidence => style("status.stale.claimed"),
            None => style("status.stale"),
        }
    }
    fn not_evaluated(&self) -> StyleToken {
        if self.current_as_stale == Some("not_evaluated") {
            return style("status.stale");
        }
        style("status.not_evaluated")
    }
    fn error(&self, _code: &StatusCode) -> StyleToken {
        style("error")
    }
}

#[test]
fn ac3_stale_conforming_node_gets_the_stale_style() {
    let g = marked();
    let r = StyleResolver::new(Styles::default()).unwrap();
    // Node 5 is c01 (NONCONFORMS); c05 (CONFORMS, hand-labelled from doc.txt) is 17..19.
    let d = doc("doc.txt");
    let c05 = uuid("00000000-0000-4000-8000-00000000000f");
    assert_eq!(d.get(c05).unwrap().status, DisplayStatus::parse("kernel:CONFORMS:---").unwrap());
    for id in [17, 18, 19] {
        let n = g.get(rid(id)).unwrap();
        assert!(n.status.is_stale());
        assert_eq!(r.resolve_node(n), style("status.stale"));
    }
    // No stale node of the graph resolves to a conforming or nonconforming style.
    for n in g.nodes().filter(|n| n.status.is_stale()) {
        let t = r.resolve_node(n);
        assert!(t.as_str().starts_with("status.stale"), "node {}: {t}", n.id);
    }
    // The claimed c03 (CONFORMS, claimed) keeps a not-measured stale style (D-045).
    let c03 = uuid("00000000-0000-4000-8000-00000000000d");
    assert_eq!(d.get(c03).unwrap().status, DisplayStatus::parse("kernel:CONFORMS:c--").unwrap());
    let n = g.get(g.render_ids(c03)[0]).unwrap();
    assert_eq!(r.resolve_node(n), style("status.stale.claimed"));
    // Unmarked nodes resolve by their kernel status.
    assert_eq!(r.resolve(&DisplayStatus::parse("kernel:CONFORMS:---").unwrap()), style("status.conforms"));
    assert_eq!(r.resolve(&DisplayStatus::parse("kernel:CONFORMS:c--").unwrap()), style("status.conforms.claimed"));
    assert_eq!(r.resolve(&DisplayStatus::NotEvaluated), style("status.not_evaluated"));
}

#[test]
fn ac3_error_path_resolver_refuses_stale_styled_as_decided() {
    for (s, outcome) in
        [("status.conforms", KernelOutcome::Conforms), ("status.nonconforms", KernelOutcome::Nonconforms)]
    {
        let bad = Styles { stale_as: Some(s), ..Styles::default() };
        assert_eq!(
            StyleResolver::new(bad).unwrap_err(),
            StyleError::StaleLooksDecided { evidence: Evidence::MEASURED, outcome }
        );
    }
    // The claimed conforming style is a conforming style too.
    let bad = Styles { stale_as: Some("status.conforms.claimed"), ..Styles::default() };
    assert_eq!(StyleResolver::new(bad).unwrap_err().code(), "StaleLooksDecided");
}

#[test]
fn resolver_refuses_claimed_values_that_look_measured() {
    let bad = Styles { claimed_as_measured: true, ..Styles::default() };
    let err = StyleResolver::new(bad).unwrap_err();
    assert_eq!(err.code(), "ClaimedLooksMeasured");
    let bad = Styles { stale_ignores_evidence: true, ..Styles::default() };
    assert_eq!(StyleResolver::new(bad).unwrap_err().code(), "StaleLooksMeasured");
}

#[test]
fn ac4_same_digest_with_mark_cleared_leaves_stale() {
    let mut g = marked();
    let d = doc("doc.txt");
    let dirty = entities("stale-dirty.txt");
    // Same digest, mark still set: delivered, but stays stale, and nothing changes.
    let out = g.recomputed(&registry(), &d, &dirty, &[]).unwrap();
    assert!(out.batch.is_empty());
    assert_eq!(out.stale_count, 36);
    // Same digest, mark cleared: leaves Stale, back to the full projection.
    let out = g.recomputed(&registry(), &d, &dirty, &entities("stale-outdated.txt")).unwrap();
    assert_eq!(out.batch.updated, char_rids());
    assert!(out.batch.added.is_empty() && out.batch.retired.is_empty());
    assert_eq!(out.stale_count, 0);
    assert_eq!(g.serialise().unwrap(), fixture("expect-full.txt"));
    assert_eq!(g.digest().unwrap().as_str(), fixture("expect-full.digest").trim_end());
}

#[test]
fn failed_recompute_keeps_the_marks() {
    let mut g = marked();
    let before = g.clone();
    let too_many = vec![uuid("00000000-0000-4000-8000-0000000000aa"); MAX_ELEMENTS + 1];
    let err = g.recomputed(&registry(), &doc("doc.txt"), &too_many, &entities("stale-outdated.txt"));
    assert_eq!(err, Err(SceneError::TooManyElements));
    assert_eq!(g, before);
    assert_eq!(g.mark_outdated(&too_many), Err(SceneError::TooManyElements));
    assert_eq!(g.clear_outdated(&too_many), Err(SceneError::TooManyElements));
    assert_eq!(g, before);
}

#[test]
fn a_document_may_not_supply_stale() {
    let mut els = parse_doc(&fixture("doc.txt"));
    let e = els[4].entity;
    els[4].status = DisplayStatus::Stale { since_digest: els[4].data_digest, evidence: Evidence::MEASURED };
    assert_eq!(Document::new(els), Err(SceneError::StaleInDocument(e)));
}

#[test]
fn stale_status_text_round_trips_and_is_strict() {
    let digest = "sha256:5adc8ad4583f09c2662e954928577442a45c90f2292d626f7ae353b9802a6acb";
    for (flags, e) in [
        ("---", Evidence::MEASURED),
        ("c--", Evidence { claimed: true, ..Evidence::MEASURED }),
        ("-du", Evidence { declared_input: true, uncharacterized_input: true, ..Evidence::MEASURED }),
    ] {
        let text = format!("stale:{flags}:{digest}");
        let s = DisplayStatus::parse(&text).unwrap();
        assert_eq!(s, DisplayStatus::Stale { since_digest: Digest::parse(digest).unwrap(), evidence: e });
        assert_eq!(s.to_string(), text);
    }
    for bad in [
        "stale:",
        "stale:---",
        "stale:---:",
        "stale:--:",
        "stale:cdu-:sha256:00",
        "stale:dcu:sha256:5adc8ad4583f09c2662e954928577442a45c90f2292d626f7ae353b9802a6acb",
        "stale:---:sha256:5ADC8AD4583F09C2662E954928577442A45C90F2292D626F7AE353B9802A6ACB",
        "Stale:---:sha256:5adc8ad4583f09c2662e954928577442a45c90f2292d626f7ae353b9802a6acb",
    ] {
        assert_eq!(DisplayStatus::parse(bad), Err(SceneError::BadStatus), "{bad}");
    }
}

#[test]
fn next_status_table() {
    // Pure function, hand-labelled from the table in its docs.
    let g = full();
    let fresh = g.get(rid(17)).unwrap().clone(); // c05, CONFORMS, not stale
    let stale = {
        let mut n = fresh.clone();
        n.status = marked_status(&fresh);
        n
    };
    let since = fresh.data_digest;
    let other = Digest::from_bytes([7; 32]);
    let delivered = DisplayStatus::parse("kernel:NONCONFORMS:--u").unwrap();
    let ev = Evidence { uncharacterized_input: true, ..Evidence::MEASURED };
    // Not marked: the delivered status, whatever the digest or current node.
    for cur in [None, Some(&fresh), Some(&stale)] {
        for dig in [since, other] {
            assert_eq!(next_status(&delivered, dig, cur, false), delivered);
        }
    }
    // Marked: stale since the recorded digest, the current digest, or the delivered one.
    let want = |d: Digest| DisplayStatus::Stale { since_digest: d, evidence: ev };
    assert_eq!(next_status(&delivered, other, Some(&stale), true), want(since));
    assert_eq!(next_status(&delivered, other, Some(&fresh), true), want(since));
    assert_eq!(next_status(&delivered, other, None, true), want(other));
    // marked_status keeps an existing stale status and the evidence facts.
    assert_eq!(marked_status(&stale), stale.status);
    assert_eq!(stale.status, DisplayStatus::Stale { since_digest: since, evidence: Evidence::MEASURED });
    let mut err = fresh.clone();
    err.status = DisplayStatus::Error(StatusCode::new("eval_failed").unwrap());
    assert_eq!(marked_status(&err), DisplayStatus::Stale { since_digest: since, evidence: Evidence::MEASURED });
}

#[test]
fn node_added_for_an_outdated_element_starts_stale() {
    // ps2 (entity 4) is marked outdated, then its projector starts emitting a label.
    struct Labelled;
    impl Projector for Labelled {
        fn kind(&self) -> ElementKind {
            ElementKind::new("point_set").unwrap()
        }
        fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            let draw = NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: style("geom.point_set") };
            out.primary(draw.clone())?;
            out.derived(ViewOp::Label, draw)
        }
    }
    let mut r = ProjectorRegistry::new();
    for k in ["part", "mesh"] {
        r.register(Box::new(Geom(k))).unwrap();
    }
    r.register(Box::new(Labelled)).unwrap();
    r.register(Box::new(Characteristic)).unwrap();
    let mut g = full();
    let ps2 = uuid("00000000-0000-4000-8000-000000000004");
    let out = g.mark_outdated(&[ps2]).unwrap();
    assert_eq!(out.batch.updated, vec![rid(4)]);
    let out = g.reproject(&r, &doc("doc.txt"), &[ps2]).unwrap();
    assert_eq!(out.batch.added, vec![rid(41)]);
    assert!(out.batch.updated.is_empty());
    assert!(g.get(rid(41)).unwrap().status.is_stale());
    assert_eq!(g.stale_count(), 2);
}

#[test]
fn same_digest_cleared_but_not_dirty_leaves_stale() {
    // Review of #384: CORE clears the marks after a recompute that changed no digest and so
    // publishes an empty dirty set; every cleared element is still re-delivered.
    let mut g = marked();
    let out = g.recomputed(&registry(), &doc("doc.txt"), &[], &entities("stale-outdated.txt")).unwrap();
    assert_eq!(out.batch.updated, char_rids());
    assert_eq!(out.stale_count, 0);
    assert_eq!(g.outdated().count(), 0);
    assert_eq!(g.serialise().unwrap(), fixture("expect-full.txt"));
}

#[test]
fn resolver_refuses_stale_styled_as_any_current_result() {
    for (which, status) in [
        ("indeterminate", "kernel:INDETERMINATE"),
        ("not_decidable", "kernel:NOT_DECIDABLE("),
        ("not_evaluated", "not_evaluated"),
    ] {
        let bad = Styles { current_as_stale: Some(which), ..Styles::default() };
        match StyleResolver::new(bad).unwrap_err() {
            StyleError::StaleLooksCurrent { status: got, .. } => assert!(got.starts_with(status), "{which}: {got}"),
            other => panic!("{which}: {other:?}"),
        }
    }
}

/// Records the status each call of the characteristic projector sees.
struct Spy(std::sync::Mutex<Vec<DisplayStatus>>);

impl Projector for Spy {
    fn kind(&self) -> ElementKind {
        ElementKind::new("characteristic").unwrap()
    }
    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        self.0.lock().unwrap().push(out.element().status.clone());
        assert_eq!(out.element().status, el.status);
        Characteristic.project(el, out)
    }
}

#[test]
fn projectors_of_marked_elements_see_a_stale_view() {
    let spy = std::sync::Arc::new(Spy(std::sync::Mutex::new(Vec::new())));
    struct Shared(std::sync::Arc<Spy>);
    impl Projector for Shared {
        fn kind(&self) -> ElementKind {
            self.0.kind()
        }
        fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            self.0.project(el, out)
        }
    }
    let mut r = ProjectorRegistry::new();
    for k in ["part", "mesh", "point_set"] {
        r.register(Box::new(Geom(k))).unwrap();
    }
    r.register(Box::new(Shared(spy.clone()))).unwrap();
    let mut g = marked();
    let before = g.serialise().unwrap();
    let out = g.reproject(&r, &doc("doc.txt"), &entities("stale-dirty.txt")).unwrap();
    // Nothing changed: the nodes still carry the kernel status underneath and stay stale.
    assert!(out.batch.is_empty());
    assert_eq!(g.serialise().unwrap(), before);
    let seen = spy.0.lock().unwrap().clone();
    assert_eq!(seen.len(), 12);
    assert!(seen.iter().all(DisplayStatus::is_stale));
    // c03 (claimed) keeps its evidence in the view.
    assert_eq!(Evidence::of(&seen[2]), Evidence { claimed: true, ..Evidence::MEASURED });
}

#[test]
fn deleted_then_undone_element_comes_back_stale() {
    // Review of #384: c12 is outdated, the user deletes it, then undoes the delete. CORE
    // restores it still outdated and publishes no new ElementsMarked. Its mark must survive
    // the delete, so the restored nodes come back Stale, never CONFORMS or NONCONFORMS.
    let mut g = marked();
    let c12 = uuid("00000000-0000-4000-8000-000000000016");
    let mut els = parse_doc(&fixture("doc.txt"));
    els.retain(|e| e.entity != c12);
    let deleted = Document::new(els).unwrap();
    let out = g.reproject(&registry(), &deleted, &[c12]).unwrap();
    assert_eq!(out.batch.retired, vec![rid(38), rid(39), rid(40)]);
    assert_eq!(g.stale_count(), 33);
    assert!(g.is_outdated(c12));
    // Undo: the element is back in the document; only the dirty set names it.
    let out = g.reproject(&registry(), &doc("doc.txt"), &[c12]).unwrap();
    assert_eq!(out.batch.added, vec![rid(41), rid(42), rid(43)]);
    // c12's kernel status is INDETERMINATE with the uncharacterized-input flag (doc.txt).
    let ev = Evidence { uncharacterized_input: true, ..Evidence::MEASURED };
    for id in [41, 42, 43] {
        let n = g.get(rid(id)).unwrap();
        assert_eq!(n.status, DisplayStatus::Stale { since_digest: n.data_digest, evidence: ev });
    }
    assert_eq!(g.stale_count(), 36);
    // An outdated element the host leaves out of the scene keeps its mark too.
    let alignment = uuid("00000000-0000-4000-8000-0000000000a1");
    g.reproject(&registry(), &doc("doc.txt"), &[alignment]).unwrap();
    assert!(g.is_outdated(alignment));
}

fn slow_stale_count(g: &SceneGraph) -> usize {
    g.nodes().filter(|n| n.status.is_stale()).count()
}

#[test]
fn pre_marked_empty_graph_project_into_starts_nodes_stale() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(EntityId, DisplayStatus)>::new()));
    struct RecordStatus(std::sync::Arc<std::sync::Mutex<Vec<(EntityId, DisplayStatus)>>>);
    impl Projector for RecordStatus {
        fn kind(&self) -> ElementKind {
            ElementKind::new("characteristic").unwrap()
        }
        fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            self.0.lock().unwrap().push((el.entity, out.element().status.clone()));
            Characteristic.project(el, out)
        }
    }

    let mut r = ProjectorRegistry::new();
    for k in ["part", "mesh", "point_set"] {
        r.register(Box::new(Geom(k))).unwrap();
    }
    r.register(Box::new(RecordStatus(seen.clone()))).unwrap();

    let els = parse_doc(&fixture("doc.txt"));
    let e1 = els[4].entity; // characteristic
    let e2 = els[5].entity; // characteristic
    let e3 = els[6].entity; // characteristic (NOT marked)
    let d = Document::new(vec![els[4].clone(), els[5].clone(), els[6].clone()]).unwrap();

    let mut g = SceneGraph::new();
    let mark = g.mark_outdated(&[e1, e2]).unwrap();
    assert_eq!(mark.stale_count, 0);
    assert_eq!(g.stale_count(), 0);
    assert!(g.is_empty());

    let out = g.project_into(&r, &d).unwrap();
    assert!(out.diagnostics.is_empty());
    assert_eq!(g.len(), 9);
    assert_eq!(g.stale_count(), 6);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    for &id in g.render_ids(e1).iter().chain(g.render_ids(e2)) {
        assert!(g.get(id).unwrap().status.is_stale(), "node {id} should start stale");
    }
    for &id in g.render_ids(e3) {
        assert!(!g.get(id).unwrap().status.is_stale(), "node {id} should not be stale");
    }
    let observed = seen.lock().unwrap();
    assert_eq!(observed.len(), 3);
    assert!(observed[0].1.is_stale());
    assert!(observed[1].1.is_stale());
    assert!(!observed[2].1.is_stale());
    assert_eq!(g.digest().unwrap(), fid_kci::kci::sha256_digest(g.serialise().unwrap().as_bytes()));
}

#[test]
fn stale_count_transitions_add_update_retire_error_and_missing_projector() {
    struct ExtraDerived;
    impl Projector for ExtraDerived {
        fn kind(&self) -> ElementKind {
            ElementKind::new("characteristic").unwrap()
        }
        fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            Characteristic.project(el, out)?;
            out.derived(
                ViewOp::Whisker,
                NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: style("char.whisker") },
            )
        }
    }
    struct FailingChar;
    impl Projector for FailingChar {
        fn kind(&self) -> ElementKind {
            ElementKind::new("characteristic").unwrap()
        }
        fn project(&self, _el: &ElementView, _out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            Err(ProjError::Failed { reason: "boom" })
        }
    }

    let d = doc("doc.txt");
    let c03 = uuid("00000000-0000-4000-8000-00000000000d"); // CONFORMS:c--
    let unknown = uuid("00000000-0000-4000-8000-000000009999");
    let mut g = full();
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    // (1) mark_outdated fresh: 0 -> 3.
    let m1 = g.mark_outdated(&[c03]).unwrap();
    assert_eq!(m1.stale_count, 3);
    assert_eq!(g.stale_count(), 3);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
    let orig_status = g.get(g.render_ids(c03)[0]).unwrap().status.clone();

    // (2) idempotent repeat mark_outdated: updated == [], 3 -> 3, since_digest unchanged.
    let m2 = g.mark_outdated(&[c03]).unwrap();
    assert!(m2.batch.is_empty());
    assert_eq!(m2.stale_count, 3);
    assert_eq!(g.get(g.render_ids(c03)[0]).unwrap().status, orig_status);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    // (3) mark_outdated unknown entity: 3 -> 3.
    let m3 = g.mark_outdated(&[unknown]).unwrap();
    assert!(m3.batch.is_empty());
    assert_eq!(m3.stale_count, 3);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    // (4) reproject adding derived node on outdated entity: 3 -> 4.
    let mut r_extra = ProjectorRegistry::new();
    for k in ["part", "mesh", "point_set"] {
        r_extra.register(Box::new(Geom(k))).unwrap();
    }
    r_extra.register(Box::new(ExtraDerived)).unwrap();
    g.reproject(&r_extra, &d, &[c03]).unwrap();
    assert_eq!(g.stale_count(), 4);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    // (5) reproject retiring derived node on outdated entity: 4 -> 3.
    g.reproject(&registry(), &d, &[c03]).unwrap();
    assert_eq!(g.stale_count(), 3);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    // (6) failing projector on outdated entity: retires derived, primary error node stays Stale w/ evidence: 3 -> 1.
    let mut r_fail = ProjectorRegistry::new();
    for k in ["part", "mesh", "point_set"] {
        r_fail.register(Box::new(Geom(k))).unwrap();
    }
    r_fail.register(Box::new(FailingChar)).unwrap();
    g.reproject(&r_fail, &d, &[c03]).unwrap();
    assert_eq!(g.stale_count(), 1);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
    let err_node = g.get(g.render_ids(c03)[0]).unwrap();
    assert!(err_node.proj_error.is_some());
    assert!(err_node.status.is_stale());
    assert_eq!(Evidence::of(&err_node.status), Evidence { claimed: true, ..Evidence::MEASURED });

    // (7) missing projector on outdated entity: 1 -> 0, mark preserved.
    let mut r_missing = ProjectorRegistry::new();
    for k in ["part", "mesh", "point_set"] {
        r_missing.register(Box::new(Geom(k))).unwrap();
    }
    g.reproject(&r_missing, &d, &[c03]).unwrap();
    assert_eq!(g.stale_count(), 0);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
    assert!(g.is_outdated(c03));

    // (8) projector restored on outdated entity: 0 -> 3, starts Stale.
    g.reproject(&registry(), &d, &[c03]).unwrap();
    assert_eq!(g.stale_count(), 3);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
}

#[test]
fn clear_outdated_partial_reproject_and_re_mark_idempotency() {
    let d = doc("doc.txt");
    let a = uuid("00000000-0000-4000-8000-00000000000b"); // c01
    let b = uuid("00000000-0000-4000-8000-00000000000c"); // c02
    let unknown = uuid("00000000-0000-4000-8000-00000000eeee");

    let mut g = full();
    assert_eq!(g.mark_outdated(&[a, b]).unwrap().stale_count, 6);
    let b_orig_status = g.get(g.render_ids(b)[0]).unwrap().status.clone();

    // clear_outdated does NOT change node status or stale_count until reproject!
    g.clear_outdated(&[a, b, unknown]).unwrap();
    assert_eq!(g.stale_count(), 6);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    // Reproject only A: A leaves Stale, B stays Stale with mark cleared.
    g.reproject(&registry(), &d, &[a]).unwrap();
    assert_eq!(g.stale_count(), 3);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
    assert!(!g.is_outdated(b));
    assert!(g.get(g.render_ids(b)[0]).unwrap().status.is_stale());

    // Re-marking B while already Stale is idempotent: updated == [], since_digest preserved.
    let re_mark = g.mark_outdated(&[b]).unwrap();
    assert!(re_mark.batch.is_empty());
    assert_eq!(re_mark.stale_count, 3);
    assert_eq!(g.get(g.render_ids(b)[0]).unwrap().status, b_orig_status);

    // recomputed clears B and brings stale_count to 0.
    let done = g.recomputed(&registry(), &d, &[], &[b]).unwrap();
    assert_eq!(done.stale_count, 0);
    assert_eq!(g.stale_count(), 0);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
}

#[test]
fn recomputed_overlap_deleted_entity_and_id_space_rollback() {
    // (a) recomputed with entity in `cleared` deleted from `doc` retires stale nodes & clears mark.
    let mut g = marked();
    let c12 = uuid("00000000-0000-4000-8000-000000000016");
    let mut els = parse_doc(&fixture("doc.txt"));
    els.retain(|e| e.entity != c12);
    let deleted = Document::new(els).unwrap();
    let out = g.recomputed(&registry(), &deleted, &[], &[c12]).unwrap();
    assert_eq!(out.batch.retired, vec![rid(38), rid(39), rid(40)]);
    assert_eq!(out.stale_count, 33);
    assert_eq!(g.stale_count(), slow_stale_count(&g));
    assert!(!g.is_outdated(c12));

    // (b) recomputed with non-outdated & unknown entities in `cleared` succeeds cleanly.
    let mesh = uuid("00000000-0000-4000-8000-000000000002");
    let unknown = uuid("00000000-0000-4000-8000-00000000abcd");
    let out2 = g.recomputed(&registry(), &deleted, &[], &[mesh, unknown]).unwrap();
    assert!(out2.batch.is_empty());
    assert_eq!(out2.stale_count, 33);

    // (c) with_id_limit where `dirty` adds a new element triggering IdSpaceExhausted while
    // `cleared` lists outdated entities -> fails closed and restores ALL outdated marks & state.
    let mut gl = SceneGraph::with_id_limit(40);
    gl.project_into(&registry(), &doc("doc.txt")).unwrap();
    let outdated = entities("stale-outdated.txt");
    gl.mark_outdated(&outdated).unwrap();
    let before = gl.clone();

    let mut els_plus = parse_doc(&fixture("doc.txt"));
    let mut extra = els_plus[1].clone();
    extra.entity = uuid("00000000-0000-4000-8000-00000000beef");
    els_plus.push(extra.clone());
    let doc_plus = Document::new(els_plus).unwrap();

    let err = gl.recomputed(&registry(), &doc_plus, &[extra.entity], &outdated);
    assert_eq!(err, Err(SceneError::Id(fid_render::scene::idtab::IdError::IdSpaceExhausted)));
    assert_eq!(gl, before);
    assert_eq!(gl.stale_count(), 36);
    assert_eq!(gl.stale_count(), slow_stale_count(&gl));
    assert!(outdated.iter().all(|e| gl.is_outdated(*e)));
}

#[test]
fn randomized_stale_and_reproject_differential_fuzz() {
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }
        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next()).unwrap() % n
        }
    }
    struct Broken;
    impl Projector for Broken {
        fn kind(&self) -> ElementKind {
            ElementKind::new("broken").unwrap()
        }
        fn project(&self, _el: &ElementView, _out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            Err(ProjError::Failed { reason: "fuzz-fail" })
        }
    }

    let statuses = [
        "not_evaluated",
        "error:eval_failed",
        "kernel:CONFORMS:---",
        "kernel:CONFORMS:c--",
        "kernel:NONCONFORMS:cdu",
        "kernel:INDETERMINATE:-d-",
        "kernel:NOT_DECIDABLE(u_missing):--u",
    ];
    let kinds = ["part", "mesh", "point_set", "characteristic", "missing_kind", "broken"];
    let mut r = registry();
    r.register(Box::new(Broken)).unwrap();
    let template = parse_doc(&fixture("doc.txt"));

    for seed in 0..200u64 {
        let mut rng = Lcg(seed ^ 0x57a1_e000_0000_0001);
        let mut els = template.clone();
        let (mut g, _) = SceneGraph::project(&r, &Document::new(els.clone()).unwrap()).unwrap();
        let mut fresh = 0xA000u128;

        for _step in 0..25 {
            let unknown = EntityId::from_u128(0xdead_0000 + u128::from(seed));
            let op_kind = rng.below(4);
            let batch = match op_kind {
                0 => {
                    // reproject with mixed mutations
                    let mut dirty = Vec::new();
                    for _ in 0..1 + rng.below(3) {
                        let m = rng.below(7);
                        if els.is_empty() || m == 0 {
                            let mut e = template[rng.below(template.len())].clone();
                            fresh += 1;
                            e.entity = EntityId::from_u128(fresh);
                            e.kind = ElementKind::new(kinds[rng.below(kinds.len())]).unwrap();
                            dirty.push(e.entity);
                            els.push(e);
                        } else {
                            let i = rng.below(els.len());
                            dirty.push(els[i].entity);
                            match m {
                                1 => {
                                    els.remove(i);
                                }
                                2 => els[i].status = DisplayStatus::parse(statuses[rng.below(statuses.len())]).unwrap(),
                                3 => els[i].data_digest = fid_kci::kci::sha256_digest(&rng.next().to_le_bytes()),
                                4 => els[i].origin_m[0] += 0.001,
                                5 => els[i].kind = ElementKind::new(kinds[rng.below(kinds.len())]).unwrap(),
                                _ => {}
                            }
                        }
                    }
                    if let Some(&first) = dirty.first() {
                        dirty.push(first);
                    }
                    dirty.push(unknown);
                    g.reproject(&r, &Document::new(els.clone()).unwrap(), &dirty).unwrap().batch
                }
                1 => {
                    // mark_outdated
                    let mut list = vec![unknown];
                    for _ in 0..1 + rng.below(3) {
                        if !els.is_empty() {
                            let e = els[rng.below(els.len())].entity;
                            list.push(e);
                            list.push(e);
                        }
                    }
                    let m = g.mark_outdated(&list).unwrap();
                    assert_eq!(m.stale_count, slow_stale_count(&g), "seed={seed}");
                    m.batch
                }
                2 => {
                    // clear_outdated
                    let mut list = vec![unknown];
                    for _ in 0..1 + rng.below(3) {
                        if !els.is_empty() {
                            list.push(els[rng.below(els.len())].entity);
                        }
                    }
                    g.clear_outdated(&list).unwrap();
                    ChangeBatch::default()
                }
                _ => {
                    // recomputed with overlapping dirty & cleared
                    let mut dirty = vec![unknown];
                    let mut cleared = vec![unknown];
                    for _ in 0..1 + rng.below(3) {
                        if !els.is_empty() {
                            let i = rng.below(els.len());
                            els[i].data_digest = fid_kci::kci::sha256_digest(&rng.next().to_le_bytes());
                            dirty.push(els[i].entity);
                            if rng.below(2) == 0 {
                                cleared.push(els[i].entity);
                            }
                        }
                    }
                    if let Some(&o) = g.outdated().next() {
                        cleared.push(o);
                    }
                    let rc = g.recomputed(&r, &Document::new(els.clone()).unwrap(), &dirty, &cleared).unwrap();
                    assert_eq!(rc.stale_count, slow_stale_count(&g), "seed={seed}");
                    rc.batch
                }
            };

            assert_eq!(g.stale_count(), slow_stale_count(&g), "seed={seed}");
            assert_eq!(g.len(), g.nodes().count(), "seed={seed}");
            assert_eq!(g.is_empty(), g.nodes().next().is_none(), "seed={seed}");
            assert_eq!(
                g.digest().unwrap(),
                fid_kci::kci::sha256_digest(g.serialise().unwrap().as_bytes()),
                "seed={seed}"
            );
            for list in [&batch.added, &batch.updated, &batch.retired] {
                assert!(list.windows(2).all(|w| w[0] < w[1]), "seed={seed}");
            }
            let rids: Vec<RenderId> = g.nodes().map(|n| n.id).collect();
            assert!(rids.windows(2).all(|w| w[0] < w[1]), "seed={seed}");
        }
    }
}

#[test]
fn stale_evidence_updates_while_since_digest_holds() {
    let mut els = parse_doc(&fixture("doc.txt"));
    let c05 = els[8].entity; // rid 17..19, CONFORMS:---
    let d0 = els[8].data_digest;
    assert_eq!(els[8].status, DisplayStatus::parse("kernel:CONFORMS:---").unwrap());

    let mut g = full();
    assert_eq!(g.mark_outdated(&[c05]).unwrap().stale_count, 3);

    // Reproject while STILL outdated with NONCONFORMS:cdu and new digest D1.
    let d1 = fid_kci::kci::sha256_digest(b"updated-while-outdated");
    els[8].status = DisplayStatus::parse("kernel:NONCONFORMS:cdu").unwrap();
    els[8].data_digest = d1;
    let out = g.reproject(&registry(), &Document::new(els).unwrap(), &[c05]).unwrap();
    assert_eq!(out.batch.updated, vec![rid(17), rid(18), rid(19)]);
    assert_eq!(g.stale_count(), 3);
    assert_eq!(g.stale_count(), slow_stale_count(&g));

    let n = g.get(rid(17)).unwrap();
    assert_eq!(
        n.status,
        DisplayStatus::Stale {
            since_digest: d0,
            evidence: Evidence { claimed: true, declared_input: true, uncharacterized_input: true },
        }
    );
    assert_eq!(n.data_digest, d1);
    let line = g.serialise().unwrap().lines().nth(16).unwrap().to_owned();
    assert!(line.contains(&format!(" stale:cdu:{} - {}", d0.as_str(), d1.as_str())), "line={line}");
}
