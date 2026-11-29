//! ALN.PRE.AMBIG acceptance criteria AC-1 to AC-6, REQ-001..006 and every refusal.
//!
//! Expected values come from outside this crate:
//!
//! - The fixture cases (`fixtures/aln/pre/ambig-cases.json` over `candidates-box.json` and
//!   `candidates-cyl4.json`, AC-1 to AC-6) are written by the independent stdlib Python
//!   reference `fixtures/aln/pre/make_ambig_fixtures.py`: exact decimal construction of the
//!   poses, hand-labelled outcomes whose every decision it checks in exact rational arithmetic
//!   with a 10 % margin, and the expected canonical JSON from its own model of the pinned
//!   evaluation order (with the bit-exact Python model of the fid-num libm). Never from
//!   running this crate.
//! - Everything else is hand-labelled from the leaf's rules with exactly representable
//!   inputs (quarter-turn matrices, powers of two), so each expected value is exact.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::f64::consts::{FRAC_PI_2, PI};

use fid_align_solve::pre_ambig::{
    filter_candidates, validate_hints, AmbigError, AmbigKind, AmbigOptions, AxisSet, Candidate, InputReason, Merge,
    PrealignHints, RemovalReason, Symmetry, SymmetryKind, Tie, TieBreak, UpHint, AMBIG_SCHEMA, ANGLE_FLOOR,
    DEFAULT_AXIS_TOL, DEFAULT_POSE_ROTATION_TOL, DEFAULT_POSE_TRANSLATION_TOL, DEFAULT_SCORE_REL_TOL,
    MAX_SYMMETRY_CANDIDATES, MAX_SYMMETRY_ORDER, SCORE_ABS_FLOOR, SCORE_REL_FLOOR, TRANSLATION_FLOOR_ABS,
    TRANSLATION_FLOOR_REL,
};
use fid_geo_frame::{Matrix3, Rigid, XformError};
use fid_num::NumError;
use fid_testkit::{sha256_hex, WORKSPACE_ROOT};

// ------------------------------------------------------------------ a small JSON reader

#[derive(Debug, Clone, PartialEq)]
enum J {
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => panic!("not an object"),
        }
    }

    fn at(&self, key: &str) -> &J {
        self.get(key).unwrap_or_else(|| panic!("missing {key}"))
    }

    fn s(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string"),
        }
    }

    fn arr(&self) -> &[J] {
        match self {
            J::Arr(a) => a,
            _ => panic!("not an array"),
        }
    }
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(self.b[self.i], c, "expected {} at {}", c as char, self.i);
        self.i += 1;
    }

    fn string(&mut self) -> String {
        self.eat(b'"');
        let mut out = Vec::new();
        while self.b[self.i] != b'"' {
            assert_ne!(self.b[self.i], b'\\', "escapes are not used by the fixtures");
            out.push(self.b[self.i]);
            self.i += 1;
        }
        self.i += 1;
        String::from_utf8(out).unwrap()
    }

    fn value(&mut self) -> J {
        self.ws();
        match self.b[self.i] {
            b'"' => J::Str(self.string()),
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.b[self.i] == b']' {
                    self.i += 1;
                    return J::Arr(items);
                }
                loop {
                    items.push(self.value());
                    self.ws();
                    let c = self.b[self.i];
                    self.i += 1;
                    if c == b']' {
                        return J::Arr(items);
                    }
                    assert_eq!(c, b',');
                }
            }
            b'{' => {
                self.i += 1;
                let mut members = Vec::new();
                self.ws();
                if self.b[self.i] == b'}' {
                    self.i += 1;
                    return J::Obj(members);
                }
                loop {
                    self.ws();
                    let k = self.string();
                    self.eat(b':');
                    members.push((k, self.value()));
                    self.ws();
                    let c = self.b[self.i];
                    self.i += 1;
                    if c == b'}' {
                        return J::Obj(members);
                    }
                    assert_eq!(c, b',');
                }
            }
            c => panic!("unexpected {} at {}", c as char, self.i),
        }
    }
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(format!("{WORKSPACE_ROOT}/{rel}")).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn parse(bytes: &[u8]) -> J {
    let mut p = P { b: bytes, i: 0 };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, bytes.len(), "trailing data");
    v
}

fn hexf(j: &J) -> f64 {
    f64::from_bits(u64::from_str_radix(j.s(), 16).unwrap())
}

fn vec3(j: &J) -> [f64; 3] {
    let a = j.arr();
    assert_eq!(a.len(), 3);
    [hexf(&a[0]), hexf(&a[1]), hexf(&a[2])]
}

// ------------------------------------------------------------------ fixture cases

const DIR: &str = "fixtures/aln/pre";

fn fixture(name: &str) -> (Vec<Candidate>, [f64; 3]) {
    let doc = parse(&read(&format!("{DIR}/{name}")));
    assert_eq!(doc.at("schema").s(), "fid.test.prealign-candidates/1");
    let centre = vec3(doc.at("reference_centre"));
    let cands = doc
        .at("candidates")
        .arr()
        .iter()
        .map(|c| {
            let r: Vec<f64> = c.at("r").arr().iter().map(hexf).collect();
            let r = [[r[0], r[1], r[2]], [r[3], r[4], r[5]], [r[6], r[7], r[8]]];
            Candidate {
                pose: Rigid::new(r, vec3(c.at("t"))).unwrap(),
                score: hexf(c.at("score")),
                inlier_fraction: hexf(c.at("inlier_fraction")),
            }
        })
        .collect();
    (cands, centre)
}

fn case_inputs(case: &J) -> (Vec<Candidate>, PrealignHints, AmbigOptions) {
    let (cands, centre) = fixture(case.at("fixture").s());
    let h = case.at("hints");
    let mut hints = PrealignHints::default();
    if let Some(up) = h.get("up") {
        hints.up = Some(UpHint { direction: vec3(up.at("direction")), tolerance: hexf(up.at("tolerance")) });
    }
    if let Some(axes) = h.get("axes") {
        let s = axes.s();
        hints.allowed_rotation_axes = Some(AxisSet { x: s.contains('x'), y: s.contains('y'), z: s.contains('z') });
    }
    if let Some(sym) = h.get("symmetry") {
        let point = vec3(sym.at("point"));
        hints.symmetry = Some(match sym.at("kind").s() {
            "rotational" => {
                Symmetry::Rotational { order: sym.at("order").s().parse().unwrap(), axis: vec3(sym.at("axis")), point }
            }
            "mirror" => Symmetry::Mirror { normal: vec3(sym.at("normal")), point },
            k => panic!("kind {k}"),
        });
    }
    let o = case.at("options");
    let mut opts = AmbigOptions::new(centre);
    if let Some(ci) = o.get("candidate_index") {
        opts.candidate_index = Some(ci.s().parse().unwrap());
    }
    for (key, slot) in [
        ("score_rel_tol", &mut opts.score_rel_tol),
        ("pose_translation_tol", &mut opts.pose_translation_tol),
        ("pose_rotation_tol", &mut opts.pose_rotation_tol),
        ("axis_tol", &mut opts.axis_tol),
    ] {
        if let Some(v) = o.get(key) {
            *slot = hexf(v);
        }
    }
    (cands, hints, opts)
}

fn cases() -> Vec<J> {
    let doc = parse(&read(&format!("{DIR}/ambig-cases.json")));
    assert_eq!(doc.at("schema").s(), "fid.test.prealign-ambig-cases/1");
    doc.at("cases").arr().to_vec()
}

fn case(name: &str) -> J {
    cases().into_iter().find(|c| c.at("name").s() == name).unwrap_or_else(|| panic!("no case {name}"))
}

fn run(name: &str) -> Result<fid_align_solve::AmbigOutcome, AmbigError> {
    let (cands, hints, opts) = case_inputs(&case(name));
    filter_candidates(&cands, &hints, opts)
}

fn strs(j: &J) -> Vec<String> {
    j.arr().iter().map(|x| x.s().to_owned()).collect()
}

/// Every fixture case: the error code and message, or the outcome summary and the canonical
/// JSON byte for byte (AC-1 to AC-6).
#[test]
fn fixture_cases_match_the_reference() {
    let all = cases();
    assert_eq!(all.len(), 13);
    for c in &all {
        let name = c.at("name").s();
        let (cands, hints, opts) = case_inputs(c);
        let expect = c.at("expect");
        let got = filter_candidates(&cands, &hints, opts);
        if let Some(code) = expect.get("error") {
            let e = got.expect_err(name);
            assert_eq!(e.code(), code.s(), "{name}");
            assert_eq!(e.to_string(), expect.at("message").s(), "{name}");
            continue;
        }
        let out = got.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(out.kind().code(), expect.at("outcome").s(), "{name}");
        let ranked: Vec<String> = out.ranked().iter().map(|r| r.index.to_string()).collect();
        assert_eq!(ranked, strs(expect.at("ranked")), "{name}");
        let selected: Vec<String> = out.selected().iter().map(ToString::to_string).collect();
        assert_eq!(selected, strs(expect.at("selected")), "{name}");
        assert_eq!(out.removed_by_hints().to_string(), expect.at("removed").s(), "{name}");
        assert_eq!(out.merged_by_symmetry().to_string(), expect.at("merged").s(), "{name}");
        let json = out.canonical_json().unwrap();
        let want = read(&format!("{DIR}/{}", expect.at("file").s()));
        assert_eq!(String::from_utf8_lossy(&json), String::from_utf8_lossy(&want), "{name}");
        assert_eq!(sha256_hex(&json), expect.at("sha256").s(), "{name}");
    }
}

/// AC-1: up +Z within 10 degrees keeps exactly the four turns about Z; `removed = 4`. The two
/// half-turn-equivalent poses of the box score within 2 %, so the outcome is ambiguous.
#[test]
fn ac1_box_up_direction() {
    let out = run("ac1_box_up_z").unwrap();
    let kept: Vec<usize> = out.ranked().iter().map(|r| r.index).collect();
    assert_eq!(kept, [0, 1, 2, 3]);
    assert_eq!(out.removed_by_hints(), 4);
    let removed: Vec<(usize, RemovalReason)> = out.removed().iter().map(|r| (r.index, r.reason)).collect();
    assert_eq!(
        removed,
        [4, 5, 6, 7].map(|i| (i, RemovalReason::UpDirection)),
        "every removed candidate carries its reason"
    );
    for r in out.removed() {
        assert!(r.value > r.tolerance);
        assert_eq!(r.tolerance.to_bits(), (10.0 * DEFAULT_POSE_ROTATION_TOL).to_bits());
    }
    assert_eq!(out.kind(), AmbigKind::Ambiguous);
    assert_eq!(out.selected(), [0, 1]);
    assert_eq!(out.contenders(), [1]);
    let ch = out.checks();
    assert_eq!((ch.hint, ch.score, ch.pose), (8, 3, 1));
}

/// AC-2: with `rot4 about +Z` the four equivalent candidates merge into one; `unique`.
#[test]
fn ac2_cyl4_symmetry_merges() {
    let out = run("ac2_cyl4_rot4").unwrap();
    assert_eq!(out.ranked().len(), 1);
    assert_eq!(out.ranked()[0].index, 0);
    assert_eq!(out.kind(), AmbigKind::Unique);
    assert_eq!(out.symmetry(), SymmetryKind::Rotational(4));
    assert_eq!(out.operations(), 4);
    let merges: Vec<(usize, usize, u32)> = out.merged().iter().map(|m| (m.index, m.into, m.operation)).collect();
    assert_eq!(merges, [(1, 0, 3), (2, 0, 2), (3, 0, 1)]);
    for m in out.merged() {
        assert!(m.translation <= DEFAULT_POSE_TRANSLATION_TOL && m.rotation <= DEFAULT_POSE_ROTATION_TOL);
    }
}

/// AC-3: without the symmetry hint the four candidates are `ambiguous`, all returned in
/// score order.
#[test]
fn ac3_cyl4_ambiguous_without_hint() {
    let out = run("ac3_cyl4_no_hints").unwrap();
    assert_eq!(out.kind(), AmbigKind::Ambiguous);
    let order: Vec<usize> = out.candidates().iter().map(|r| r.index).collect();
    assert_eq!(order, [0, 1, 2, 3]);
    assert_eq!(out.removed_by_hints(), 0);
    assert_eq!(out.merged_by_symmetry(), 0);
}

/// AC-4: `candidate_index = 2` returns rank 2 as `chosen_by_user`; 9 is out of range.
#[test]
fn ac4_user_choice_and_out_of_range() {
    let out = run("ac4_cyl4_choose_2").unwrap();
    assert_eq!(out.kind(), AmbigKind::ChosenByUser);
    assert_eq!(out.selected(), [2]);
    assert_eq!(out.candidates()[0].index, 2);
    assert_eq!(out.contenders(), [1, 2, 3], "the ambiguity is still recorded");
    assert_eq!(run("ac4_cyl4_choose_9").unwrap_err(), AmbigError::CandidateOutOfRange { index: 9, count: 4 });
    // Exact range boundary: the last rank is accepted, the count is refused.
    let (cands, hints, mut opts) = case_inputs(&case("ac3_cyl4_no_hints"));
    opts.candidate_index = Some(3);
    assert_eq!(filter_candidates(&cands, &hints, opts).unwrap().selected(), [3]);
    opts.candidate_index = Some(4);
    assert_eq!(
        filter_candidates(&cands, &hints, opts).unwrap_err(),
        AmbigError::CandidateOutOfRange { index: 4, count: 4 }
    );
    // The range is that of the ranked list after merging.
    let (cands, hints, mut opts) = case_inputs(&case("ac2_cyl4_rot4"));
    opts.candidate_index = Some(0);
    assert_eq!(filter_candidates(&cands, &hints, opts).unwrap().kind(), AmbigKind::ChosenByUser);
    opts.candidate_index = Some(1);
    assert_eq!(
        filter_candidates(&cands, &hints, opts).unwrap_err(),
        AmbigError::CandidateOutOfRange { index: 1, count: 1 }
    );
}

/// AC-5: an up direction of (0, 0, 0) is `invalid_hints`.
#[test]
fn ac5_zero_up_vector() {
    assert_eq!(
        run("ac5_cyl4_zero_up").unwrap_err(),
        AmbigError::InvalidHints { field: "up.direction", reason: InputReason::ZeroLength }
    );
}

/// AC-6: every fixture's canonical JSON is byte-identical over 100 calls; the committed
/// reference digest (checked in `fixture_cases_match_the_reference` on every CI target)
/// shows the bytes agree across platforms.
#[test]
fn ac6_byte_identical_over_100_calls() {
    for c in cases() {
        if c.at("expect").get("error").is_some() {
            continue;
        }
        let (cands, hints, opts) = case_inputs(&c);
        let first = filter_candidates(&cands, &hints, opts).unwrap().canonical_json().unwrap();
        for _ in 0..99 {
            assert_eq!(filter_candidates(&cands, &hints, opts).unwrap().canonical_json().unwrap(), first);
        }
        assert_eq!(sha256_hex(&first), c.at("expect").at("sha256").s());
        assert!(first.starts_with(b"{\"checks\":"));
        assert!(String::from_utf8(first).unwrap().contains(&format!("\"schema\":\"{AMBIG_SCHEMA}\"")));
    }
}

// ------------------------------------------------------------------ hand-labelled cases

const I3: Matrix3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const RZ90: Matrix3 = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
const RX180: Matrix3 = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
const Z: [f64; 3] = [0.0, 0.0, 1.0];
const O: [f64; 3] = [0.0; 3];

fn cand(r: Matrix3, t: [f64; 3], score: f64) -> Candidate {
    Candidate { pose: Rigid::new(r, t).unwrap(), score, inlier_fraction: 0.5 }
}

fn opts() -> AmbigOptions {
    AmbigOptions::new(O)
}

fn up_hint(direction: [f64; 3], tolerance: f64) -> PrealignHints {
    PrealignHints { up: Some(UpHint { direction, tolerance }), ..PrealignHints::default() }
}

fn rot(order: u32) -> PrealignHints {
    PrealignHints { symmetry: Some(Symmetry::Rotational { order, axis: Z, point: O }), ..PrealignHints::default() }
}

fn mirror() -> PrealignHints {
    PrealignHints { symmetry: Some(Symmetry::Mirror { normal: [1.0, 0.0, 0.0], point: O }), ..PrealignHints::default() }
}

fn down(x: f64) -> f64 {
    f64::from_bits(x.to_bits() - 1)
}

fn up(x: f64) -> f64 {
    f64::from_bits(x.to_bits() + 1)
}

fn hint_err(h: &PrealignHints) -> AmbigError {
    validate_hints(h).unwrap_err()
}

fn bad_hint(field: &'static str, reason: InputReason) -> AmbigError {
    AmbigError::InvalidHints { field, reason }
}

#[test]
fn constants_are_exact() {
    assert_eq!(DEFAULT_SCORE_REL_TOL, 0.02);
    assert_eq!(DEFAULT_POSE_TRANSLATION_TOL, 1e-3);
    assert_eq!(DEFAULT_POSE_ROTATION_TOL.to_bits(), (PI / 180.0).to_bits());
    assert_eq!(DEFAULT_AXIS_TOL, 1e-6);
    assert_eq!(ANGLE_FLOOR.to_bits(), 0x3d30_0000_0000_0000, "2^-44");
    assert_eq!(TRANSLATION_FLOOR_REL.to_bits(), 0x3d30_0000_0000_0000, "2^-44");
    assert_eq!(TRANSLATION_FLOOR_ABS.to_bits(), 4, "2^-1072");
    assert_eq!(SCORE_ABS_FLOOR.to_bits(), 4, "2^-1072");
    assert_eq!(SCORE_REL_FLOOR.to_bits(), 0x3cc0_0000_0000_0000, "2^-51 = 4 u");
    assert_eq!(MAX_SYMMETRY_CANDIDATES, 64);
    assert_eq!(MAX_SYMMETRY_ORDER, 360);
    let o = AmbigOptions::new([1.0, 2.0, 3.0]);
    assert_eq!(o.reference_centre, [1.0, 2.0, 3.0]);
    assert_eq!(o.candidate_index, None);
}

/// REQ-006 and module rule 1: every malformed hint, with exact range boundaries.
#[test]
fn hint_validation() {
    // Up direction.
    let nan = f64::NAN;
    assert_eq!(hint_err(&up_hint([nan, 0.0, 0.0], 0.1)), bad_hint("up.direction", InputReason::NotFinite));
    assert_eq!(hint_err(&up_hint([0.0, f64::INFINITY, 0.0], 0.1)), bad_hint("up.direction", InputReason::NotFinite));
    assert_eq!(hint_err(&up_hint([-0.0, 0.0, -0.0], 0.1)), bad_hint("up.direction", InputReason::ZeroLength));
    let v = validate_hints(&up_hint([5e-324, 0.0, 0.0], 0.1)).unwrap();
    assert_eq!(v.up().unwrap().0, [1.0, 0.0, 0.0], "a subnormal direction is prescaled exactly");
    let m = f64::MAX;
    let v = validate_hints(&up_hint([m, m, -m], 0.1)).unwrap();
    let w = 2.0 - f64::EPSILON;
    assert_eq!(v.up().unwrap().0, [w, w, -w], "a huge direction is prescaled exactly");
    // Up tolerance: [0, pi], -0.0 read as +0.0.
    assert_eq!(validate_hints(&up_hint(Z, PI)).unwrap().up().unwrap().1, PI);
    assert_eq!(hint_err(&up_hint(Z, up(PI))), bad_hint("up.tolerance", InputReason::OutOfRange));
    assert_eq!(validate_hints(&up_hint(Z, -0.0)).unwrap().up().unwrap().1.to_bits(), 0);
    assert_eq!(hint_err(&up_hint(Z, -5e-324)), bad_hint("up.tolerance", InputReason::OutOfRange));
    assert_eq!(hint_err(&up_hint(Z, nan)), bad_hint("up.tolerance", InputReason::NotFinite));
    assert_eq!(hint_err(&up_hint(Z, f64::INFINITY)), bad_hint("up.tolerance", InputReason::NotFinite));
    // Symmetry order: 2..=360.
    assert_eq!(hint_err(&rot(0)), bad_hint("symmetry.order", InputReason::OrderBelowTwo));
    assert_eq!(hint_err(&rot(1)), bad_hint("symmetry.order", InputReason::OrderBelowTwo));
    assert_eq!(validate_hints(&rot(2)).unwrap().symmetry_operations().len(), 2);
    let v = validate_hints(&rot(MAX_SYMMETRY_ORDER)).unwrap();
    assert_eq!(v.symmetry_operations().len(), 360);
    assert_eq!(v.symmetry(), SymmetryKind::Rotational(360));
    assert_eq!(hint_err(&rot(MAX_SYMMETRY_ORDER + 1)), bad_hint("symmetry.order", InputReason::OrderTooLarge));
    let sym = |order: u32, axis: [f64; 3], point: [f64; 3]| PrealignHints {
        symmetry: Some(Symmetry::Rotational { order, axis, point }),
        ..PrealignHints::default()
    };
    assert_eq!(hint_err(&sym(4, O, O)), bad_hint("symmetry.axis", InputReason::ZeroLength));
    assert_eq!(hint_err(&sym(4, [nan, 1.0, 0.0], O)), bad_hint("symmetry.axis", InputReason::NotFinite));
    assert_eq!(hint_err(&sym(4, Z, [0.0, 0.0, f64::NEG_INFINITY])), bad_hint("symmetry.point", InputReason::NotFinite));
    // A huge axis is prescaled before the Rodrigues matrix is built (no hypot overflow).
    let v = validate_hints(&sym(4, [m, m, m], O)).unwrap();
    let ops = v.symmetry_operations();
    assert_eq!(ops[0], I3);
    assert!(Rigid::new(ops[1], O).is_ok());
    let mir = |normal: [f64; 3], point: [f64; 3]| PrealignHints {
        symmetry: Some(Symmetry::Mirror { normal, point }),
        ..PrealignHints::default()
    };
    assert_eq!(hint_err(&mir(O, O)), bad_hint("symmetry.normal", InputReason::ZeroLength));
    assert_eq!(hint_err(&mir([nan, 0.0, 0.0], O)), bad_hint("symmetry.normal", InputReason::NotFinite));
    assert_eq!(hint_err(&mir(Z, [nan, 0.0, 0.0])), bad_hint("symmetry.point", InputReason::NotFinite));
    let v = validate_hints(&mirror()).unwrap();
    assert_eq!(v.symmetry(), SymmetryKind::Mirror);
    assert_eq!(v.symmetry_operations(), [I3], "a mirror compares the identity element only");
    // Region of interest.
    let roi = |list: Vec<u64>| PrealignHints { roi: Some(list), ..PrealignHints::default() };
    assert_eq!(hint_err(&roi(vec![])), bad_hint("roi", InputReason::Empty));
    assert_eq!(hint_err(&roi(vec![3, 1, 3])), bad_hint("roi", InputReason::DuplicateIndex));
    assert_eq!(validate_hints(&roi(vec![9, 2, u64::MAX, 5])).unwrap().roi(), Some(&[2, 5, 9, u64::MAX][..]));
    // No hints.
    let v = validate_hints(&PrealignHints::default()).unwrap();
    assert_eq!((v.up(), v.allowed_rotation_axes(), v.symmetry(), v.roi()), (None, None, SymmetryKind::None, None));
    assert!(v.symmetry_operations().is_empty());
    // Field order: up before symmetry before roi.
    let h = PrealignHints { roi: Some(vec![]), ..sym(1, O, O) };
    assert_eq!(hint_err(&h), bad_hint("symmetry.order", InputReason::OrderBelowTwo));
    let h = PrealignHints { up: Some(UpHint { direction: O, tolerance: 0.1 }), ..h };
    assert_eq!(hint_err(&h), bad_hint("up.direction", InputReason::ZeroLength));
}

/// Module rules 2 and 3: candidates (two passes), then options; hints first of all.
#[test]
fn candidate_and_option_validation() {
    let good = cand(I3, O, 0.9);
    let with = |score: f64, inlier: f64| Candidate { score, inlier_fraction: inlier, ..good };
    let none = PrealignHints::default();
    let f = |cs: &[Candidate], o: AmbigOptions| filter_candidates(cs, &none, o).unwrap_err();
    assert_eq!(f(&[good, with(f64::NAN, 0.5)], opts()), AmbigError::NanInput { index: 1, field: "score" });
    assert_eq!(f(&[with(f64::INFINITY, 0.5)], opts()), AmbigError::NanInput { index: 0, field: "score" });
    assert_eq!(f(&[with(0.9, f64::NAN)], opts()), AmbigError::NanInput { index: 0, field: "inlier_fraction" });
    assert_eq!(f(&[with(0.9, f64::NEG_INFINITY)], opts()), AmbigError::NanInput { index: 0, field: "inlier_fraction" });
    // Pass 1 (non-finite) before pass 2 (range), whatever the candidate order.
    assert_eq!(f(&[with(0.9, 1.5), with(f64::NAN, 0.5)], opts()), AmbigError::NanInput { index: 1, field: "score" });
    // Inlier fraction range [0, 1].
    assert_eq!(f(&[with(0.9, up(1.0))], opts()), AmbigError::InvalidCandidate { index: 0, field: "inlier_fraction" });
    assert_eq!(f(&[with(0.9, -5e-324)], opts()), AmbigError::InvalidCandidate { index: 0, field: "inlier_fraction" });
    for inlier in [0.0, -0.0, 1.0] {
        let out = filter_candidates(&[with(0.9, inlier)], &none, opts()).unwrap();
        assert_eq!(out.ranked()[0].candidate.inlier_fraction.to_bits(), (inlier + 0.0).to_bits());
    }
    // Hints are checked before candidates.
    assert_eq!(
        filter_candidates(&[with(f64::NAN, 0.5)], &up_hint(O, 0.1), opts()).unwrap_err(),
        bad_hint("up.direction", InputReason::ZeroLength)
    );
    // Options, each with its boundaries; candidates are checked before options.
    let bad = |field: &'static str, reason: InputReason| AmbigError::InvalidOptions { field, reason };
    let with_opt = |edit: &dyn Fn(&mut AmbigOptions)| {
        let mut o = opts();
        edit(&mut o);
        filter_candidates(&[good], &none, o)
    };
    assert_eq!(
        with_opt(&|o| o.reference_centre = [0.0, f64::NAN, 0.0]).unwrap_err(),
        bad("reference_centre", InputReason::NotFinite)
    );
    assert!(with_opt(&|o| o.score_rel_tol = 1.0).is_ok());
    assert!(with_opt(&|o| o.score_rel_tol = 0.0).is_ok());
    assert_eq!(with_opt(&|o| o.score_rel_tol = up(1.0)).unwrap_err(), bad("score_rel_tol", InputReason::OutOfRange));
    assert_eq!(with_opt(&|o| o.score_rel_tol = -5e-324).unwrap_err(), bad("score_rel_tol", InputReason::OutOfRange));
    assert_eq!(with_opt(&|o| o.score_rel_tol = f64::NAN).unwrap_err(), bad("score_rel_tol", InputReason::NotFinite));
    assert!(with_opt(&|o| o.pose_translation_tol = 0.0).is_ok());
    assert!(with_opt(&|o| o.pose_translation_tol = f64::MAX).is_ok());
    assert_eq!(
        with_opt(&|o| o.pose_translation_tol = -5e-324).unwrap_err(),
        bad("pose_translation_tol", InputReason::OutOfRange)
    );
    assert_eq!(
        with_opt(&|o| o.pose_translation_tol = f64::INFINITY).unwrap_err(),
        bad("pose_translation_tol", InputReason::NotFinite)
    );
    assert!(with_opt(&|o| o.pose_rotation_tol = PI).is_ok());
    assert_eq!(
        with_opt(&|o| o.pose_rotation_tol = up(PI)).unwrap_err(),
        bad("pose_rotation_tol", InputReason::OutOfRange)
    );
    assert_eq!(
        with_opt(&|o| o.pose_rotation_tol = f64::NAN).unwrap_err(),
        bad("pose_rotation_tol", InputReason::NotFinite)
    );
    assert!(with_opt(&|o| o.axis_tol = PI).is_ok());
    assert!(with_opt(&|o| o.axis_tol = -0.0).is_ok());
    assert_eq!(with_opt(&|o| o.axis_tol = up(PI)).unwrap_err(), bad("axis_tol", InputReason::OutOfRange));
    assert_eq!(with_opt(&|o| o.axis_tol = -1e-300).unwrap_err(), bad("axis_tol", InputReason::OutOfRange));
    assert_eq!(with_opt(&|o| o.axis_tol = f64::NEG_INFINITY).unwrap_err(), bad("axis_tol", InputReason::NotFinite));
    let mut o = opts();
    o.axis_tol = f64::NAN;
    assert_eq!(f(&[with(f64::NAN, 0.5)], o), AmbigError::NanInput { index: 0, field: "score" });
}

/// REQ-006: `no_candidate_matches_hints` with its counts, an empty input included.
#[test]
fn no_candidate_matches_hints() {
    let none = PrealignHints::default();
    assert_eq!(
        filter_candidates(&[], &none, opts()).unwrap_err(),
        AmbigError::NoCandidateMatchesHints { candidates: 0, removed: 0 }
    );
    let flipped = [cand(RX180, O, 0.9), cand(RX180, [1.0, 0.0, 0.0], 0.8)];
    let e = filter_candidates(&flipped, &up_hint(Z, 0.1), opts()).unwrap_err();
    assert_eq!(e, AmbigError::NoCandidateMatchesHints { candidates: 2, removed: 2 });
    assert_eq!(e.to_string(), "no_candidate_matches_hints{candidates: 2, removed: 2}");
}

/// REQ-001, exact boundaries: a half turn about X turns +Z by exactly pi (fl(pi)); the
/// tolerance pi keeps it and the next double below removes it. A quarter turn about Z
/// turns +X by fl(pi/2). A tolerance of 0 is raised to `ANGLE_FLOOR`.
#[test]
fn up_direction_boundaries() {
    let c = [cand(RX180, O, 0.9)];
    assert_eq!(filter_candidates(&c, &up_hint(Z, PI), opts()).unwrap().ranked().len(), 1);
    let e = filter_candidates(&[cand(RX180, O, 0.9), cand(I3, O, 0.1)], &up_hint(Z, down(PI)), opts()).unwrap();
    let r = e.removed()[0];
    assert_eq!(
        (r.index, r.reason, r.value.to_bits(), r.tolerance.to_bits()),
        (0, RemovalReason::UpDirection, PI.to_bits(), down(PI).to_bits())
    );
    let x = [1.0, 0.0, 0.0];
    let c = [cand(RZ90, O, 0.9), cand(I3, O, 0.1)];
    assert_eq!(filter_candidates(&c, &up_hint(x, FRAC_PI_2), opts()).unwrap().removed_by_hints(), 0);
    let out = filter_candidates(&c, &up_hint(x, down(FRAC_PI_2)), opts()).unwrap();
    assert_eq!(out.removed()[0].value.to_bits(), FRAC_PI_2.to_bits());
    // Subnormal direction: the same decision.
    let out = filter_candidates(&c, &up_hint([5e-324, 0.0, 0.0], down(FRAC_PI_2)), opts()).unwrap();
    assert_eq!(out.removed()[0].value.to_bits(), FRAC_PI_2.to_bits());
    // Zero tolerance: the exact identity stays (deviation 0), the floor is the tolerance.
    let out = filter_candidates(&c, &up_hint(x, 0.0), opts()).unwrap();
    assert_eq!(out.ranked()[0].index, 1);
    assert_eq!(out.removed()[0].tolerance, ANGLE_FLOOR);
    assert_eq!(out.checks().hint, 2);
}

/// REQ-001, allowed axes: a half turn about X has rotation vector (pi, 0, 0) exactly.
#[test]
fn allowed_axes_boundaries() {
    let c = [cand(RX180, O, 0.9), cand(I3, O, 0.1)];
    let axes = |x: bool, y: bool, z: bool| PrealignHints {
        allowed_rotation_axes: Some(AxisSet { x, y, z }),
        ..PrealignHints::default()
    };
    let mut o = opts();
    o.axis_tol = PI;
    assert_eq!(filter_candidates(&c, &axes(false, false, true), o).unwrap().removed_by_hints(), 0);
    o.axis_tol = down(PI);
    let out = filter_candidates(&c, &axes(false, false, true), o).unwrap();
    let r = out.removed()[0];
    assert_eq!(
        (r.index, r.reason, r.value.to_bits(), r.tolerance.to_bits()),
        (0, RemovalReason::RotationAxis, PI.to_bits(), down(PI).to_bits())
    );
    // Rotation about the allowed axis only: value exactly 0, kept at tolerance 0.
    o.axis_tol = 0.0;
    assert_eq!(filter_candidates(&c, &axes(true, false, false), o).unwrap().removed_by_hints(), 0);
    // No axis allowed: the identity (angle 0) stays, the half turn goes.
    let out = filter_candidates(&c, &axes(false, false, false), opts()).unwrap();
    assert_eq!(out.ranked()[0].index, 1);
    assert_eq!(out.removed()[0].reason, RemovalReason::RotationAxis);
    // The up check comes first and a removed candidate is not checked again.
    let h = PrealignHints { allowed_rotation_axes: Some(AxisSet { x: false, y: false, z: false }), ..up_hint(Z, 0.1) };
    let out = filter_candidates(&c, &h, opts()).unwrap();
    assert_eq!(out.removed()[0].reason, RemovalReason::UpDirection);
    assert_eq!(out.checks().hint, 3, "two up checks, one axes check");
}

fn rz_rx(quarter: usize, eps: f64) -> Matrix3 {
    let (c, s) = (fid_num::f::cos(eps).unwrap(), fid_num::f::sin(eps).unwrap());
    let rx = [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]];
    let rz = [I3, RZ90, [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]]][quarter];
    fid_geo_frame::xform::mat_mul(&rz, &rx)
}

/// REQ-001 allowed axes near a half turn: the measure is the swing away from the allowed
/// rotations, so the turn about the allowed axis does not change it. A tilt of 0.7e-6 rad
/// about X stays at the default 1e-6 rad tolerance for a turn of 0, pi/2 or pi about Z (the
/// review's counterexample is the pi case); 1.3e-6 rad is removed with value 1.3e-6.
#[test]
fn allowed_axes_ignore_the_allowed_twist() {
    let z_only = PrealignHints {
        allowed_rotation_axes: Some(AxisSet { x: false, y: false, z: true }),
        ..PrealignHints::default()
    };
    for quarter in [0, 1, 2] {
        let kept = [cand(rz_rx(quarter, 0.7e-6), O, 0.9)];
        let out = filter_candidates(&kept, &z_only, opts()).unwrap();
        assert_eq!(out.removed_by_hints(), 0, "turn {quarter}");
        let tilted = [cand(rz_rx(quarter, 1.3e-6), O, 0.9), cand(I3, O, 0.1)];
        let out = filter_candidates(&tilted, &z_only, opts()).unwrap();
        let r = out.removed()[0];
        assert_eq!(
            (r.index, r.reason, r.tolerance),
            (0, RemovalReason::RotationAxis, DEFAULT_AXIS_TOL),
            "turn {quarter}"
        );
        assert!((r.value - 1.3e-6).abs() <= 1e-18, "turn {quarter}: {}", r.value);
    }
    // Every allowed set on the half turn tilted by e: the value is the swing away from the
    // rotations the set allows.
    let e = 1e-3;
    let m = [cand(rz_rx(2, e), O, 0.9), cand(I3, O, 0.1)];
    let cases: [((bool, bool, bool), f64); 8] = [
        ((false, false, false), PI),
        ((true, false, false), PI),
        ((false, true, false), PI - e),
        ((false, false, true), e),
        ((true, true, false), PI - e),
        ((true, false, true), e),
        ((false, true, true), 0.0),
        ((true, true, true), 0.0),
    ];
    for ((x, y, z), want) in cases {
        let h = PrealignHints { allowed_rotation_axes: Some(AxisSet { x, y, z }), ..PrealignHints::default() };
        let mut o = opts();
        o.axis_tol = 0.0;
        let out = filter_candidates(&m, &h, o).unwrap();
        match out.removed().first() {
            Some(r) if r.index == 0 => {
                assert!((r.value - want).abs() <= 1e-15, "{x} {y} {z}: {} vs {want}", r.value);
            }
            _ => assert!(want <= ANGLE_FLOOR, "{x} {y} {z}: kept but want {want}"),
        }
    }
}

/// REQ-004 score tolerance, exact boundaries: best 1.0, rel 0.25.
#[test]
fn score_tolerance_boundaries() {
    let pair = |s: f64, rel: f64| {
        let mut o = opts();
        o.score_rel_tol = rel;
        filter_candidates(&[cand(I3, O, 1.0), cand(RZ90, O, s)], &PrealignHints::default(), o).unwrap().kind()
    };
    assert_eq!(pair(0.75, 0.25), AmbigKind::Ambiguous, "gap 0.25 <= 0.25");
    assert_eq!(pair(down(0.75), 0.25), AmbigKind::Unique, "gap 0.25 + 2^-53 > 0.25");
    // Rounding floor 4u |best| with rel = 0.
    assert_eq!(pair(down(1.0), 0.0), AmbigKind::Ambiguous, "gap 2^-53");
    assert_eq!(pair(1.0 - SCORE_REL_FLOOR, 0.0), AmbigKind::Ambiguous, "gap 2^-51, exactly the floor");
    assert_eq!(pair(1.0 - 2.0 * SCORE_REL_FLOOR, 0.0), AmbigKind::Unique, "gap 2^-50");
    // Absolute floor at subnormal scores.
    let mut o = opts();
    o.score_rel_tol = 0.0;
    let tiny = [cand(I3, O, 8e-323), cand(RZ90, O, 6e-323)];
    assert_eq!(filter_candidates(&tiny, &PrealignHints::default(), o).unwrap().kind(), AmbigKind::Ambiguous);
    let tiny = [cand(I3, O, 8e-323), cand(RZ90, O, 5e-323)];
    assert_eq!(filter_candidates(&tiny, &PrealignHints::default(), o).unwrap().kind(), AmbigKind::Unique);
    // Extreme magnitudes: the gap overflows to +inf and is not within.
    let far = [cand(I3, O, f64::MAX), cand(RZ90, O, -f64::MAX)];
    assert_eq!(filter_candidates(&far, &PrealignHints::default(), opts()).unwrap().kind(), AmbigKind::Unique);
}

/// REQ-004 pose tolerances, exact boundaries.
#[test]
fn pose_tolerance_boundaries() {
    let none = PrealignHints::default();
    // Translation: the distance of two pure translations is exact.
    let shift = |d: f64| [cand(I3, O, 0.9), cand(I3, [d, 0.0, 0.0], 0.89)];
    assert_eq!(filter_candidates(&shift(1e-3), &none, opts()).unwrap().kind(), AmbigKind::Unique);
    assert_eq!(filter_candidates(&shift(up(1e-3)), &none, opts()).unwrap().kind(), AmbigKind::Ambiguous);
    // Rotation: a quarter turn is exactly fl(pi/2) away.
    let turn = [cand(I3, O, 0.9), cand(RZ90, O, 0.89)];
    let mut o = opts();
    o.pose_rotation_tol = FRAC_PI_2;
    assert_eq!(filter_candidates(&turn, &none, o).unwrap().kind(), AmbigKind::Unique);
    o.pose_rotation_tol = down(FRAC_PI_2);
    let out = filter_candidates(&turn, &none, o).unwrap();
    assert_eq!(out.kind(), AmbigKind::Ambiguous);
    assert_eq!(out.selected(), [0, 1]);
    assert_eq!(out.candidates().iter().map(|r| r.index).collect::<Vec<_>>(), [0, 1]);
    // Zero tolerances: equal poses are still within (rounding floors).
    let mut o = opts();
    o.pose_translation_tol = 0.0;
    o.pose_rotation_tol = 0.0;
    let same = [cand(I3, [0.25, 0.5, 0.0], 0.9), cand(I3, [0.25, 0.5, 0.0], 0.89)];
    assert_eq!(filter_candidates(&same, &none, o).unwrap().kind(), AmbigKind::Unique);
}

/// REQ-002: rotational merge through the rounded quarter-turn operation, mirror merges only
/// within the pose tolerances (identity element), and merge records.
#[test]
fn symmetry_merging() {
    let turn = [cand(I3, O, 0.9), cand(RZ90, O, 0.89)];
    let out = filter_candidates(&turn, &rot(4), opts()).unwrap();
    assert_eq!(out.kind(), AmbigKind::Unique);
    let m = out.merged()[0];
    assert_eq!((m.index, m.into, m.operation, m.translation), (1, 0, 3, 0.0));
    assert!(m.rotation <= 1e-15, "S_3 is a rounded quarter turn: {}", m.rotation);
    assert_eq!(out.checks().pose, 4, "operations 0, 1, 2 and 3 against the one kept candidate");
    // Zero tolerances still merge it: the rounding of S_3 is below the floors.
    let mut o = opts();
    o.pose_translation_tol = 0.0;
    o.pose_rotation_tol = 0.0;
    assert_eq!(filter_candidates(&turn, &rot(4), o).unwrap().merged_by_symmetry(), 1);
    // Order 3 does not contain the quarter turn.
    assert_eq!(filter_candidates(&turn, &rot(3), opts()).unwrap().kind(), AmbigKind::Ambiguous);
    // Mirror: one operation, the quarter turn is not merged; equal poses are.
    let out = filter_candidates(&turn, &mirror(), opts()).unwrap();
    assert_eq!((out.kind(), out.operations(), out.merged_by_symmetry()), (AmbigKind::Ambiguous, 1, 0));
    let twins = [cand(I3, O, 0.9), cand(I3, [1e-4, 0.0, 0.0], 0.5)];
    let out = filter_candidates(&twins, &mirror(), opts()).unwrap();
    assert_eq!(out.merged(), [Merge { index: 1, into: 0, operation: 0, translation: 1e-4, rotation: 0.0 }]);
    // Without a symmetry nothing merges.
    let out = filter_candidates(&twins, &PrealignHints::default(), opts()).unwrap();
    assert_eq!((out.operations(), out.merged_by_symmetry(), out.ranked().len()), (0, 0, 2));
    assert_eq!(out.symmetry(), SymmetryKind::None);
}

/// The merge is quadratic, so more than 64 survivors with a symmetry are refused; the cap
/// counts survivors, and without a symmetry there is no cap. Equal scores at byte-identical
/// poses are tie-broken by input index, each tie reported.
#[test]
fn symmetry_candidate_cap_and_ties() {
    let many = |n: usize| vec![cand(I3, O, 0.5); n];
    assert_eq!(
        filter_candidates(&many(65), &rot(2), opts()).unwrap_err(),
        AmbigError::TooManyCandidates { count: 65, max: 64 }
    );
    let out = filter_candidates(&many(64), &rot(2), opts()).unwrap();
    assert_eq!((out.ranked().len(), out.merged_by_symmetry()), (1, 63));
    let mut c = many(64);
    c.push(cand(RX180, O, 0.5));
    let h = PrealignHints { up: Some(UpHint { direction: Z, tolerance: 0.1 }), ..rot(2) };
    assert_eq!(filter_candidates(&c, &h, opts()).unwrap().removed_by_hints(), 1);
    let out = filter_candidates(&many(65), &PrealignHints::default(), opts()).unwrap();
    assert_eq!(out.kind(), AmbigKind::Unique, "equal poses are not distinct");
    assert_eq!(out.ranked().iter().map(|r| r.index).collect::<Vec<_>>(), (0..65).collect::<Vec<_>>());
    assert_eq!(out.ties().len(), 64);
    assert_eq!(out.ties()[0], Tie { first: 0, second: 1, by: TieBreak::InputIndex });
}

/// REQ-003: score descending, ties by canonical pose bytes (with -0.0 read as +0.0).
#[test]
fn ranking_and_tie_breaks() {
    let none = PrealignHints::default();
    let c = [cand(I3, [1.0, 0.0, 0.0], 0.5), cand(I3, O, 0.5), cand(I3, O, 0.7)];
    let out = filter_candidates(&c, &none, opts()).unwrap();
    assert_eq!(out.ranked().iter().map(|r| r.index).collect::<Vec<_>>(), [2, 1, 0]);
    assert_eq!(out.ties(), [Tie { first: 1, second: 0, by: TieBreak::PoseBytes }]);
    // -0.0 and +0.0 scores tie; -0.0 pose entries equal +0.0 ones.
    let c = [cand(I3, [-0.0, 0.0, 0.0], -0.0), cand(I3, O, 0.0)];
    let out = filter_candidates(&c, &none, opts()).unwrap();
    assert_eq!(out.ties(), [Tie { first: 0, second: 1, by: TieBreak::InputIndex }]);
    assert_eq!(out.ranked()[0].candidate.score.to_bits(), 0, "score written as +0.0");
    let json = String::from_utf8(out.canonical_json().unwrap()).unwrap();
    assert!(!json.contains("8000000000000000"), "no -0.0 spelling: {json}");
}

/// Extreme magnitudes: translations near `f64::MAX` are scaled exactly, never overflow and
/// never change a REQ-listed outcome.
#[test]
fn extreme_translations() {
    let m = f64::MAX;
    let far = [cand(I3, [m, 0.0, 0.0], 0.9), cand(I3, [-m, 0.0, 0.0], 0.89)];
    assert_eq!(filter_candidates(&far, &PrealignHints::default(), opts()).unwrap().kind(), AmbigKind::Ambiguous);
    assert_eq!(filter_candidates(&far, &rot(2), opts()).unwrap().merged_by_symmetry(), 0);
    let same = [cand(I3, [m, m, m], 0.9), cand(I3, [m, m, m], 0.5)];
    let out = filter_candidates(&same, &rot(2), opts()).unwrap();
    assert_eq!(out.merged()[0].translation, 0.0);
    // Neighbouring doubles near MAX differ by 2^971 m, below the relative rounding floor
    // (2^-44 of the magnitude), so they count as equal up to rounding.
    let near = [cand(I3, [m, 0.0, 0.0], 0.9), cand(I3, [down(m), 0.0, 0.0], 0.5)];
    let out = filter_candidates(&near, &rot(2), opts()).unwrap();
    assert_eq!(out.merged()[0].translation.to_bits(), f64::from_bits((971 + 1023) << 52).to_bits());
    let mut o = opts();
    o.reference_centre = [-m, 0.0, m];
    assert!(filter_candidates(&far, &rot(2), o).is_ok());
}

#[test]
fn error_codes_and_messages() {
    let cases: [(AmbigError, &str, &str); 10] = [
        (bad_hint("roi", InputReason::Empty), "invalid_hints", "invalid_hints{roi: empty}"),
        (AmbigError::NanInput { index: 3, field: "score" }, "nan_input", "nan_input{candidate 3: score}"),
        (
            AmbigError::InvalidCandidate { index: 1, field: "inlier_fraction" },
            "invalid_candidate",
            "invalid_candidate{candidate 1: inlier_fraction}",
        ),
        (
            AmbigError::InvalidOptions { field: "axis_tol", reason: InputReason::OutOfRange },
            "invalid_options",
            "invalid_options{axis_tol: out_of_range}",
        ),
        (
            AmbigError::NoCandidateMatchesHints { candidates: 5, removed: 5 },
            "no_candidate_matches_hints",
            "no_candidate_matches_hints{candidates: 5, removed: 5}",
        ),
        (AmbigError::TooManyCandidates { count: 65, max: 64 }, "too_many_candidates", "too_many_candidates{65 > 64}"),
        (
            AmbigError::CandidateOutOfRange { index: 9, count: 4 },
            "candidate_out_of_range",
            "candidate_out_of_range{index: 9, count: 4}",
        ),
        (
            AmbigError::Numeric(NumError::Domain { op: "f.sqrt", detail: "argument is negative" }),
            "numeric",
            "numeric: ",
        ),
        (AmbigError::Frame(XformError::ZeroAxis), "frame", "frame: zero_axis"),
        (AmbigError::Internal { reason: "x" }, "internal", "internal: x"),
    ];
    for (e, code, msg) in cases {
        assert_eq!(e.code(), code);
        assert!(e.to_string().starts_with(msg), "{e}");
    }
    let codes: Vec<&str> = [
        InputReason::NotFinite,
        InputReason::ZeroLength,
        InputReason::OutOfRange,
        InputReason::Empty,
        InputReason::DuplicateIndex,
        InputReason::OrderBelowTwo,
        InputReason::OrderTooLarge,
    ]
    .iter()
    .map(|r| r.code())
    .collect();
    assert_eq!(
        codes,
        ["not_finite", "zero_length", "out_of_range", "empty", "duplicate_index", "order_below_two", "order_too_large"]
    );
    assert_eq!(AmbigKind::ChosenByUser.code(), "chosen_by_user");
    assert_eq!(RemovalReason::RotationAxis.code(), "rotation_axis");
    assert_eq!(TieBreak::PoseBytes.code(), "pose_bytes");
    assert_eq!(
        [SymmetryKind::None, SymmetryKind::Rotational(6), SymmetryKind::Mirror].map(|k| (k.code(), k.group_order())),
        [("none", 1), ("rotational", 6), ("mirror", 2)]
    );
}

/// The canonical JSON records what each decision was judged against: every hint kind (an
/// absent hint is `none`, a hint that removed nothing is still written) and the effective
/// tolerances after the floors.
#[test]
fn json_records_hints_and_tolerances() {
    let c = [cand(I3, O, 0.9)];
    let json = |h: &PrealignHints, o: AmbigOptions| {
        String::from_utf8(filter_candidates(&c, h, o).unwrap().canonical_json().unwrap()).unwrap()
    };
    let none = json(&PrealignHints::default(), opts());
    for member in [
        "\"hints\":{\"allowed_axes\":{\"kind\":\"none\"},\"roi\":{\"kind\":\"none\"},\
         \"symmetry\":{\"kind\":\"none\",\"operations\":\"0\",\"order\":\"1\"},\"up\":{\"kind\":\"none\"}}",
        "\"returned\":[\"0\"]",
        "\"ranked\":[{\"index\":\"0\"",
    ] {
        assert!(none.contains(member), "{member} in {none}");
    }
    let h = PrealignHints {
        up: Some(UpHint { direction: [0.0, 0.0, 4.0], tolerance: 0.0 }),
        allowed_rotation_axes: Some(AxisSet { x: true, y: true, z: true }),
        symmetry: Some(Symmetry::Mirror { normal: [0.0, 2.0, 0.0], point: [1.0, 0.0, 0.0] }),
        roi: Some(vec![7, 3, 5]),
    };
    let mut o = opts();
    o.score_rel_tol = 0.0;
    o.pose_rotation_tol = 0.0;
    o.axis_tol = 0.0;
    let some = json(&h, o);
    let floor = format!("{:016x}", ANGLE_FLOOR.to_bits());
    let one = "3ff0000000000000";
    let zero = "0000000000000000";
    for member in [
        "\"allowed_axes\":{\"allowed\":\"xyz\",\"kind\":\"axes\"}".to_owned(),
        "\"roi\":{\"count\":\"3\",\"kind\":\"roi\"}".to_owned(),
        format!(
            "\"symmetry\":{{\"kind\":\"mirror\",\"normal\":[\"{zero}\",\"{one}\",\"{zero}\"],\"operations\":\"1\",\
             \"order\":\"2\",\"point\":[\"{one}\",\"{zero}\",\"{zero}\"]}}"
        ),
        format!("\"up\":{{\"direction\":[\"{zero}\",\"{zero}\",\"{one}\"],\"kind\":\"up\",\"tolerance\":\"{floor}\"}}"),
        format!("\"axis_tol\":\"{floor}\""),
        format!("\"pose_rotation_tol\":\"{floor}\""),
        format!("\"score_rel_tol\":\"{:016x}\"", SCORE_REL_FLOOR.to_bits()),
        "\"translation_scale_exponent\":\"0\"".to_owned(),
    ] {
        assert!(some.contains(&member), "{member} in {some}");
    }
    let out = filter_candidates(&c, &h, o).unwrap();
    let t = out.tolerances();
    assert_eq!((t.up_tol, t.axis_tol, t.pose_rotation_tol), (Some(ANGLE_FLOOR), ANGLE_FLOOR, ANGLE_FLOOR));
    assert_eq!((t.score_rel_tol, t.score_abs_floor), (SCORE_REL_FLOOR, SCORE_ABS_FLOOR));
    assert_eq!((t.translation_floor_rel, t.translation_floor_abs), (TRANSLATION_FLOOR_REL, TRANSLATION_FLOOR_ABS));
    assert_eq!(out.hints().symmetry_axis(), [0.0, 1.0, 0.0]);
    assert_eq!(out.hints().symmetry_point(), [1.0, 0.0, 0.0]);
    assert_eq!(out.hints().roi(), Some(&[3, 5, 7][..]));
    // Translations near f64::MAX record the exact scaling exponent.
    let far = [cand(I3, [f64::MAX, 0.0, 0.0], 0.9)];
    let t = filter_candidates(&far, &PrealignHints::default(), opts()).unwrap().tolerances();
    assert_eq!(t.translation_scale_exponent, 2046 - 1523);
    assert_eq!(filter_candidates(&c, &PrealignHints::default(), opts()).unwrap().tolerances().up_tol, None);
}
