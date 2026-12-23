//! Alignment on a real project, from the commands a person types to the recovered pose. Expected poses
//! are planted here, never taken from a run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    unit::Normalised,
    validate::{Compiled, Hooks, RefLookup},
};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_cli::{
    args::{Args, HandleReader},
    dispatch::Dispatch,
    gate::PreSend,
    target, ExitCode,
};
use fid_compose::{workspace_tree, Composition, HostConnector, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{
    jobs::{InstantClock, SystemKeySource},
    Envelope, Outcome,
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    time::Duration,
};

type P3 = [f64; 3];

fn s(t: &str) -> V {
    V::Str(t.into())
}
fn point(p: P3) -> V {
    V::Arr(p.into_iter().map(V::Num).collect())
}
fn rows(points: &[P3]) -> V {
    V::Arr(points.iter().map(|p| point(*p)).collect())
}
thread_local! {
    /// The project this test has open. A typed command opens it itself, so it is closed before one.
    static OPEN: RefCell<Option<(PathBuf, Track)>> = const { RefCell::new(None) };
}
fn close() {
    OPEN.take();
}
fn call(base: &Path, command: &str, params: &[(&str, V)]) -> Envelope {
    OPEN.with_borrow_mut(|open| {
        if open.as_ref().is_none_or(|(at, _)| at != base) {
            let mut h = host(plain_host(), PortKind::Cli, both(base));
            h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
            *open = Some((base.to_path_buf(), tracker(h.into_transport())));
        }
        send(&mut open.as_mut().unwrap().1, command, obj(params))
    })
}
struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &V) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantity literals")))
    }

    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}
/// `result`, when it is what the registry says about the results of `command`. The next step of a program and an AI
/// client know only that, so what every call gives has to be promised there.
fn as_promised(command: &str, result: V) -> V {
    let defs = fid_align::command_defs().unwrap().into_iter().chain(fid_align::workspace::command_defs().unwrap());
    let Some(def) = defs.into_iter().find(|d| format!("{}@{}", d.id, d.major) == command) else { return result };
    let schema = Compiled::compile(&def.result_schema).unwrap();
    schema.evaluate(&result, &NoHooks).unwrap_or_else(|e| panic!("{command}: {e:?} in {result:?}"));
    result
}
fn done(base: &Path, command: &str, params: &[(&str, V)]) -> V {
    let env = call(base, command, params);
    assert!(matches!(env.outcome, Outcome::Committed | Outcome::Computed), "{command}: {env:?}");
    as_promised(command, env.result.unwrap())
}
/// A refusal that shows `code` and adds nothing to the journal.
fn refused(base: &Path, command: &str, params: &[(&str, V)], code: &str) {
    let before = journal_headers(&base.join("p")).len();
    let env = call(base, command, params);
    assert!(env.error.is_some() && format!("{env:?}").contains(code), "{code}: {env:?}");
    // In words, and not only a code or an ID.
    assert!(env.error.as_ref().unwrap().message.split_whitespace().count() > 7, "{env:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);
}
/// The project in the root `work`, files to import in the root `src`.
fn both(base: &Path) -> Roots {
    let root =
        |dir: &Path, id: &str, kind: &str| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    Roots::from_value(&V::Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")])).unwrap()
}
struct NoFiles;
impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files".into())
    }
}
/// `fid <args>` as a person types it.
fn typed(base: &Path, argv: &[&str]) -> (ExitCode, Envelope) {
    typed_in(host(plain_host(), PortKind::Cli, both(base)), argv)
}
/// The same with a host that confirms the person at the keyboard.
fn typed_by_person(base: &Path, argv: &[&str]) -> (ExitCode, Envelope) {
    typed_in(host(confirming_host(), PortKind::Cli, both(base)), &[argv, &["--confirm-human"]].concat())
}
fn typed_in(host: fid_compose::InProcessHost, argv: &[&str]) -> (ExitCode, Envelope) {
    typed_with(host, argv, "")
}
fn typed_with(host: fid_compose::InProcessHost, argv: &[&str], input: &str) -> (ExitCode, Envelope) {
    close();
    let argv: Vec<String> =
        argv.iter().chain(&["--project", "root:work/p", "--json"]).map(|a| (*a).to_string()).collect();
    let tree = workspace_tree().unwrap();
    let mut args = Args { stdin: &mut input.as_bytes(), handles: &mut NoFiles };
    let timeout = Duration::from_secs(60);
    let d = Dispatch { tree: &tree, version: "0.0.1", args: &mut args, gate: &PreSend, timeout };
    let (mut out, mut err) = (vec![], vec![]);
    let connector = Box::new(HostConnector::new(host).unwrap());
    let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
    let exit = target::run(d, &argv, None, connector, clock, keys, &mut (), &mut out, &mut err);
    let shown = String::from_utf8_lossy(&err).to_string();
    (exit, Envelope::decode(out.strip_suffix(b"\n").unwrap_or_else(|| panic!("{shown}"))).unwrap())
}
/// What a typed command gives when it succeeds.
fn ran(base: &Path, argv: &[&str]) -> V {
    let (exit, env) = typed(base, argv);
    assert_eq!(exit, ExitCode::Success, "{:?} {:?}", env.error, argv);
    let result = env.result.unwrap();
    if argv.contains(&"--dry-run") {
        return result;
    }
    as_promised(&format!("{}@1", argv[..2].join(".").replace('-', "_")), result)
}

fn at<'a>(v: &'a V, path: &[&str]) -> &'a V {
    let get = |v: &'a V, k: &str| if let V::Obj(o) = v { o.get(k) } else { None };
    path.iter().fold(v, |v, k| get(v, k).unwrap_or_else(|| panic!("no {k} in {v:?}")))
}
fn num(v: &V) -> f64 {
    if let V::Num(x) = v {
        *x
    } else {
        panic!("{v:?}")
    }
}
fn arr(v: &V) -> &[V] {
    if let V::Arr(a) = v {
        a
    } else {
        panic!("{v:?}")
    }
}

/// A pose as rows and a translation.
#[derive(Clone, Copy)]
struct Pose([P3; 3], P3);
impl Pose {
    /// Rotation by `angle` about the unit vector along `axis` (Rodrigues), then the translation.
    fn new(axis: P3, angle: f64, t: P3) -> Pose {
        let n = axis.iter().map(|x| x * x).sum::<f64>().sqrt();
        let [x, y, z] = axis.map(|v| v / n);
        let (s, c) = angle.sin_cos();
        let k = 1.0 - c;
        Pose(
            [
                [c + x * x * k, x * y * k - z * s, x * z * k + y * s],
                [y * x * k + z * s, c + y * y * k, y * z * k - x * s],
                [z * x * k - y * s, z * y * k + x * s, c + z * z * k],
            ],
            t,
        )
    }
    fn of(result: &V) -> Pose {
        // Some commands write the bits of a number.
        let either = |v: &V| if matches!(v, V::Str(_)) { f64_of(v) } else { num(v) };
        let row = |v: &V| -> P3 { arr(v).iter().map(either).collect::<Vec<_>>().try_into().unwrap() };
        let r: Vec<P3> = arr(at(result, &["transform", "r"])).iter().map(row).collect();
        Pose(r.try_into().unwrap(), row(at(result, &["transform", "t"])))
    }
    fn apply(&self, p: P3) -> P3 {
        std::array::from_fn(|i| (0..3).map(|k| self.0[i][k] * p[k]).sum::<f64>() + self.1[i])
    }
}
/// The largest distance by which `got` takes a displaced point past its true place.
fn miss(got: &Pose, moved: &Pose, points: &[P3]) -> f64 {
    points
        .iter()
        .map(|p| {
            let q = got.apply(moved.apply(*p));
            (0..3).map(|k| (q[k] - p[k]).powi(2)).sum::<f64>().sqrt()
        })
        .fold(0.0, f64::max)
}

/// A wedge in millimetres, without a symmetry: a block whose top slopes in both directions.
const CORNERS: [P3; 8] = [
    [0., 0., 0.],
    [120., 0., 0.],
    [120., 70., 0.],
    [0., 70., 0.],
    [0., 0., 30.],
    [120., 0., 45.],
    [110., 65., 60.],
    [5., 70., 38.],
];
/// Outward triangles.
const FACES: [[usize; 3]; 12] = [
    [0, 2, 1],
    [0, 3, 2],
    [4, 5, 6],
    [4, 6, 7],
    [0, 1, 5],
    [0, 5, 4],
    [1, 2, 6],
    [1, 6, 5],
    [2, 3, 7],
    [2, 7, 6],
    [3, 0, 4],
    [3, 4, 7],
];
fn corner(i: usize) -> P3 {
    CORNERS[i].map(|x| x * 1e-3)
}
/// Points inside of every triangle, `n (n - 1) / 2` each, in metres.
fn scan(n: usize) -> Vec<P3> {
    let mut out = Vec::new();
    for [a, b, c] in FACES {
        let (a, b, c) = (corner(a), corner(b), corner(c));
        for i in 1..n {
            for j in 1..=(n - i) {
                let (u, v) = (i as f64 / (n + 1) as f64, j as f64 / (n + 1) as f64);
                out.push(std::array::from_fn(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k])));
            }
        }
    }
    out
}

/// A project with the wedge imported from a 3MF file, as the element `wedge`: an object without a name gets that of its file.
fn project(name: &str) -> PathBuf {
    project_of(name, "wedge.3mf")
}
fn project_of(name: &str, file: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/bfit/icp").join(file);
    std::fs::copy(file, base.join("in/wedge.3mf")).unwrap();
    done(&base, "import.mesh_3mf@1", &[("source", s("root:src/wedge.3mf"))]);
    base
}
const REFERENCE: &str = "wedge";

fn given(base: &Path, name: &str, points: &[P3]) -> String {
    text_at(&done(base, "geo.create_point_set@1", &[("name", s(name)), ("points", rows(points))]), &["element"])
        .unwrap()
}
fn mm(p: P3) -> String {
    let [x, y, z] = p.map(|x| x * 1e3);
    format!("[{{\"value\":\"{x:.3}\",\"unit\":\"mm\"}},{{\"value\":\"{y:.3}\",\"unit\":\"mm\"}},{{\"value\":\"{z:.3}\",\"unit\":\"mm\"}}]")
}

/// The way of a person with a scan that lies anywhere: pick four corners by eye, then fit all points.
/// Every call opens the project again, so each step stands on the journal alone.
#[test]
fn a_displaced_scan_is_recovered_from_the_command_line() {
    let base = project("align-e2e");
    let truth = scan(9);
    let moved = Pose::new([1.0, 2.0, -0.5], 2.2, [0.31, -0.12, 0.44]);
    given(&base, "scan", &truth.iter().map(|p| moved.apply(*p)).collect::<Vec<_>>());

    // Rounded to a millimetre, as a picked point is.
    let picked = |i: usize| moved.apply(corner(i)).map(|x| (x * 1e3).round() * 1e-3);
    let pairs: Vec<String> = [0, 1, 2, 6]
        .iter()
        .map(|&i| format!("{{\"measured\":{},\"reference\":{}}}", mm(picked(i)), mm(corner(i))))
        .collect();
    let mut argv = vec!["align", "run-pick-pairs", "--preset", "quick"];
    for p in &pairs {
        argv.extend(["--pairs", p]);
    }
    let rough = ran(&base, &argv);
    assert_eq!(at(&rough, &["coarse"]), &V::Bool(true));
    let start = Pose::of(&rough);
    let off = miss(&start, &moved, &truth);
    assert!(off > 1e-5 && off < 3e-3, "{off}");

    let rough_id = text_at(&rough, &["alignment"]).unwrap();
    let fit = ["align", "run-bestfit", "--measured", "scan", "--reference", REFERENCE, "--metric", "point_to_plane"];
    let fine = ran(&base, &[&fit[..], &["--parent", &rough_id]].concat());
    assert_eq!(text_at(&fine, &["status"]).as_deref(), Some("ok"), "{fine:?}");
    assert_eq!(num(at(&fine, &["n_used"])), truth.len() as f64);
    // The stored transform is relative to the rough alignment.
    let local = Pose::of(&fine);
    let whole = |p: P3| start.apply(local.apply(p));
    for p in &truth {
        let q = whole(moved.apply(*p));
        assert!((0..3).all(|k| (q[k] - p[k]).abs() < 1e-9), "{q:?} {p:?}");
    }

    // What the project tells about it after it was closed.
    let id = text_at(&fine, &["alignment"]).unwrap();
    let listed = ran(&base, &["align", "list-alignments"]);
    assert_eq!(arr(&listed).len(), 2);
    let stored = ran(&base, &["align", "get-alignment", "--id", &id]);
    assert_eq!(text_at(&stored, &["parent", "id"]).as_ref(), Some(&rough_id));
    assert_eq!(text_at(&stored, &["provenance", "kind"]).as_deref(), Some("script"));
    assert_eq!(text_at(&stored, &["provenance", "state"]), None, "nothing waits for a person");
    let read = ran(&base, &["align", "get-residuals", "--alignment", &id, "--summary-only", "true"]);
    assert_eq!(num(at(&read, &["summary", "n_used"])), truth.len() as f64);
    assert!(num(at(&read, &["summary", "max_abs", "value"])) < 1e-9);
    let read = ran(&base, &["align", "get-diagnostics", "--alignment", &id]);
    assert_eq!(text_at(&read, &["alignment"]).as_ref(), Some(&id), "{read:?}");
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// Classic 3-2-1 on fitted features that are named as a person named them, then a second one below it.
#[test]
fn a_321_on_fitted_features_and_its_place_in_the_hierarchy() {
    let base = temp_dir("align-321");
    new_project(&base);
    let moved = Pose::new([0.3, -1.0, 0.8], 0.7, [1.5, -0.25, 0.75]);
    // The bottom z = 0 seen from above, the front y = 0 and one point of the end x = 0.
    let bottom = [[0.01, 0.01, 0.], [0.1, 0.01, 0.], [0.1, 0.06, 0.], [0.02, 0.05, 0.]].map(|p| moved.apply(p));
    let edge = [[0.01, 0., 0.01], [0.05, 0., 0.01], [0.11, 0., 0.01]].map(|p| moved.apply(p));
    let end = moved.apply([0., 0.03, 0.01]);
    given(&base, "end", &[end]);
    for (kind, points, name) in [("plane", &bottom[..], "Bottom"), ("line3", &edge[..], "Edge")] {
        let id = given(&base, &format!("{name} points"), points);
        done(&base, &format!("fit.ls_{kind}@1"), &[("element", s(&id)), ("name", s(name))]);
    }
    let argv = ["align", "run-321", "--primary", "Bottom", "--secondary", "Edge", "--tertiary", "end"];
    let made = ran(&base, &argv);
    let pose = Pose::of(&made);
    for p in &bottom {
        assert!(pose.apply(*p)[2].abs() < 1e-12, "{:?}", pose.apply(*p));
    }
    for p in &edge {
        assert!(pose.apply(*p)[1].abs() < 1e-12, "{:?}", pose.apply(*p));
    }
    assert!(pose.apply(end)[0].abs() < 1e-12);
    let id = text_at(&made, &["alignment"]).unwrap();
    let stored = done(&base, "align.get_alignment@1", &[("id", s(&id))]);
    assert_eq!(arr(at(&stored, &["inputs"])).len(), 3, "a 3-2-1 depends on its features");

    refused(&base, "align.run_321@1", &features(["Bottom", "Edge", "nobody"]), "element_not_found");
    refused(&base, "align.run_321@1", &features(["Bottom", "Edge", "Edge points"]), "element_unsupported");
    refused(&base, "align.run_321@1", &features(["Bottom", "Bottom", "end"]), "secondary_parallel_to_primary");

    // The same features below a known transform; then moved to the root.
    let matrix = "1,0,0,250,0,1,0,0,0,0,1,-40,0,0,0,1";
    let argv = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
    let known = ran(&base, &[&argv[..], &["--direction", "data_to_reference", "--matrix", matrix]].concat());
    assert_eq!(Pose::of(&known).1, [0.25, 0.0, -0.04]);
    assert_eq!(arr(at(&known, &["conversions"])).len(), 3);
    let parent = text_at(&known, &["alignment"]).unwrap();
    let params = [features(["Bottom", "Edge", "end"]), vec![("parent", s(&parent))]].concat();
    let child = text_at(&done(&base, "align.run_321@1", &params), &["alignment"]).unwrap();
    let deps = |id: &str| call(&base, "align.delete_alignment@1", &[("alignment", s(id))]);
    assert!(format!("{:?}", deps(&parent)).contains("has_dependents"));
    let set = done(&base, "align.set_parent@1", &[("alignment", s(&child)), ("parent", s("root"))]);
    assert_eq!(num(at(&set, &["marked_outdated"])), 1.0);
    let stored = done(&base, "align.get_alignment@1", &[("id", s(&child))]);
    assert_eq!((at(&stored, &["parent"]), text_at(&stored, &["status"]).as_deref()), (&V::Null, Some("outdated")));
    refused(&base, "align.set_parent@1", &[("alignment", s(&id)), ("parent", s(&id))], "hierarchy_cycle");
    // Its reports are still those of the run.
    let read = done(&base, "align.get_residuals@1", &[("alignment", s(&child))]);
    assert_eq!(num(at(&read, &["summary", "n_entries"])), num(at(&made, &["n_used"])));

    assert_eq!(deps(&parent).outcome, Outcome::Committed);
    let gone = call(&base, "align.get_alignment@1", &[("id", s(&parent))]);
    assert!(gone.error.is_some());
    done(&base, "journal.undo@1", &[]);
    done(&base, "align.get_alignment@1", &[("id", s(&parent))]);
    close();
    std::fs::remove_dir_all(base).unwrap();
}
/// ALN.RPS.CLASSIC AC-7 as typed: three faces of a block. The origin is their corner, wherever on the faces the points were
/// taken.
#[test]
fn a_321_on_three_planes_has_its_origin_in_the_corner() {
    let base = temp_dir("align-321-planes");
    new_project(&base);
    let moved = Pose::new([0.3, -1.0, 0.8], 0.7, [1.5, -0.25, 0.75]);
    let corner = moved.apply([0.08, 0., 0.006]);
    let face = |name: &str, at: &dyn Fn(f64, f64) -> P3| {
        let grid = [(0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.9, 0.9)].map(|(a, b)| moved.apply(at(a, b)));
        let id = given(&base, &format!("{name} points"), &grid);
        done(&base, "fit.ls_plane@1", &[("element", s(&id)), ("name", s(name))]);
    };
    face("top", &|a, b| [0.08 * a, 0.05 * b, 0.006]);
    face("front", &|a, b| [0.08 * a, 0., 0.006 * b]);
    // Probed at one side only: 5 to 35 mm of 80.
    face("part of the front", &|a, b| [0.005 + 0.03 * a, 0., 0.006 * b]);
    face("end", &|a, b| [0.08, 0.05 * a, 0.006 * b]);
    for front in ["front", "part of the front"] {
        let made = ran(&base, &["align", "run-321", "--primary", "top", "--secondary", front, "--tertiary", "end"]);
        let at_corner = Pose::of(&made).apply(corner);
        assert!(at_corner.iter().all(|x| x.abs() < 1e-12), "{front}: {at_corner:?}");
        assert!(text_at(&made, &["algorithm"]).unwrap().ends_with("@1.2.0"));
    }
    refused(&base, "align.run_321@1", &features(["top", "front", "part of the front"]), "tertiary_fixes_nothing");
    close();
    std::fs::remove_dir_all(base).unwrap();
}
fn features(names: [&str; 3]) -> Vec<(&str, V)> {
    ["primary", "secondary", "tertiary"].into_iter().zip(names.map(s)).collect()
}
/// Pairs that name project points (ALN.PRE.PAIRS, ALN.XFM.PAIRS) and every refusal of their specs.
#[test]
fn point_pairs_take_points_of_the_project() {
    let base = project("align-pairs");
    let moved = Pose::new([1.0, 1.0, 1.0], std::f64::consts::PI / 6.0, [0.1, -0.05, 0.02]);
    let cloud: Vec<P3> = (0..8).map(|i| moved.apply(corner(i))).collect();
    given(&base, "touched", &cloud);
    given(&base, "one", &cloud[3..4]);
    let of = |name: &str, i: f64| obj(&[("element", s(name)), ("index", V::Num(i))]);
    let pair = |a: V, b: V| obj(&[("measured", a), ("reference", b)]);
    let good = |i: usize| pair(of("touched", i as f64), of(REFERENCE, i as f64));
    let pairs = |v: Vec<V>| vec![("pairs", V::Arr(v))];
    let four = vec![good(0), good(1), good(2), pair(obj(&[("element", s("one"))]), point(corner(3)))];
    for command in ["align.run_pick_pairs@1", "align.run_point_pairs@1"] {
        let made = done(&base, command, &pairs(four.clone()));
        let pose = Pose::of(&made);
        for (i, p) in cloud.iter().enumerate() {
            let q = pose.apply(*p);
            assert!((0..3).all(|k| (q[k] - corner(i)[k]).abs() < 1e-12), "{command} {i}: {q:?}");
        }
        assert_eq!(arr(at(&made, &["residuals"])).len(), 4);
        assert!(num(at(&made, &["max_len_m"])) < 1e-12);
        let id = text_at(&made, &["alignment"]).unwrap();
        let read = done(&base, "align.get_residuals@1", &[("alignment", s(&id))]);
        assert_eq!(arr(at(&read, &["page", "entries"])).len(), 4);
        let stored = done(&base, "align.get_alignment@1", &[("id", s(&id))]);
        assert_eq!(arr(at(&stored, &["inputs"])).len(), 3);
    }
    let pick = "align.run_pick_pairs@1";
    refused(&base, pick, &pairs(vec![good(0), good(1)]), "too_few_pairs");
    let line = |x: f64| pair(point([x, 0., 0.]), point([0., x, 0.]));
    refused(&base, pick, &pairs(vec![line(0.), line(0.1), line(0.3)]), "collinear_pairs");
    let two = obj(&[("element", s("touched")), ("set", V::Arr(vec![V::Num(1.), V::Num(2.)]))]);
    let bad = pairs(vec![good(0), good(1), pair(two, point([0.; 3]))]);
    refused(&base, pick, &bad, "invalid_pair_point: {\\\"pair\\\":2}");
    let bad = pairs(vec![good(0), good(1), pair(of("touched", 99.), point([0.; 3]))]);
    refused(&base, pick, &bad, "invalid_pair_point");
    let quick = |n: usize| [pairs((0..n).map(good).collect()), vec![("preset", s("quick"))]].concat();
    refused(&base, pick, &quick(7), "too_many_pairs_for_preset");
    let coarse = done(&base, pick, &quick(4));
    assert_eq!(at(&coarse, &["warnings"]), &V::Arr(vec![s("coarse_alignment")]));
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// ALN.BFIT.ICP.CMD: scopes, outliers, locks, a stop before the end, a dry run and the refusals.
#[test]
fn the_options_of_a_surface_best_fit() {
    let base = project("align-bestfit");
    let moved = Pose::new([0.2, 1.0, 0.4], 0.02, [0.001, -0.0015, 0.002]);
    let truth = scan(6);
    let mut cloud: Vec<P3> = truth.iter().map(|p| moved.apply(*p)).collect();
    // Two of the 180 points are 20 mm outside: one below the bottom, one beyond the end.
    cloud[7] = moved.apply([truth[7][0], truth[7][1], -0.02]);
    cloud[100] = moved.apply([truth[100][0] + 0.02, truth[100][1], truth[100][2]]);
    given(&base, "scan", &cloud);
    let run = "align.run_bestfit@1";
    let with = |more: &[(&'static str, V)]| {
        let must = [("measured", s("scan")), ("reference", s(REFERENCE)), ("metric", s("point_to_plane"))];
        let kept = must.into_iter().filter(|(k, _)| more.iter().all(|(m, _)| m != k));
        kept.chain(more.iter().cloned()).collect::<Vec<_>>()
    };
    let kept: Vec<P3> = truth.iter().enumerate().filter(|(i, _)| ![7, 100].contains(i)).map(|(_, p)| *p).collect();

    let gated = done(&base, run, &with(&[("outlier_gate", V::Num(0.009))]));
    assert_eq!(num(at(&gated, &["n_excluded"])), 2.0, "{gated:?}");
    assert!(miss(&Pose::of(&gated), &moved, &kept) < 1e-9);
    assert!(text_at(&gated, &["record", "outlier", "excluded_digest"]).is_some());

    // A selection without them does the same without a rule.
    let selected = (0..180).filter(|i| ![7, 100].contains(i)).map(|i| V::Num(f64::from(i))).collect();
    let local = done(&base, run, &with(&[("measured_selection", V::Arr(selected))]));
    assert_eq!(text_at(&local, &["record", "scope"]).as_deref(), Some("local"));
    assert!(miss(&Pose::of(&local), &moved, &kept) < 1e-9);
    // One face leaves three degrees of freedom open.
    let bottom = V::Arr((0..30).filter(|i| *i != 7).map(|i| V::Num(f64::from(i))).collect());
    let face = V::Arr(vec![V::Num(0.), V::Num(1.)]);
    let one = with(&[("reference_selection", face), ("measured_selection", bottom)]);
    refused(&base, run, &one, "unobservable_step");

    let locks = V::Arr(["tx", "ty", "rz"].map(s).to_vec());
    let locked = Pose::of(&done(&base, run, &with(&[("dof_locks", locks), ("outlier_gate", V::Num(0.009))])));
    assert_eq!((locked.1[0], locked.1[1], locked.0[1][0]), (0.0, 0.0, 0.0));
    // The metric is point to plane when none is named; point to point ends at the same place (D-092). Both say
    // how near they are, and what the solver held.
    let without: Vec<_> =
        with(&[("outlier_gate", V::Num(0.009))]).into_iter().filter(|(k, _)| *k != "metric").collect();
    let default = done(&base, run, &without);
    assert_eq!(at(&default, &["transform"]), at(&gated, &["transform"]));
    assert_eq!(text_at(&default, &["algorithm"]).as_deref(), Some("align.bestfit.point_to_plane@1.2.0"));
    let locks = V::Arr(vec![s("tz")]);
    let gate = V::Num(0.009);
    let pointed = with(&[("metric", s("point_to_point")), ("outlier_gate", gate), ("dof_locks", locks)]);
    let pointed = done(&base, run, &pointed);
    assert_eq!((text_at(&pointed, &["status"]).as_deref(), at(&pointed, &["advice"])), (Some("ok"), &V::Null));
    assert_eq!(num(at(&pointed, &["lock_frame_params", "tz"])).to_bits(), 0);
    for made in [&default, &pointed] {
        let rest = |k: &str| num(at(made, &["estimated_rest", k]));
        assert!(rest("translation") > 0.0 && rest("translation") <= 1e-9 && rest("rotation") <= 1e-9, "{made:?}");
        assert!(text_at(made, &["estimated_rest_note"]).unwrap().contains("not a proven bound"));
    }

    let short = done(&base, run, &with(&[("max_iterations", V::Num(1.))]));
    assert_eq!(text_at(&short, &["status"]).as_deref(), Some("not_converged"));
    assert_eq!(text_at(&short, &["stop_reason"]).as_deref(), Some("stopped(max_iterations)"));
    assert_eq!(at(&short, &["estimated_rest"]), &V::Null, "one step says nothing about the next");
    assert!(text_at(&short, &["advice"]).unwrap().contains("raise max_iterations"));
    let id = text_at(&short, &["alignment"]).unwrap();
    // Whoever goes on from it hears what to do, and hears it at once.
    for (command, call) in [(run, with(&[("parent", s(&id))])), ("align.set_active@1", vec![("alignment", s(&id))])] {
        refused(&base, command, &call, "the fit did not settle");
        refused(&base, command, &call, "--translation-tol 0.0001mm");
    }
    let history = done(&base, "align.get_diagnostics@1", &[("alignment", s(&id))]);
    assert!(format!("{history:?}").contains("max_iterations"));

    refused(&base, run, &with(&[("metric", s("point_to_line"))]), "invalid_metric");
    refused(&base, run, &with(&[("measured", s("nothing"))]), "element_not_found");
    refused(&base, run, &with(&[("reference", s("scan"))]), "unsupported_reference");
    refused(&base, run, &with(&[("scope", s("local")), ("measured_selection", V::Arr(vec![]))]), "empty_local_scope");

    let before = journal_headers(&base.join("p")).len();
    let argv = ["align", "run-bestfit", "--measured", "scan", "--reference", REFERENCE, "--metric", "point_to_plane"];
    let dry = ran(&base, &[&argv[..], &["--outlier-gate", "9 mm", "--dry-run"]].concat());
    let planned = arr(at(&dry, &["events"]))[0].clone();
    assert_eq!(at(&planned, &["body", "data", "result", "transform"]), at(&gated, &["transform"]));
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// ALN.MODEL.ACTIVE AC-1, AC-4 and ALN.QA.CMP over the command line: two known placements, one below the
/// other, the pointer and how far they are apart.
#[test]
fn the_active_alignment_and_a_comparison() {
    let base = temp_dir("align-active");
    new_project(&base);
    let matrix = |rows: &str, parent: Option<&str>| {
        let given = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
        let mut argv = [&given[..], &["--direction", "data_to_reference", "--matrix", rows]].concat();
        argv.extend(parent.iter().flat_map(|p| ["--parent", *p]));
        text_at(&ran(&base, &argv), &["alignment"]).unwrap()
    };
    // A quarter turn about z, and 10 mm along the turned x.
    let first = matrix("0,-1,0,100,1,0,0,0,0,0,1,0,0,0,0,1", None);
    let second = matrix("1,0,0,10,0,1,0,0,0,0,1,0,0,0,0,1", Some(&first));

    let before = journal_headers(&base.join("p")).len();
    let set = ran(&base, &["align", "set-active", "--alignment", &second]);
    assert_eq!((at(&set, &["previous"]), at(&set, &["active"])), (&V::Null, &s(&second)));
    assert_eq!(journal_headers(&base.join("p")).len(), before + 1);
    let shown = |id: &str| ran(&base, &["align", "get-alignment", "--id", id]);
    assert_eq!((at(&shown(&second), &["active"]), at(&shown(&first), &["active"])), (&V::Bool(true), &V::Bool(false)));
    refused(&base, "align.set_active@1", &[("alignment", s("0190a3b2-0000-7000-8000-000000000001"))], "not_found");

    let compare = ["align", "compare-alignments", "--a", &first, "--b", &second];
    let apart = ran(&base, &compare);
    // In the frame of the first the data shifts by 10 mm along its own x.
    let shift: Vec<f64> = arr(at(&apart, &["translation"])).iter().map(num).collect();
    assert!((shift[0] - 0.01).abs() < 1e-15 && shift[1].abs() < 1e-15 && shift[2].abs() < 1e-15, "{shift:?}");
    assert_eq!((num(at(&apart, &["rotation_angle"])), at(&apart, &["scale_ratio"])), (0.0, &V::Null));
    // A quarter turn about the origin takes a point 1 m away to a place sqrt(2) m from it.
    let identity = matrix("1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1", None);
    let turned = matrix("0,-1,0,0,1,0,0,0,0,0,1,0,0,0,0,1", None);
    let at_point = ["--at", "1 m", "--at", "0 mm", "--at", "0 mm"];
    let argv = [&["align", "compare-alignments", "--a", &identity, "--b", &turned][..], &at_point].concat();
    let apart = ran(&base, &argv);
    assert!((num(at(&apart, &["translation_length"])) - 2f64.sqrt()).abs() < 1e-15);
    assert!((num(at(&apart, &["rotation_angle"])) - std::f64::consts::FRAC_PI_2).abs() < 1e-15);
    assert_eq!(journal_headers(&base.join("p")).len(), before + 3, "a comparison journals nothing");

    // Names as typed and as the list shows them.
    let given = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
    let more = ["--direction", "data_to_reference", "--matrix", "1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1"];
    let named = [&given[..], &more, &["--name", "Part 7"]].concat();
    assert_eq!(text_at(&ran(&base, &named), &["name"]).as_deref(), Some("Part 7"));
    let (exit, again) = typed(&base, &named);
    let message = again.error.unwrap().message;
    assert!(exit != ExitCode::Success && message.contains("name_exists: Part 7: this name is taken"), "{message}");
    let list = ran(&base, &["align", "list-alignments"]);
    let list = if let V::Arr(rows) = &list { rows.clone() } else { arr(at(&list, &["alignments"])).to_vec() };
    let names: Vec<_> = list.iter().map(|r| text_at(r, &["name"]).unwrap()).collect();
    assert_eq!(names, ["Matrix 1", "Matrix 2", "Matrix 3", "Matrix 4", "Part 7"]);
    // What a refusal says is true, and following it helps.
    let says = |argv: &[&str], words: &[&str], not: &[&str]| {
        let (exit, env) = typed(&base, argv);
        let message = env.error.map_or_else(String::new, |e| e.message);
        assert!(exit != ExitCode::Success && words.iter().all(|w| message.contains(w)), "{words:?}: {message}");
        assert!(not.iter().all(|w| !message.contains(w)), "{message}");
    };
    ran(&base, &["align", "create-frame", "--name", "table", "--mode", "nested"]);
    let pair = |p: &str| format!(r#"{{"measured":[{p}],"reference":[{p}]}}"#);
    let pairs = ["0,0,0", r#""1m",0,0"#, r#"0,"1m",0"#, r#"0,0,"1m""#].map(pair);
    let mut locked = vec!["align", "run-point-pairs", "--dof-locks", "rz"];
    locked.extend(pairs.iter().flat_map(|p| ["--pairs", p.as_str()]));
    says(
        &[&locked[..], &["--lock-frame", "nope"]].concat(),
        &["frame_not_found", "by its name and not by its ID"],
        &[],
    );
    ran(&base, &[&locked[..], &["--lock-frame", "table"]].concat());
    says(&["align", "create-frame", "--name", "", "--mode", "nested"], &["invalid_name", "1 to 255"], &["rotation"]);
    let save = ["align", "save-alignment", "--alignment", &first, "--name"];
    says(&[&save[..], &["my jig"]].concat(), &["invalid_name", "1 to 128"], &["256"]);
    ran(&base, &[&save[..], &["jig"]].concat());
    says(&[&save[..], &["jig"]].concat(), &["name_exists", "--replace"], &[]);
    let jog = ["align", "recall-alignment", "--name", "jog"];
    says(&jog, &["not_found", "The saved ones are: jig"], &["list-frames"]);

    let taken = [("mode", s("nested")), ("name", s("Part 7"))];
    refused(&base, "align.create_frame@1", &taken, "frame_name_exists");

    // The pointer goes with the alignment it names.
    done(&base, "align.delete_alignment@1", &[("alignment", s(&second))]);
    let set = done(&base, "align.set_active@1", &[("alignment", s("none"))]);
    assert_eq!(at(&set, &["previous"]), &V::Null);
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// From a scan that lies anywhere to its pose with no point picked: search, then fit, then the comparison
/// with the planted pose. This is the way the README of a first project would show.
#[test]
fn a_scan_is_aligned_without_a_start() {
    let base = project("align-auto");
    let truth = scan(24);
    let moved = Pose::new([-0.4, 1.0, 0.7], 2.7, [-0.8, 0.35, 0.2]);
    given(&base, "scan", &truth.iter().map(|p| moved.apply(*p)).collect::<Vec<_>>());
    let pre = ["align", "run-prealign", "--measured", "scan", "--reference", REFERENCE, "--voxel-size", "6 mm"];
    let rough = ran(&base, &[&pre[..], &["--seed", "1"]].concat());
    assert_eq!(text_at(&rough, &["outcome"]).as_deref(), Some("unique"), "{:?}", at(&rough, &["candidates"]));
    let start = Pose::of(&rough);
    assert!(miss(&start, &moved, &truth) < 2e-3);
    let parent = text_at(&rough, &["alignment"]).unwrap();
    let fit = ["align", "run-bestfit", "--measured", "scan", "--reference", REFERENCE, "--metric", "point_to_plane"];
    let fine = Pose::of(&ran(&base, &[&fit[..], &["--parent", &parent]].concat()));
    for p in &truth {
        let q = start.apply(fine.apply(moved.apply(*p)));
        assert!((0..3).all(|k| (q[k] - p[k]).abs() < 1e-9), "{q:?} {p:?}");
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// ALN.BFIT.FEAT.CMD AC-1 and AC-3 as typed: three planes and a circle that were fitted to probed points,
/// against the same features of the nominal part.
#[test]
fn features_are_fitted_to_their_nominals() {
    let base = temp_dir("align-features");
    new_project(&base);
    let moved = Pose::new([0.2, -0.3, 1.0], 0.035, [0.002, 0.001, -0.002]);
    let face = |o: P3, u: P3, v: P3| -> Vec<P3> {
        let at = |a: f64, b: f64| std::array::from_fn(|k| o[k] + a * u[k] + b * v[k]);
        vec![at(0.1, 0.1), at(0.9, 0.1), at(0.9, 0.8), at(0.1, 0.9), at(0.4, 0.6)]
    };
    let ring: Vec<P3> = (0..8)
        .map(|i| {
            let (s, c) = (f64::from(i) * 0.7).sin_cos();
            [0.05 + 0.008 * c, 0.03 + 0.008 * s, 0.04]
        })
        .collect();
    let (x, y, z) = ([0.1, 0., 0.], [0., 0.06, 0.], [0., 0., 0.04]);
    let shapes = [
        ("top", "plane", face(z, x, y)),
        ("front", "plane", face([0.; 3], x, z)),
        ("side", "plane", face([0.; 3], y, z)),
        ("hole", "circle3", ring),
    ];
    let mut argv = vec!["align".to_string(), "run-bestfit-features".into(), "--mode".into(), "3d".into()];
    for (name, kind, points) in &shapes {
        for (what, points) in
            [("nominal", points.clone()), ("actual", points.iter().map(|p| moved.apply(*p)).collect())]
        {
            let id = given(&base, &format!("{name} {what} points"), &points);
            done(&base, &format!("fit.ls_{kind}@1"), &[("element", s(&id)), ("name", s(&format!("{name} {what}")))]);
        }
        argv.extend(["--pairs".into(), format!(r#"{{"measured":"{name} actual","nominal":"{name} nominal"}}"#)]);
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let before = journal_headers(&base.join("p")).len();
    ran(&base, &[&argv[..], &["--dry-run"]].concat());
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let made = ran(&base, &argv);
    assert_eq!(journal_headers(&base.join("p")).len(), before + 1);
    assert_eq!(text_at(&made, &["status"]).as_deref(), Some("ok"));
    let points: Vec<P3> = shapes.iter().flat_map(|(.., p)| p.clone()).collect();
    assert!(miss(&Pose::of(&made), &moved, &points) < 1e-9);
    // The length that a radian of a plane counts is the reach of its points.
    let scale = num(at(&arr(at(&made, &["record", "pairs"]))[0], &["length_scale_m"]));
    assert!((0.04..0.06).contains(&scale), "{scale}");
    let pair = obj(&[("measured", s("top actual")), ("nominal", s("hole nominal"))]);
    refused(&base, "align.run_bestfit_features@1", &[("pairs", V::Arr(vec![pair]))], "pair_type_mismatch");
    let pair = obj(&[("measured", s("top actual")), ("nominal", s("top nominal"))]);
    let one = [("pairs", V::Arr(vec![pair]))];
    refused(&base, "align.run_bestfit_features@1", &one, "underdetermined_feature_set");

    // ALN.DATUM.ELEM.CMD as typed: the top first, then the hole, and the front turns the part.
    let mut argv = vec!["align", "run-elements", "--unconstrained", "reject"];
    let row = |name: &str, level: u32| {
        format!(r#"{{"measured":"{name} actual","nominal":"{name} nominal","priority":{level}}}"#)
    };
    let rows = [row("top", 1), row("hole", 2), row("front", 3)];
    argv.extend(rows.iter().flat_map(|r| ["--pairs", r.as_str()]));
    let before = journal_headers(&base.join("p")).len();
    ran(&base, &[&argv[..], &["--dry-run"]].concat());
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let made = ran(&base, &argv);
    assert_eq!(journal_headers(&base.join("p")).len(), before + 1);
    assert!(miss(&Pose::of(&made), &moved, &points) < 1e-9);
    let effective: Vec<f64> =
        arr(at(&made, &["per_pair_dof"])).iter().map(|d| num(at(d, &["effective_dof"]))).collect();
    assert_eq!((effective, arr(at(&made, &["free_dof"])).len()), (vec![3.0, 2.0, 1.0], 0));
    let (exit, env) = typed(&base, &argv[..6]);
    assert!(exit != ExitCode::Success && format!("{env:?}").contains("underconstrained"), "{env:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before + 1);
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// `point` as a person types it: each coordinate has its unit.
fn as_typed(point: &V) -> String {
    let with_unit = |v: &V| match v {
        V::Arr(all) => V::Arr(all.iter().map(|x| s(&format!("{}m", num(x)))).collect()),
        other => other.clone(),
    };
    let V::Obj(o) = point else { panic!("{point:?}") };
    let lengths = |k: &str| ["measured", "nominal", "reference"].contains(&k);
    let all = o.iter().map(|(k, v)| (k.clone(), if lengths(k) { with_unit(v) } else { v.clone() })).collect();
    String::from_utf8(fid_canon::to_canonical_bytes(&V::Obj(all)).unwrap()).unwrap()
}

/// ALN.RPS.LOCK AC-1 to AC-3 as typed, on the panel whose pose `make_body_rps6.py` planted.
#[test]
fn reference_points_with_locks_from_the_command_line() {
    let base = temp_dir("align-locks");
    new_project(&base);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/rps/body-rps6/body.json");
    let doc = fid_canon::parse(&std::fs::read(file).unwrap()).unwrap();
    let points = arr(at(&doc, &["exact"])).to_vec();
    let argv = |points: &[V], mode: &str| -> Vec<String> {
        let mut argv = vec!["align".to_string(), "run-rps".into(), "--mode".into(), mode.into()];
        for p in points {
            argv.extend(["--points".into(), as_typed(p)]);
        }
        argv
    };
    let line = argv(&points, "exact");
    let made = ran(&base, &line.iter().map(String::as_str).collect::<Vec<_>>());
    let pose = Pose::of(&made);
    for (m, n) in arr(at(&doc, &["corners_measured"])).iter().zip(arr(at(&doc, &["corners"]))) {
        for (p, n) in pose.apply(std::array::from_fn(|k| num(&arr(m)[k]))).iter().zip(arr(n)) {
            assert!((p - num(n)).abs() <= 1e-12, "{p} {n:?}");
        }
    }
    // A seventh lock is refused in one mode and balanced in the other.
    let mut seven = points;
    if let V::Obj(o) = &mut seven[1] {
        o.insert("locks".into(), V::Arr(vec![s("Y"), s("Z")]));
    }
    let before = journal_headers(&base.join("p")).len();
    let line = argv(&seven, "exact");
    let (exit, env) = typed(&base, &line.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(exit != ExitCode::Success && format!("{env:?}").contains("rps_dof_mismatch"), "{env:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let line = argv(&seven, "least_squares");
    ran(&base, &line.iter().map(String::as_str).collect::<Vec<_>>());
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// ALN.MODEL.LIB AC-1 to AC-4 as typed: the first part of a run is aligned and the method saved; the second
/// part, in its own stage and with features of the same names, is aligned by that name alone.
#[test]
fn a_saved_method_aligns_the_next_part() {
    let base = temp_dir("align-library");
    new_project(&base);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/model/recall-block/block.json");
    let doc = fid_canon::parse(&std::fs::read(file).unwrap()).unwrap();
    let runs = arr(at(&doc, &["runs"]));
    let rows_of = |v: &V| -> Vec<P3> { arr(v).iter().map(|p| std::array::from_fn(|k| num(&arr(p)[k]))).collect() };
    let new = |command: &str, field: &str, params: &[(&str, V)]| -> String {
        text_at(&done(&base, command, params), &[field]).unwrap()
    };
    let part = new("project.create_part@1", "part", &[("label", s("Block"))]);
    let revision = new("project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = new("project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = new("project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let stage = |label: &str| new("project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    let stages = [stage("1"), stage("2")];
    let activate = |n: usize| done(&base, "project.set_active_stage@1", &[("stage", s(&stages[n]))]);
    // The planes of one part; `names` says which ones were measured.
    let measure = |n: usize, names: &[&str]| {
        activate(n);
        for name in names {
            let id = given(&base, &format!("{name} points"), &rows_of(at(&runs[n], &["faces", name])));
            done(&base, "fit.ls_plane@1", &[("element", s(&id)), ("name", s(name))]);
        }
    };
    measure(0, &["top", "side", "end"]);
    let first = ran(&base, &["align", "run-321", "--primary", "top", "--secondary", "side", "--tertiary", "end"]);
    let first_id = text_at(&first, &["alignment"]).unwrap();
    let save = ["align", "save-alignment", "--alignment", &first_id, "--name", "block321"];
    let saved = ran(&base, &save);
    let headers = || journal_headers(&base.join("p")).len();
    let before = headers();
    assert!(format!("{:?}", typed(&base, &save).1).contains("name_exists"));

    // The second part without its end plane: its name is not taken from the first part.
    measure(1, &["top", "side"]);
    let measured = headers();
    let recall = ["align", "recall-alignment", "--name", "block321"];
    let (exit, env) = typed(&base, &recall);
    let shown = format!("{env:?}");
    assert!(exit != ExitCode::Success && shown.contains("selector_unresolved") && shown.contains("end"), "{shown}");
    assert_eq!(headers(), measured);
    assert!(measured > before);

    measure(1, &["end"]);
    let second = ran(&base, &recall);
    assert_eq!(at(&second, &["recalled_from", "digest"]), at(&saved, &["digest"]));
    let (a, b) = (Pose::of(&first), Pose::of(at(&second, &["run"])));
    for (p, q) in rows_of(at(&runs[0], &["corners"])).into_iter().zip(rows_of(at(&runs[1], &["corners"]))) {
        let (p, q) = (a.apply(p), b.apply(q));
        assert!((0..3).all(|k| (p[k] - q[k]).abs() <= 1e-13), "{p:?} {q:?}");
    }
    let id = text_at(&second, &["alignment"]).unwrap();
    let kept = done(&base, "align.get_alignment@1", &[("id", s(&id))]);
    assert_eq!(text_at(&kept, &["recalled_from", "name"]).as_deref(), Some("block321"));

    // Back on the first part every bit is the same.
    activate(0);
    let again = ran(&base, &recall);
    assert_eq!(at(&again, &["run", "transform"]), at(&first, &["transform"]));

    // The alignment of the second part does not hold for this one, and neither does a frame taken from it,
    // also when the alignment is gone.
    let frame = ["align", "create-frame", "--name", "taken", "--mode", "from_alignment", "--source", &id];
    ran(&base, &frame);
    let corners = rows_of(at(&runs[0], &["corners"]));
    let points: Vec<String> = (0..4).map(|i| given(&base, &format!("corner {i}"), &corners[i..=i])).collect();
    let pair = |p: &String| obj(&[("measured", obj(&[("element", s(p))])), ("reference", point([0.0; 3]))]);
    let pairs = V::Arr(points.iter().map(pair).collect());
    let locked = [("pairs", pairs), ("dof_locks", V::Arr(vec![s("rz")])), ("lock_frame", s("taken"))];
    refused(&base, "align.run_point_pairs@1", &locked, "frame_unusable");
    let gone = done(&base, "align.delete_alignment@1", &[("alignment", s(&id))]);
    assert_eq!(at(&gone, &["outdated"]), &V::Arr(vec![s(&id)]));
    refused(&base, "align.run_point_pairs@1", &locked, "frame_unusable");
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// ALN.XFM.SCALE AC-1 to AC-3 as typed.
#[test]
fn point_pairs_with_a_scale_from_the_command_line() {
    let base = temp_dir("align-scale");
    new_project(&base);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/xfm/pairs-similarity.json");
    let doc = fid_canon::parse(&std::fs::read(file).unwrap()).unwrap();
    // The case with the scale 0.999988.
    let case = &arr(at(&doc, &["cases"]))[1];
    let sides = arr(at(case, &["measured"])).iter().zip(arr(at(case, &["reference"])));
    let pairs: Vec<String> = sides
        .map(|(m, r)| {
            let pair = obj(&[("measured", m.clone()), ("reference", r.clone())]);
            as_typed(&pair)
        })
        .collect();
    let mut argv = vec!["align", "run-point-pairs", "--scale"];
    argv.extend(pairs.iter().flat_map(|p| ["--pairs", p.as_str()]));
    let made = ran(&base, &argv);
    assert!((num(at(&made, &["scale"])) / 0.999988 - 1.0).abs() <= 1e-14);
    assert!((num(at(&made, &["scale_ppm"])) + 12.0).abs() < 1e-6);
    assert!(num(at(&made, &["max_len_m"])) <= 1e-12);
    let before = journal_headers(&base.join("p")).len();
    let (exit, env) = typed(&base, &[&argv[..], &["--dof-locks", "rz"]].concat());
    assert!(exit != ExitCode::Success && format!("{env:?}").contains("scale_with_locks_unsupported"), "{env:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// ALN.MODEL.ACTIVE on the job it is for: align, set active, compare. The scan lies 20 um outside of every
/// face, so that is every distance once it is aligned, whatever way the part is given in.
#[test]
fn a_comparison_is_made_in_the_active_alignment() {
    for file in ["wedge.3mf", "wedge-mirrored.3mf"] {
        let base = project_of("align-compare", file);
        let moved = Pose::new([1.0, 2.0, -0.5], 0.4, [0.31, -0.12, 0.44]);
        let (per_face, mut points) = (scan(4).len() / FACES.len(), scan(4));
        for (n, p) in points.iter_mut().enumerate() {
            let [a, b, c] = FACES[n / per_face].map(corner);
            let (u, v): (P3, P3) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let size = n.iter().map(|x| x * x).sum::<f64>().sqrt();
            *p = moved.apply(std::array::from_fn(|k| p[k] + 20e-6 * n[k] / size));
        }
        let scan = given(&base, "scan", &points);
        let pair = |i: usize| obj(&[("measured", point(moved.apply(corner(i)))), ("reference", point(corner(i)))]);
        let pairs = V::Arr([0, 1, 2, 6].map(pair).to_vec());
        let made = done(&base, "align.run_pick_pairs@1", &[("pairs", pairs.clone())]);
        let id = text_at(&made, &["alignment"]).unwrap();
        let fit =
            [("measured", s("scan")), ("reference", s(REFERENCE)), ("parent", s(&id)), ("metric", s("point_to_plane"))];
        let near = done(&base, "align.run_bestfit@1", &fit);
        let near = done(&base, "align.get_alignment@1", &[("id", s(&text_at(&near, &["alignment"]).unwrap()))]);
        let inputs = arr(at(&near, &["inputs"])).iter().map(|i| text_at(i, &["id"]).unwrap());
        let part = inputs.into_iter().find(|i| *i != scan).unwrap();

        let compare = ["compare", "surface-cad", "--actual", &scan, "--nominal", &part, "--method", "shortest"];
        let compare = [&compare[..], &["--max-distance", "5 mm", "--max-angle", "180 deg"]].concat();
        // How many distances are 20 um, to a nanometre.
        let hits = |result: &V| -> f64 {
            let field = text_at(&arr(at(result, &["outputs"]))[0], &["element"]).unwrap();
            let bins = ran(&base, &["compare", "surface-bin", "--field", &field, "--bands", "19.999um,20.001um"]);
            num(at(&arr(at(&bins, &["summary"]))[1], &["count"]))
        };
        let says = |argv: &[&str], code: &str| {
            let before = journal_headers(&base.join("p")).len();
            let (exit, env) = typed(&base, argv);
            assert!(exit != ExitCode::Success && format!("{env:?}").contains(code), "{code}: {env:?}");
            assert_eq!(journal_headers(&base.join("p")).len(), before);
        };
        says(&compare, "no_active_alignment");
        let given = ran(&base, &[&compare[..], &["--alignment", &id]].concat());
        assert_eq!(hits(&given), points.len() as f64);
        assert_eq!(text_at(&given, &["report", "alignment", "chosen"]).as_deref(), Some("given"));
        let raw = ran(&base, &[&compare[..], &["--alignment", "none"]].concat());
        assert_eq!((hits(&raw), at(&raw, &["report", "alignment", "alignment"])), (0.0, &V::Null));

        ran(&base, &["align", "set-active", "--alignment", &id]);
        let aligned = ran(&base, &compare);
        assert_eq!(hits(&aligned), points.len() as f64, "{aligned:?}");
        let used = at(&aligned, &["report", "alignment"]);
        assert_eq!(text_at(used, &["alignment"]).as_ref(), Some(&id));
        assert_eq!(text_at(used, &["chosen"]).as_deref(), Some("active"));
        assert_eq!(text_at(used, &["digest"]), text_at(&made, &["digest"]));

        assert_eq!(at(used, &["warnings"]), &V::Arr(vec![s("alignment_without_inputs")]), "typed points name no part");
        // The best-fit was made from this scan, so it raises no question; another scan does.
        let fine = text_at(&near, &["id"]).unwrap();
        let warned = |scan: &str, alignment: &str| {
            let argv = ["compare", "surface-cad", "--actual", scan, "--nominal", &part, "--method", "shortest"];
            let more = ["--max-distance", "5 mm", "--max-angle", "180 deg", "--alignment", alignment];
            at(&ran(&base, &[&argv[..], &more].concat()), &["report", "alignment", "warnings"]).clone()
        };
        // It has some hundred points only, which is a note and no warning.
        assert_eq!(warned(&scan, &fine), V::Arr(vec![]));
        let second = self::given(&base, "second part", &points[..20]);
        assert_eq!(warned(&second, &fine), V::Arr(vec![s("actual_not_an_input")]));
        // A quick pick is a rough place, and every result in it says so, the bins too (ALN.PRE.PAIRS REQ-006).
        let quick = done(&base, "align.run_pick_pairs@1", &[("pairs", pairs.clone()), ("preset", s("quick"))]);
        let quick = text_at(&quick, &["alignment"]).unwrap();
        let rough = ran(&base, &[&compare[..], &["--alignment", &quick]].concat());
        let coarse = |v: &V| arr(at(v, &["warnings"])).contains(&s("coarse_alignment"));
        assert!(coarse(at(&rough, &["report", "alignment"])));
        let field = |result: &V| text_at(&arr(at(result, &["outputs"]))[0], &["element"]).unwrap();
        let bins = |field: &str| ran(&base, &["compare", "surface-bin", "--field", field, "--bands", "0,10um"]);
        let shown = bins(&field(&rough));
        assert!(coarse(at(&shown, &["alignment"])), "{shown:?}");
        assert_eq!(at(&shown, &["alignment_state"]), &s("current"));
        // The distances depend on their alignment: a deletion lists them, and with cascade takes them along.
        says(&["align", "delete-alignment", "--alignment", &quick], &field(&rough));
        // A frame taken from an alignment that did not converge stays refused when that is gone.
        let cut = [("measured", s("scan")), ("reference", s(REFERENCE)), ("metric", s("point_to_plane"))];
        let cut = [&cut[..], &[("parent", s(&id)), ("max_iterations", V::Num(1.0))]].concat();
        let cut = text_at(&done(&base, "align.run_bestfit@1", &cut), &["alignment"]).unwrap();
        let argv = ["align", "create-frame", "--name", "taken", "--mode", "from_alignment", "--source", &cut];
        let made_frame = ran(&base, &argv);
        assert_eq!(at(&made_frame, &["status"]), &s("not_converged"));
        assert_eq!(at(&made_frame, &["warnings"]), &V::Arr(vec![s("alignment_not_usable"), s("fit_not_checked")]));
        let taken = text_at(&made_frame, &["id"]).unwrap();
        // The figures of the run say themselves that they are not those of a finished fit.
        for read in ["get-residuals", "get-diagnostics"] {
            let shown = ran(&base, &["align", read, "--alignment", &cut]);
            assert_eq!((at(&shown, &["status"]), at(&shown, &["coarse"])), (&s("not_converged"), &V::Bool(false)));
        }
        let shown = ran(&base, &["align", "get-residuals", "--alignment", &quick]);
        assert_eq!((at(&shown, &["status"]), at(&shown, &["coarse"])), (&s("ok"), &V::Bool(true)));
        assert_eq!(at(&shown, &["poor_fit"]), &V::Bool(false));
        let row = || {
            let listed = ran(&base, &["align", "list-frames"]);
            arr(at(&listed, &["frames"])).iter().find(|f| text_at(f, &["id"]).as_ref() == Some(&taken)).unwrap().clone()
        };
        assert_eq!(at(&row(), &["source_state"]), &s("current"));
        for _ in 0..2 {
            says(&[&compare[..], &["--alignment", &taken]].concat(), "alignment_not_usable");
            call(&base, "align.delete_alignment@1", &[("alignment", s(&cut))]);
        }
        let row = row();
        assert_eq!((at(&row, &["source_state"]), at(&row, &["source", "id"])), (&s("deleted"), &s(&cut)));
        assert_eq!((at(&row, &["status"]), at(&row, &["name"])), (&s("not_converged"), &s("taken")));
        // A scale changes every distance, so that nothing is compared in a scaled alignment.
        let double = "2,0,0,0,0,2,0,0,0,0,2,0,0,0,0,1";
        let argv = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
        let more = ["--direction", "data_to_reference", "--matrix", double, "--scale"];
        let scaled = text_at(&ran(&base, &[&argv[..], &more].concat()), &["alignment"]).unwrap();
        says(&[&compare[..], &["--alignment", &scaled]].concat(), "alignment_not_rigid");
        done(&base, "align.delete_alignment@1", &[("alignment", s(&quick)), ("mode", s("cascade"))]);
        says(&["compare", "surface-bin", "--field", &field(&rough), "--bands", "0,10um"], "field_not_found");

        // A comparison in a frame that was taken from the alignment, and in one below that frame.
        let frame =
            |argv: &[&str]| text_at(&ran(&base, &[&["align", "create-frame"][..], argv].concat()), &["id"]).unwrap();
        let snap = frame(&["--name", "snap", "--mode", "from_alignment", "--source", &id]);
        let below = frame(&["--name", "below", "--mode", "nested", "--parent-frame", &snap]);
        let in_frames = [&snap, &below].map(|f| field(&ran(&base, &[&compare[..], &["--alignment", f]].concat())));
        for f in &in_frames {
            let warnings = arr(at(&bins(f), &["alignment", "warnings"])).to_vec();
            assert_eq!(warnings, [s("alignment_without_inputs")], "that a script made the frames is no doubt");
        }
        let states = || in_frames.each_ref().map(|f| text_at(&bins(f), &["alignment_state"]).unwrap());
        assert_eq!(states(), ["current", "current"]);

        // The alignment moves below another one. It is outdated, and an earlier comparison in it does not
        // make it usable; the earlier result itself stays.
        let matrix = "1,0,0,5,0,1,0,0,0,0,1,0,0,0,0,1";
        let argv = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
        let other = ran(&base, &[&argv[..], &["--direction", "data_to_reference", "--matrix", matrix]].concat());
        let other = text_at(&other, &["alignment"]).unwrap();
        ran(&base, &["align", "set-parent", "--alignment", &id, "--parent", &other]);
        says(&compare, "alignment_not_usable");
        says(&compare, "is outdated; run `fid align run-pick-pairs` again");
        // The list says the same at a glance.
        let listed = ran(&base, &["align", "list-alignments"]);
        let row = arr(&listed).iter().find(|r| text_at(r, &["id"]).as_ref() == Some(&id)).unwrap();
        assert_eq!((at(row, &["active"]), text_at(row, &["status"]).as_deref()), (&V::Bool(true), Some("outdated")));
        assert!(num(at(row, &["rms_m"])) < 1e-12 && num(at(row, &["n_used"])) == 4.0, "{row:?}");
        let row = arr(&listed).iter().find(|r| text_at(r, &["id"]).as_ref() == Some(&other)).unwrap();
        assert_eq!((at(row, &["active"]), at(row, &["rms_m"])), (&V::Bool(false), &V::Null));
        says(&[&compare[..], &["--alignment", &id]].concat(), "alignment_not_usable");
        assert_eq!(hits(&aligned), points.len() as f64);
        assert_eq!(at(&bins(&field(&aligned)), &["alignment_state"]), &s("outdated"));
        // The frames say the same of what was compared in them, as they refuse any new comparison.
        assert_eq!(states(), ["outdated", "outdated"]);
        // A frame that hangs on it is no way round, neither below it nor taken from it.
        for how in [["--mode", "nested", "--parent-alignment"], ["--mode", "from_alignment", "--source"]] {
            let frame = ran(&base, &[&["align", "create-frame", "--name", how[1]][..], &how, &[&id]].concat());
            let frame = text_at(&frame, &["id"]).unwrap();
            says(&[&compare[..], &["--alignment", &frame]].concat(), "alignment_not_usable");
        }
        // Two scans of one setup are compared where they were measured. The active alignment moves neither.
        let twice = ["compare", "surface-actual", "--actual", &scan, "--reference", &scan, "--method", "shortest"];
        let env = typed(&base, &[&twice[..], &["--max-distance", "5 mm"]].concat()).1;
        assert!(format!("{env:?}").contains("reference_normals"), "a point set has no normals: {env:?}");
        // Another alignment becomes active: the comparison follows it, 5 mm away from the raw place.
        ran(&base, &["align", "set-active", "--alignment", &other]);
        let shifted = ran(&base, &compare);
        assert_eq!(text_at(&shifted, &["report", "alignment", "alignment"]), Some(other));
        assert_eq!(hits(&shifted), 0.0);
        // Deleted, it is not found, though the journal still has comparisons in it.
        done(&base, "align.delete_alignment@1", &[("alignment", s(&id)), ("mode", s("cascade"))]);
        says(&[&compare[..], &["--alignment", &id]].concat(), "not_found");
        assert_eq!(states(), ["outdated", "outdated"], "also when the alignment is gone");
        close();
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// ALN.MODEL.ADOPT as typed (D-072): what a script made counts, a script accepts it like a person, and the record says
/// who it was.
#[test]
fn a_script_accepts_and_the_record_says_so() {
    let base = temp_dir("align-adopt");
    let dir = new_project(&base);
    let argv = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
    let more = ["--direction", "data_to_reference", "--matrix", "1,0,0,5,0,1,0,0,0,0,1,0,0,0,0,1"];
    let made = ran(&base, &[&argv[..], &more].concat());
    let id = text_at(&made, &["alignment"]).unwrap();
    let custody = || {
        let listed = ran(&base, &["align", "list-alignments"]);
        let row = &arr(&listed)[0];
        let read = done(&base, "align.get_alignment@1", &[("id", s(&id))]);
        assert_eq!(at(row, &["custody"]), at(&read, &["custody"]));
        assert!(!format!("{read:?}").contains("proposed"), "{read:?}");
        (at(row, &["custody"]).clone(), text_at(row, &["digest"]).unwrap())
    };
    let (before, digest) = custody();
    assert_eq!(text_at(&before, &["kind"]).as_deref(), Some("script"));
    assert!(text_at(&before, &["session"]).is_none() && text_at(&before, &["principal"]).is_some());

    let adopt = ["align", "adopt-alignment", "--alignment", &id, "--expected-digest", &digest];
    let stale =
        ["align", "adopt-alignment", "--alignment", &id, "--expected-digest", &format!("sha256:{}", "0".repeat(64))];
    let headers = journal_headers(&dir).len();
    let (exit, shown) = typed(&base, &stale);
    assert!(exit != ExitCode::Success && format!("{shown:?}").contains("digest_mismatch"), "{shown:?}");
    assert_eq!(journal_headers(&dir).len(), headers);
    ran(&base, &adopt);
    let (after, same) = custody();
    assert_eq!(same, digest);
    assert_eq!(text_at(&after, &["adopted_by"]), text_at(&before, &["principal"]));
    assert_eq!(text_at(&after, &["adopted_by_kind"]).as_deref(), Some("script"), "it never says that it was a person");
    assert!(text_at(&after, &["adopted_at"]).unwrap().ends_with('Z'));
    // It is a change of the project like others, so that it can be taken back.
    ran(&base, &["journal", "undo"]);
    assert_eq!(custody().0, before);
    close();
    let (exit, shown) = typed_by_person(&base, &adopt);
    assert_eq!(exit, ExitCode::Success, "{shown:?}");
    assert_eq!(text_at(&custody().0, &["adopted_by_kind"]).as_deref(), Some("human"));

    // The same with a frame, and nothing that is made with it is marked.
    let made = ran(&base, &["align", "create-frame", "--name", "jig", "--mode", "nested"]);
    let frame = || at(&arr(at(&ran(&base, &["align", "list-frames"]), &["frames"]))[0], &[]).clone();
    let (jig, id) = (frame(), text_at(&made, &["id"]).unwrap());
    assert_eq!(text_at(&jig, &["custody", "kind"]).as_deref(), Some("script"));
    assert_eq!((at(&jig, &["warnings"]), at(&made, &["warnings"])), (&V::Arr(vec![]), &V::Arr(vec![])));
    let pair = |p: [f64; 3]| {
        obj(&[("measured", V::Arr(p.map(V::Num).to_vec())), ("reference", V::Arr(p.map(V::Num).to_vec()))])
    };
    let pairs = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(pair).to_vec();
    let locks = V::Arr(vec![s("rz")]);
    let run = [("pairs", V::Arr(pairs)), ("dof_locks", locks), ("lock_frame", s("jig"))];
    assert!(!format!("{:?}", done(&base, "align.run_point_pairs@1", &run)).contains("adopted"));
    let digest = text_at(&jig, &["digest"]).unwrap();
    ran(&base, &["align", "adopt-alignment", "--alignment", &id, "--expected-digest", &digest]);
    assert_eq!(text_at(&frame(), &["custody", "adopted_by_kind"]).as_deref(), Some("script"));
    close();
    // An agent, on its own branch: also what it made itself.
    let program = Composition::workspace().unwrap();
    let mut agent = InProcessHost::with_agent(plain_host(), "Claude", both(&base), program).unwrap();
    agent.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut agent = tracker(agent.into_transport());
    let mut ask = |command: &str, params: &[(&str, V)]| {
        let e = send(&mut agent, command, obj(params));
        assert_eq!(e.error, None, "{command}");
        e.result.unwrap()
    };
    let row = ["1", "0", "0", "5", "0", "1", "0", "0", "0", "0", "1", "0", "0", "0", "0", "1"].map(s);
    let made = ask(
        "align.set_matrix@1",
        &[
            ("form", s("matrix4")),
            ("order", s("row_major")),
            ("length_unit", s("mm")),
            ("direction", s("data_to_reference")),
            ("matrix", V::Arr(row.to_vec())),
        ],
    );
    let id = text_at(&made, &["alignment"]).unwrap();
    let before = ask("align.get_alignment@1", &[("id", s(&id))]);
    assert_eq!(text_at(&before, &["custody", "kind"]).as_deref(), Some("agent"));
    assert!(text_at(&before, &["custody", "session"]).is_some());
    let digest = text_at(&before, &["digest"]).unwrap();
    ask("align.adopt_alignment@1", &[("alignment", s(&id)), ("expected_digest", s(&digest))]);
    let after = ask("align.get_alignment@1", &[("id", s(&id))]);
    assert_eq!(text_at(&after, &["custody", "adopted_by_kind"]).as_deref(), Some("agent"), "{after:?}");
    drop(agent);
    std::fs::remove_dir_all(base).unwrap();
}

/// A number that is written as its bits.
fn f64_of(v: &V) -> f64 {
    let V::Str(bits) = v else { panic!("{v:?}") };
    f64::from_bits(u64::from_str_radix(bits.trim_start_matches("0x"), 16).unwrap())
}

/// A length with a unit is converted once, also when `--unit` names the same unit: 10 mm became 0.01 mm.
#[test]
fn a_length_with_a_unit_is_not_converted_twice() {
    let base = project("frame-units");
    let typed_as = |name: &str, unit: Option<&str>| {
        let mut argv = vec!["align", "create-frame", "--name", name, "--mode", "nested"];
        argv.extend(["--translate", "10mm", "--translate", "0mm", "--translate", "0mm"]);
        argv.extend(unit.into_iter().flat_map(|u| ["--unit", u]));
        typed(&base, &argv)
    };
    let x = |made: &V, key: &str| f64_of(&arr(at(made, &[key, "t"]))[0]);
    for (name, unit) in [("a", Some("mm")), ("b", None)] {
        let (exit, env) = typed_as(name, unit);
        assert_eq!(exit, ExitCode::Success, "{:?}", env.error);
        assert_eq!(x(&env.result.unwrap(), "transform"), 0.01, "{unit:?}");
    }
    // As an agent sends it: with units, as plain numbers, and one of each.
    let stated = |v: &str| obj(&[("value", s(v)), ("unit", s("mm"))]);
    let zero = V::Num(0.0);
    for (name, lengths, unit) in [
        ("c", [stated("10"), stated("0"), stated("0")], Some("mm")),
        ("d", [stated("10"), zero.clone(), zero.clone()], Some("mm")),
        ("e", [V::Num(10.0), zero.clone(), zero.clone()], Some("mm")),
        ("f", [V::Num(0.01), zero.clone(), zero.clone()], None),
        ("g", [stated("10"), zero.clone(), zero], Some("in")),
    ] {
        let lengths = V::Arr(lengths.to_vec());
        let mut call = vec![("name", s(name)), ("mode", s("nested")), ("translate", lengths)];
        call.extend(unit.map(|u| ("unit", s(u))));
        assert_eq!(x(&done(&base, "align.create_frame@1", &call), "transform"), 0.01, "{name}");
    }
    // A rotation has no unit, and may say so.
    let one = |v: &str| obj(&[("value", s(v)), ("unit", s("1"))]);
    let row = |a, b, c| V::Arr(vec![one(a), one(b), one(c)]);
    let turned = V::Arr(vec![row("0", "-1", "0"), row("1", "0", "0"), row("0", "0", "1")]);
    let lengths = V::Arr(["10", "0", "0"].map(stated).to_vec());
    let call = [("name", s("h")), ("mode", s("nested")), ("translate", lengths), ("rotation", turned)];
    assert_eq!(x(&done(&base, "align.create_frame@1", &call), "transform"), 0.01);
    let (exit, env) = typed_as("no", Some("in"));
    assert!(exit != ExitCode::Success && format!("{env:?}").contains("every length has its own unit"), "{env:?}");
    refused(
        &base,
        "align.create_frame@1",
        &[("name", s("no")), ("mode", s("nested")), ("unit", s("furlong"))],
        "furlong",
    );
    // Read again from the journal, the frames are where they were made.
    let listed = ran(&base, &["align", "list-frames"]);
    assert_eq!(arr(at(&listed, &["frames"])).len(), 8);
    for row in arr(at(&listed, &["frames"])) {
        assert_eq!(x(row, "root_transform"), 0.01);
    }
    // A zero needs no unit, so it contradicts none.
    let zero = ["--mode", "nested", "--translate", "10mm", "--translate", "0", "--translate", "0", "--unit", "mm"];
    let (_, env) = typed(&base, &[&["align", "create-frame", "--name", "z"][..], &zero].concat());
    assert_eq!(x(&env.result.unwrap_or_else(|| panic!("{:?}", env.error)), "transform"), 0.01);
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// Six points on three faces of a block, each a set of its own, and the block turned and moved.
fn six_points(base: &Path) -> (Vec<(String, P3, P3)>, Pose) {
    let moved = Pose::new([0.2, 1.0, -0.3], 0.01, [4e-4, -3e-4, 2e-4]);
    let rows: [(P3, P3); 6] = [
        ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.1, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.08, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, -0.02], [0.0, 1.0, 0.0]),
        ([0.1, 0.0, -0.02], [0.0, 1.0, 0.0]),
        ([0.0, 0.04, -0.02], [1.0, 0.0, 0.0]),
    ];
    let one = |(i, (p, n)): (usize, (P3, P3))| (given(base, &format!("p{i}"), &[moved.apply(p)]), p, n);
    (rows.into_iter().enumerate().map(one).collect(), moved)
}
/// The parameters of `align.run_321_iterative@1` and `align.run_rps_vector@1` for these points.
fn rps_calls(points: &[(String, P3, P3)]) -> [(&'static str, Vec<(&'static str, V)>); 2] {
    let group = |r: std::ops::Range<usize>| {
        let row =
            |(id, p, n): &(String, P3, P3)| obj(&[("point", s(id)), ("nominal", point(*p)), ("direction", point(*n))]);
        V::Arr(points[r].iter().map(row).collect())
    };
    let row = |(i, (id, p, n)): (usize, &(String, P3, P3))| {
        let source = obj(&[("Hit", obj(&[("element", s(id))]))]);
        let name = s(&format!("n{i}"));
        let (nominal, vector) = (point(*p), point(*n));
        obj(&[("name", name), ("nominal", nominal), ("vector", vector), ("locked", V::Bool(true)), ("source", source)])
    };
    let all = V::Arr(points.iter().enumerate().map(row).collect());
    [
        (
            "align.run_321_iterative@1",
            vec![("primary", group(0..3)), ("secondary", group(3..5)), ("tertiary", group(5..6))],
        ),
        ("align.run_rps_vector@1", vec![("points", all)]),
    ]
}

/// Both RPS commands in a project: a dry run keeps nothing, a run is there when the project is opened again, and what
/// is saved from it runs on the points of the next part.
#[test]
fn rps_runs_in_a_project() {
    let base = project("align-rps");
    let (points, moved) = six_points(&base);
    let truth: Vec<P3> = points.iter().map(|p| p.1).collect();
    let listed = |base: &Path| arr(&done(base, "align.list_alignments@1", &[])).len();
    for (k, (command, call)) in rps_calls(&points).into_iter().enumerate() {
        let entries = || journal_headers(&base.join("p")).len();
        let before = entries();
        close();
        let argv = ["align", &command[6..command.len() - 2].replace('_', "-")].map(str::to_string);
        let json = String::from_utf8(fid_canon::to_canonical_bytes(&obj(&call)).unwrap()).unwrap();
        let (exit, dry) = typed_with(
            host(plain_host(), PortKind::Cli, both(&base)),
            &[&argv[0], &argv[1], "--dry-run", "--params", "-"],
            &json,
        );
        assert_eq!((exit, dry.outcome), (ExitCode::Success, Outcome::DryRun), "{:?}", dry.error);
        assert_eq!(entries(), before);
        // The same as a parameter would say `committed` with nothing kept.
        refused(&base, command, &[&call[..], &[("dry_run", V::Bool(true))]].concat(), "--dry-run");

        let made = done(&base, command, &call);
        assert!(miss(&Pose::of(&made), &moved, &truth) < 1e-9, "{command}");
        close();
        assert_eq!(listed(&base), 2 * k + 1, "{command}: read again from the journal");
        let id = text_at(&made, &["id"]).unwrap();
        done(&base, "align.save_alignment@1", &[("alignment", s(&id)), ("name", s(&format!("jig{k}")))]);
        close();
        let recalled = done(&base, "align.recall_alignment@1", &[("name", s(&format!("jig{k}")))]);
        assert_eq!(text_at(&recalled, &["status"]).as_deref(), Some("ok"), "{recalled:?}");
        close();
        assert_eq!(listed(&base), 2 * k + 2);
    }
    close();
    std::fs::remove_dir_all(base).unwrap();
}

/// The first alignment of a new project, whose points no alignment has used yet, as typed.
#[test]
fn an_rps_can_be_the_first_alignment_of_a_project() {
    for which in 0..2 {
        let base = project(&format!("first-rps-{which}"));
        let (points, moved) = six_points(&base);
        let truth: Vec<P3> = points.iter().map(|p| p.1).collect();
        let (command, call) = rps_calls(&points)[which].clone();
        let json = String::from_utf8(fid_canon::to_canonical_bytes(&obj(&call)).unwrap()).unwrap();
        let name = command[6..command.len() - 2].replace('_', "-");
        let cli = host(plain_host(), PortKind::Cli, both(&base));
        let (exit, env) = typed_with(cli, &["align", &name, "--params", "-"], &json);
        assert_eq!(exit, ExitCode::Success, "{command}: {:?}", env.error);
        assert!(miss(&Pose::of(&env.result.unwrap()), &moved, &truth) < 1e-9, "{command}");
        close();
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// JSON knows -0, and the journal writes it as 0. What a command makes has to be the same from both.
#[test]
fn a_negative_zero_does_not_close_the_project() {
    let base = project("minus-zero");
    let (points, _) = six_points(&base);
    let zero = |x: f64| V::Num(if x == 0.0 { -0.0 } else { x });
    let row = |p: P3| V::Arr(p.map(zero).to_vec());
    let turn = V::Arr([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(row).to_vec());
    let frame = [("name", s("z")), ("mode", s("nested")), ("rotation", turn), ("translate", row([0.0, 0.0, 0.0]))];
    done(&base, "align.create_frame@1", &frame);
    for (command, call) in rps_calls(&points) {
        fn minus(v: &V) -> V {
            match v {
                V::Num(x) if *x == 0.0 => V::Num(-0.0),
                V::Arr(a) => V::Arr(a.iter().map(minus).collect()),
                V::Obj(o) => V::Obj(o.iter().map(|(k, v)| (k.clone(), minus(v))).collect()),
                v => v.clone(),
            }
        }
        let call: Vec<_> = call.iter().map(|(k, v)| (*k, minus(v))).collect();
        done(&base, command, &call);
    }
    let pair = |p: P3| obj(&[("measured", row(p)), ("reference", row(p))]);
    let pairs = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(pair).to_vec();
    done(&base, "align.run_point_pairs@1", &[("pairs", V::Arr(pairs))]);
    close();
    assert_eq!(arr(at(&done(&base, "align.list_frames@1", &[]), &["frames"])).len(), 1);
    assert_eq!(arr(&done(&base, "align.list_alignments@1", &[])).len(), 3);
    close();
    std::fs::remove_dir_all(base).unwrap();
}
