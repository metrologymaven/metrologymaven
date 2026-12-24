//! Spec node TRUST.REPLAY.VALUE: the values that the handlers here write, calculated again by the reader of the
//! verifier with the kernel. The verifier links neither, so the two are held together in this place.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::Arc;

use fid_bus::handler::{EntityId, EntityRef, SettingKey, StateView};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_fit::contract::{AlgorithmId, FitParams, Method, PointsView};
use fid_fit_cmd::{commands, run_fit, run_rejecting, FitCommand, FEATURE_FITTED};
use fid_geo_cmd::given::{create_point_set, point_set_value, POINT_SET_CREATED, POINT_SET_VALUE_KIND};
use fid_project::{Bits, ElementTypeRegistry, Observation, ReplaySource, Tree, TreeEvent, Uuid, V7_RANDOM_BITS};
use fid_project_cmd::tree::TreeState;
use fid_project_cmd::BusView;
use fid_types::Digest;
use fid_vreplay::value::{judge, Answer, Call, Judged, Judgement, Kernel, Reason};

const NS: &str = "0190a3b2-0000-7000-8000-00000000000f";
const POINTS: &str = "0190a3b2-0000-7000-8000-000000000001";
const FEATURE: &str = "0190a3b2-0000-7000-8000-000000000002";
const OTHER: &str = "0190a3b2-0000-7000-8000-000000000003";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn n(x: f64) -> CValue {
    CValue::Num(x)
}

fn list(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| n(*x)).collect())
}

fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

/// The value at a path of names and places.
fn at<'v>(v: &'v mut CValue, path: &str) -> &'v mut CValue {
    path.split('.').fold(v, |v, k| match v {
        CValue::Obj(o) => o.get_mut(k).unwrap_or_else(|| panic!("no {k} in {path}")),
        CValue::Arr(a) => &mut a[k.parse::<usize>().unwrap()],
        _ => panic!("no {k} in {path}"),
    })
}

fn sha(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

fn digest(v: &CValue) -> CValue {
    s(sha(&to_canonical_bytes(v).unwrap()).as_str())
}

fn source() -> ReplaySource {
    let random = Observation::RandomBits(Bits::new(V7_RANDOM_BITS, 7).unwrap());
    ReplaySource::new(vec![Observation::NowMs(1_760_000_000_000), random])
}

struct State {
    tree: TreeState,
    id: EntityId,
    value: CValue,
}

impl StateView for State {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        if *id == self.id {
            return Some(EntityRef { id: &self.id, kind: POINT_SET_VALUE_KIND, body: &self.value });
        }
        self.tree.entity(id)
    }
    fn head(&self) -> fid_canon::Digest {
        self.tree.head()
    }
    fn setting(&self, key: &SettingKey) -> Option<CValue> {
        self.tree.setting(key)
    }
}

/// The event of `geo.create_point_set`, and the state after it.
fn given(points: &[[f64; 3]]) -> (CValue, State) {
    let ns = Uuid::parse(NS).unwrap();
    let mut types = ElementTypeRegistry::new();
    fid_geo_cmd::given::register_types(&mut types).unwrap();
    fid_fit_cmd::register_types(&mut types).unwrap();
    let mut tree = Tree::new(ns, Arc::new(types)).unwrap();
    let zeros = fid_canon::Digest([0; 32]);
    let mut value = point_set_value(points);
    let params = obj(&[("id", s(POINTS)), ("name", s("p")), ("points", at(&mut value, "points").clone())]);
    let empty = TreeState::new(tree.clone(), zeros).unwrap();
    let made = create_point_set(&BusView(&empty), &params, ns, &mut source()).unwrap();
    tree.apply_commit(std::slice::from_ref(&made)).unwrap();
    let CValue::Str(id) = digest(&value) else { panic!() };
    (made.body, State { tree: TreeState::new(tree, zeros).unwrap(), id: EntityId::new(&id).unwrap(), value })
}

fn call_params(more: &[(&str, CValue)]) -> CValue {
    obj(&[&[("element", s(POINTS)), ("id", s(FEATURE)), ("name", s("f"))], more].concat())
}

fn fitted(c: &FitCommand, state: &State, more: &[(&str, CValue)]) -> CValue {
    let made: TreeEvent = run_fit(c, state, &call_params(more), Uuid::parse(NS).unwrap(), &mut source())
        .unwrap_or_else(|e| panic!("{c:?}: {e}"));
    made.body
}

/// A journal in the form of a package: `{header, payload}` on each line, hashed and committed as the journal does.
struct Journal {
    lines: Vec<CValue>,
}

const SALT: &str = "000102030405060708090a0b0c0d0e0f";

fn commitment(value: &CValue) -> CValue {
    let salt: Vec<u8> = (0..16).collect();
    s(sha(&[salt, to_canonical_bytes(value).unwrap()].concat()).as_str())
}

impl Journal {
    fn new() -> Journal {
        Journal { lines: Vec::new() }
    }

    fn add(&mut self, events: &[(&str, &CValue)]) {
        let events = CValue::Arr(events.iter().map(|(t, b)| obj(&[("body", (*b).clone()), ("type", s(t))])).collect());
        let command = obj(&[
            ("algorithms", CValue::Arr(Vec::new())),
            ("args_commit", commitment(&CValue::Null)),
            ("events_commit", commitment(&events)),
            ("outputs", CValue::Arr(Vec::new())),
        ]);
        let header = obj(&[
            ("command", command),
            ("kind", s("command")),
            ("manifests", obj(&[("kernel", digest(&CValue::Null))])),
            ("schema_version", n(2.0)),
            ("seq", s(&self.lines.len().to_string())),
        ]);
        let payload = obj(&[("events", events), ("salts", obj(&[("events", s(SALT))]))]);
        self.lines.push(obj(&[("header", header), ("payload", payload)]));
    }

    /// The point set and one fit of it.
    fn of(points: &CValue, fit: &CValue) -> Journal {
        let mut j = Journal::new();
        j.add(&[(POINT_SET_CREATED, points)]);
        j.add(&[(FEATURE_FITTED, fit)]);
        j
    }

    fn event(&mut self, line: usize) -> &mut CValue {
        at(&mut self.lines[line], "payload.events.0.body")
    }

    /// Makes the digests of a changed value and the commitment of its entry anew, as a forger would.
    fn seal(&mut self, line: usize) {
        let body = self.event(line);
        if let CValue::Obj(value) = at(body, "value") {
            if let Some(params) = value.get("params").map(digest) {
                value.insert("params_digest".into(), params);
            }
        }
        *at(body, "digest") = digest(at(body, "value"));
        let events = at(&mut self.lines[line], "payload.events").clone();
        *at(&mut self.lines[line], "header.command.events_commit") = commitment(&events);
    }

    fn hash(&self, line: usize) -> String {
        let CValue::Str(hash) = digest(at(&mut self.lines[line].clone(), "header")) else { panic!() };
        hash
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            let mut line = line.clone();
            let CValue::Obj(header) = at(&mut line, "header") else { panic!() };
            header.insert("hash".into(), s(&self.hash(i)));
            out.extend(to_canonical_bytes(&line).unwrap());
            out.push(b'\n');
        }
        out
    }

    /// The row of the fit in the second line.
    fn row(&self) -> CValue {
        let mut line = self.lines[1].clone();
        let body = at(&mut line, "payload.events.0.body");
        obj(&[
            ("digest", at(body, "digest").clone()),
            ("element", s(FEATURE)),
            ("entry", s(&self.hash(1))),
            ("stage", at(body, "stage").clone()),
        ])
    }

    fn judged(&self, kernel: &mut dyn Kernel) -> Judgement {
        self.judged_as(&self.row(), kernel)
    }

    fn judged_as(&self, row: &CValue, kernel: &mut dyn Kernel) -> Judgement {
        let rows = to_canonical_bytes(&CValue::Arr(vec![row.clone()])).unwrap();
        judge(&rows, &self.bytes(), kernel).unwrap()
    }
}

/// The kernel of this build.
#[derive(Default)]
struct Native {
    calls: Vec<Call>,
}

impl Kernel for Native {
    fn output(&mut self, call: &Call) -> Result<Vec<u8>, Reason> {
        self.calls.push(call.clone());
        let digest = fid_kci::kci::sha256::sha256_digest(&call.input);
        let asked = fid_kci::KernelCall {
            algorithm: AlgorithmId::parse(&call.algorithm).unwrap(),
            params: call.params.clone(),
            seed: call.seed,
            inputs: vec![(call.input.clone(), digest)],
        };
        fid_kci::evaluate(&fid_kernel::table().unwrap(), &asked)
            .map(|r| r.output().to_vec())
            .map_err(|e| Reason::Kernel(e.to_string()))
    }
}

fn one(j: Judgement) -> Judged {
    assert_eq!(j.values.len(), 1);
    j.values.into_iter().next().unwrap()
}

/// Points of a shape with some noise, always the same.
fn shape(kind: &str) -> Vec<[f64; 3]> {
    let mut seed = 7u64;
    let mut noise = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as f64 / f64::from(1u32 << 31) - 0.5) * 1e-5
    };
    (0..60)
        .map(|i| {
            let (a, t) =
                (f64::from(i % 12) * std::f64::consts::FRAC_PI_6 + f64::from(i) * 0.01, f64::from(i / 12) * 0.01);
            let (c, d) = (a.cos(), a.sin());
            let p = match kind {
                "point" => [0.01, 0.02, 0.03],
                "line2" | "line3" => [f64::from(i) * 0.001, f64::from(i) * 0.0005, 0.002],
                "plane" => [f64::from(i % 12) * 0.01, t, 0.001],
                "circle2" | "circle3" => [0.02 * c + 0.1, 0.02 * d, 0.0],
                "ellipse" => [0.03 * c + 0.1, 0.02 * d, 0.0],
                "sphere" => {
                    let e = (f64::from(i / 12) - 2.0) * 0.5;
                    [0.02 * c * e.cos() + 0.1, 0.02 * d * e.cos(), 0.02 * e.sin()]
                }
                "cylinder" => [0.02 * c + 0.1, 0.02 * d, t],
                "cone" => [(0.02 + 0.3 * t) * c, (0.02 + 0.3 * t) * d, t],
                "torus" => {
                    let e = f64::from(i / 12) * 1.25;
                    let r = 0.03 + 0.005 * e.cos();
                    [r * c, r * d, 0.005 * e.sin()]
                }
                // Focal length 25 mm.
                "paraboloid" => {
                    let r = 0.01 + 0.4 * t;
                    [r * c, r * d, r * r / 0.1]
                }
                other => panic!("{other}"),
            };
            let flat = matches!(kind, "circle2" | "line2" | "ellipse");
            [p[0] + noise(), p[1] + noise(), p[2] + if flat { 0.0 } else { noise() }]
        })
        .collect()
}

fn cylinder() -> Journal {
    let (points, state) = given(&shape("cylinder"));
    let c = commands().find(|c| c.primitive.slug() == "cylinder" && c.method == Method::LeastSquares).unwrap();
    Journal::of(&points, &fitted(c, &state, &[]))
}

fn cannot(j: &Judged) -> &Reason {
    match &j.answer {
        Answer::Cannot(r) => r,
        other => panic!("{other:?}"),
    }
}

/// A torus with a given radius, a paraboloid with a given focal length, axis or limit and a cone with a given angle are no call of the kernel.
#[test]
fn a_given_radius_focal_length_or_angle_is_more_than_a_call() {
    let of = |kind: &str, method| commands().find(|c| c.primitive.slug() == kind && c.method == method).unwrap();
    for (kind, name, value, at) in [
        ("torus", "major_r", n(0.03), "params.radii.major_r"),
        ("torus", "minor_r", n(0.005), "params.radii.minor_r"),
        ("paraboloid", "focal", n(0.025), "params.dish.focal"),
        ("paraboloid", "axis", list(&[0.0, 0.0, 1.0]), "params.dish.axis"),
        ("paraboloid", "focal_cond_limit", n(0.1), "params.dish.focal_cond_limit"),
        ("cone", "half_angle", n(0.3_f64.atan()), "params.half_angle"),
    ] {
        let method = if kind == "cone" { Method::MinimumZone } else { Method::LeastSquares };
        let (points, state) = given(&shape(kind));
        let j = Journal::of(&points, &fitted(of(kind, method), &state, &[(name, value)]));
        let mut kernel = Native::default();
        let got = one(j.judged(&mut kernel));
        assert!(matches!(cannot(&got), Reason::MoreThanACall(what) if what == at), "{name}: {:?}", got.answer);
        assert!(kernel.calls.is_empty(), "{name}");
    }
}

/// AC-1: every fit that is a command and in the table of the kernel, plain and with the constraints it takes.
#[test]
fn ac1_every_value_is_calculated_again() {
    let table: BTreeSet<String> = fid_kernel::table().unwrap().ids().iter().map(ToString::to_string).collect();
    let mut seen = BTreeSet::new();
    for c in commands() {
        let id = format!("fit.{}.{}@1.0.0", c.primitive.slug(), c.method.slug());
        if !table.contains(&id) || matches!(c.primitive.slug(), "slot" | "rectangle") {
            continue;
        }
        let kind = c.primitive.slug();
        let (points, state) = given(&shape(kind));
        let plane = [("plane_normal", list(&[0.0, 0.0, 1.0])), ("plane_point", list(&[0.05, 0.0, -0.0]))];
        let plane = if c.plane { &plane[..] } else { &[] };
        let mut calls = vec![plane.to_vec()];
        if c.radius {
            calls.push([plane, &[("radius", n(0.0201))]].concat());
        }
        if c.direction && kind != "line2" {
            let d =
                if kind == "line3" { [0.894_427_190_999_915_9, 0.447_213_595_499_957_9, 0.0] } else { [0.0, 0.0, 1.0] };
            calls.push([plane, &[("direction", list(&d))]].concat());
        }
        for more in calls {
            let j = Journal::of(&points, &fitted(c, &state, &more));
            let mut kernel = Native::default();
            let judgement = j.judged(&mut kernel);
            assert_eq!((judgement.until.map(|h| h.to_string()), judgement.unread), (Some(j.hash(1)), 0));
            let got = one(judgement);
            assert!(matches!(&got.answer, Answer::Same { .. }), "{id} {more:?}: {:?}", got.answer);
            assert_eq!((got.later, kernel.calls.len()), (None, 1));
            assert_eq!(kernel.calls[0].algorithm, id);
            seen.insert(id.clone());
        }
    }
    let outlines = ["fit.rectangle.ls@1.0.0", "fit.slot.ls@1.0.0"].map(String::from);
    let missing: Vec<_> =
        table.iter().filter(|id| id.starts_with("fit.") && !seen.contains(*id) && !outlines.contains(id)).collect();
    assert!(missing.is_empty(), "{missing:?}");
    assert!(seen.len() >= 18, "{seen:?}");
}

/// REQ-008: what the kernel's output does not have is named.
#[test]
fn members_that_are_not_calculated_again_are_named() {
    let (points, state) = given(&shape("circle2"));
    let c = commands().find(|c| c.primitive.slug() == "circle2" && c.method == Method::LeastSquares).unwrap();
    let j = Journal::of(&points, &fitted(c, &state, &[("plane_normal", list(&[0.0, 0.0, 1.0]))]));
    let Answer::Same { unchecked } = one(j.judged(&mut Native::default())).answer else { panic!() };
    assert_eq!(unchecked, ["frame", "off_plane", "optimum", "rules"]);
}

/// AC-2: the inputs are those that the kernel's own writers give, byte for byte.
#[test]
fn ac2_the_inputs_are_those_of_the_kernel() {
    let points =
        [[-0.0, 0.0, 1e-300], [0.1, -0.2, 0.3], [1e6, -1e6, 1.5e-9], [1.0 / 3.0, 2.0 / 3.0, f64::MIN_POSITIVE]];
    let mut j = cylinder();
    *at(j.event(0), "value") = point_set_value(&points);
    j.seal(0);
    *at(j.event(1), "value.input.digest") = digest(&point_set_value(&points));
    *at(j.event(1), "value.params.constraints") = parse(
        br#"{"direction":[0,0.6,0.8],"plane":{"normal":[1,0,0],"point":[0.1,-0.30000000000000004,1e-7]},"radius":0.0125}"#,
    )
    .unwrap();
    *at(j.event(1), "value.params.nlls.max_iter") = n(500.0);
    j.seal(1);

    struct Listen(Option<Call>);
    impl Kernel for Listen {
        fn output(&mut self, call: &Call) -> Result<Vec<u8>, Reason> {
            self.0 = Some(call.clone());
            Err(Reason::Kernel("not asked".into()))
        }
    }
    let mut kernel = Listen(None);
    let got = one(j.judged(&mut kernel));
    assert_eq!(*cannot(&got), Reason::Kernel("not asked".into()));
    let call = kernel.0.unwrap();
    let flat: Vec<f64> = points.iter().flatten().copied().collect();
    assert_eq!(call.input, fid_kernel::points::encode(&PointsView::new(&flat, None).unwrap()).unwrap());
    let read = fid_kernel::params::decode(&call.params, Method::LeastSquares).unwrap();
    assert_eq!(fid_kernel::params::encode(&read).unwrap(), call.params);
    let mut p = FitParams::new(Method::LeastSquares);
    p.nlls.max_iter = 500;
    p.constraints = read.constraints.clone();
    assert_eq!(read, p, "the defaults of the fit");
    assert_eq!(read.constraints.len(), 3);
    assert!(format!("{:?}", read.constraints).contains("-0.30000000000000004"));
}

/// AC-3: one number changed, and everything made anew that a forger can make anew.
#[test]
fn ac3_a_changed_number_is_found_and_named() {
    let next = |v: &mut CValue| {
        let CValue::Num(x) = v else { panic!("{v:?}") };
        *x = f64::from_bits(x.to_bits() ^ 1);
    };
    for (path, says) in [
        ("feature.r", "feature.r"),
        ("feature.p.1", "feature.p[1]"),
        ("residuals.17", "residuals[17]"),
        ("stats.rms", "stats.rms"),
        ("diagnostics.cond", "diagnostics.cond"),
    ] {
        let mut j = cylinder();
        next(at(j.event(1), &format!("value.{path}")));
        j.seal(1);
        assert_eq!(one(j.judged(&mut Native::default())).answer, Answer::Other { what: says.into() }, "{path}");
    }
    // Another count, another reason to stop, one residual less.
    let mut j = cylinder();
    *at(j.event(1), "value.stats.n") = n(59.0);
    j.seal(1);
    assert_eq!(one(j.judged(&mut Native::default())).answer, Answer::Other { what: "stats.n".into() });
    let mut j = cylinder();
    let CValue::Arr(r) = at(j.event(1), "value.residuals") else { panic!() };
    r.pop();
    j.seal(1);
    assert_eq!(one(j.judged(&mut Native::default())).answer, Answer::Other { what: "residuals".into() });
    // A parameter: the kernel then calculates something else, or refuses.
    let mut j = cylinder();
    *at(j.event(1), "value.params.constraints") = obj(&[("radius", n(0.021))]);
    j.seal(1);
    assert!(matches!(one(j.judged(&mut Native::default())).answer, Answer::Other { .. }));
    // Only the digest of the output.
    let mut j = cylinder();
    *at(j.event(1), "value.output_digest") = digest(&CValue::Null);
    j.seal(1);
    assert_eq!(one(j.judged(&mut Native::default())).answer, Answer::Other { what: "output_digest".into() });
    // A point: the digest in the fit no longer fits.
    let mut j = cylinder();
    next(at(j.event(0), "value.points.3.0"));
    j.seal(0);
    let mut kernel = Native::default();
    assert_eq!(
        one(j.judged(&mut kernel)).answer,
        Answer::Contradiction { what: "input: these are other points".into() }
    );
    assert!(kernel.calls.is_empty());
}

/// AC-4: rows and inputs that point elsewhere. The kernel is not asked.
#[test]
fn ac4_what_does_not_fit_together() {
    let j = cylinder();
    let row = j.row();
    let with = |key: &str, v: CValue| {
        let mut row = row.clone();
        *at(&mut row, key) = v;
        row
    };
    let absent = "entry: it does not make this value";
    for (row, says) in [
        (with("element", s(OTHER)), absent),
        (with("stage", s(OTHER)), absent),
        (with("entry", s(&j.hash(0))), absent),
        (with("digest", digest(&CValue::Null)), "digest"),
    ] {
        let mut kernel = Native::default();
        let got = one(j.judged_as(&row, &mut kernel));
        assert_eq!(got.answer, Answer::Contradiction { what: says.into() });
        assert!(kernel.calls.is_empty());
    }
    let nowhere = one(j.judged_as(&with("entry", digest(&CValue::Null)), &mut Native::default()));
    assert_eq!(*cannot(&nowhere), Reason::EntryMissing);

    let quiet = |j: &Journal| {
        let mut kernel = Native::default();
        let got = one(j.judged(&mut kernel));
        assert!(kernel.calls.is_empty());
        got.answer
    };
    // A point set that is not there, and one that comes later.
    let mut k = cylinder();
    *at(k.event(1), "value.input.element") = s(OTHER);
    k.seal(1);
    assert_eq!(quiet(&k), Answer::Cannot(Reason::PointsMissing));
    let mut later = k.event(0).clone();
    *at(&mut later, "id") = s(OTHER);
    k.add(&[(POINT_SET_CREATED, &later)]);
    assert_eq!(quiet(&k), Answer::Contradiction { what: "input: the points were made later".into() });
    // A digest of the parameters that is not theirs.
    let mut k = cylinder();
    k.seal(1);
    *at(k.event(1), "value.params_digest") = digest(&CValue::Null);
    *at(k.event(1), "digest") = digest(at(k.event(1), "value"));
    let events = at(&mut k.lines[1], "payload.events").clone();
    *at(&mut k.lines[1], "header.command.events_commit") = commitment(&events);
    assert_eq!(quiet(&k), Answer::Contradiction { what: "params_digest".into() });
}

/// AC-5: events that are not those of the commitment say nothing, and those of the points neither.
#[test]
fn ac5_events_without_their_commitment() {
    let mut j = cylinder();
    let row = j.row();
    *at(j.event(1), "value.feature.r") = n(0.5);
    let mut kernel = Native::default();
    let judgement = j.judged_as(&row, &mut kernel);
    assert_eq!(judgement.unread, 1);
    assert_eq!(*cannot(&one(judgement)), Reason::EventsUnread);
    let mut j = cylinder();
    let CValue::Obj(line) = &mut j.lines[0] else { panic!() };
    line.remove("payload");
    let judgement = j.judged(&mut kernel);
    assert_eq!(judgement.unread, 1);
    assert_eq!(*cannot(&one(judgement)), Reason::PointsMissing);
    assert!(kernel.calls.is_empty());
}

/// AC-6: a later value is named; another name, another stage and the same value again are none.
#[test]
fn ac6_a_later_value() {
    let mut j = cylinder();
    let (stage, value) = (at(j.event(1), "stage").clone(), at(j.event(1), "digest").clone());
    let set = |stage: &CValue, digest: CValue| {
        obj(&[("digest", digest), ("element", s(FEATURE)), ("stage", stage.clone()), ("state", s("current"))])
    };
    j.add(&[("Renamed", &obj(&[("id", s(FEATURE)), ("name", s("g"))]))]);
    j.add(&[("ElementSlotSet", &set(&s(OTHER), digest(&CValue::Null)))]);
    assert_eq!(one(j.judged(&mut Native::default())).later, None);
    j.add(&[("ElementSlotSet", &set(&stage, digest(&CValue::Null)))]);
    let got = one(j.judged(&mut Native::default()));
    assert_eq!(got.later.map(|h| h.to_string()), Some(j.hash(4)));
    assert!(matches!(got.answer, Answer::Same { .. }), "the old value is what the kernel calculated");
    j.add(&[("ElementSlotSet", &set(&stage, value))]);
    let judgement = j.judged(&mut Native::default());
    assert_eq!(judgement.until.map(|h| h.to_string()), Some(j.hash(5)));
    assert_eq!(one(judgement).later, None);
}

/// AC-7: settings outside of one call, and members that nobody here knows.
#[test]
fn ac7_more_than_a_call_and_a_newer_form() {
    let (points, state) = given(&shape("cylinder"));
    let policy = [("fit", s("fit.cylinder.ls")), ("policy", s("nsigma")), ("k", n(3.0)), ("max_iterations", n(10.0))];
    let made = run_rejecting(&state, &call_params(&policy), Uuid::parse(NS).unwrap(), &mut source(), &|| false);
    let mut kernel = Native::default();
    if let Ok(Some(made)) = made {
        let got = one(Journal::of(&points, &made.body).judged(&mut kernel));
        assert_eq!(*cannot(&got), Reason::MoreThanACall("rejection".into()));
    } else {
        panic!("{made:?}");
    }
    let trust = commands().find(|c| c.primitive.slug() == "cylinder" && c.method == Method::MaximumInscribed).unwrap();
    let got = one(Journal::of(&points, &fitted(trust, &state, &[("tr_fraction", n(0.5))])).judged(&mut kernel));
    assert_eq!(*cannot(&got), Reason::MoreThanACall("params.trust_region".into()));
    // The kernel takes it in one call by now; only this module does not.
    let not_yet = "This version of the program cannot calculate this kind of fit again.";
    assert_eq!(cannot(&got).sentence(), not_yet);
    for what in ["tangent", "params.tangent"] {
        assert_eq!(Reason::MoreThanACall(what.into()).sentence(), not_yet);
    }
    assert_ne!(Reason::MoreThanACall("rejection".into()).sentence(), not_yet);
    for (at_, key) in [("value", "zeta"), ("value.params", "zeta"), ("value.params.nlls", "zeta")] {
        let mut j = cylinder();
        let CValue::Obj(o) = at(j.event(1), at_) else { panic!() };
        o.insert(key.into(), n(1.0));
        j.seal(1);
        let got = one(j.judged(&mut kernel));
        assert!(matches!(cannot(&got), Reason::NewerForm(k) if k.ends_with("zeta")), "{at_}: {got:?}");
    }
    assert!(kernel.calls.is_empty());
}

/// AC-8, and the time: what the kernel does not answer is no accusation.
#[test]
fn ac8_no_answer_of_the_kernel() {
    let mut j = cylinder();
    *at(j.event(1), "value.params.thresholds.min_coverage") = n(7.0);
    j.seal(1);
    let got = one(j.judged(&mut Native::default()));
    assert!(matches!(cannot(&got), Reason::Kernel(why) if !why.is_empty()), "{got:?}");
    struct Noise;
    impl Kernel for Noise {
        fn output(&mut self, _: &Call) -> Result<Vec<u8>, Reason> {
            Ok(b"{}".to_vec())
        }
    }
    assert!(matches!(cannot(&one(cylinder().judged(&mut Noise))), Reason::Kernel(_)));
    struct Tired;
    impl Kernel for Tired {
        fn output(&mut self, _: &Call) -> Result<Vec<u8>, Reason> {
            panic!("asked although the time is over")
        }
        fn over(&self) -> bool {
            true
        }
    }
    assert_eq!(*cannot(&one(cylinder().judged(&mut Tired))), Reason::Late);
}

/// REQ-009: rows in another form refuse the package.
#[test]
fn malformed_rows_refuse_the_package() {
    let j = cylinder();
    let row = j.row();
    let twice = CValue::Arr(vec![row.clone(), row.clone()]);
    let mut more = row.clone();
    if let CValue::Obj(o) = &mut more {
        o.insert("value".into(), n(1.0));
    }
    let mut id = row.clone();
    *at(&mut id, "element") = s("f");
    let ok = to_canonical_bytes(&CValue::Arr(vec![row.clone()])).unwrap();
    let spaced = [b" ".as_slice(), &ok].concat();
    for (bytes, reason) in [
        (to_canonical_bytes(&twice).unwrap(), "order"),
        (to_canonical_bytes(&CValue::Arr(vec![more])).unwrap(), "shape"),
        (to_canonical_bytes(&CValue::Arr(vec![id])).unwrap(), "shape"),
        (to_canonical_bytes(&row).unwrap(), "shape"),
        (spaced, "non_canonical"),
        (b"[".to_vec(), "json"),
    ] {
        let e = judge(&bytes, &j.bytes(), &mut Native::default()).unwrap_err();
        assert_eq!((e.code(), e.reason()), ("pkg.malformed", Some(reason)), "{e}");
    }
}
