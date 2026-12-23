//! `UNC.MODEL.CONTRIB.FEAT` on a real project with the shipped program: points, a fitted circle, the model that
//! `unc.derive_circle_model@1` makes of it, and the uncertainty of a diameter from that model.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::Dispatch;
use fid_cli::gate::PreSend;
use fid_cli::{target, ExitCode};
use fid_compose::{workspace_tree, HostConnector, ProjectRef};
use fid_store::OpenMode;
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::{Envelope, Outcome};
use std::path::PathBuf;
use std::time::Duration;

const DERIVE: &str = "unc.derive_circle_model@1";
const MAP: &str = r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false},{"field":"nominal","header":"nominal","required":false}]}"#;

/// A coordinate, and two deviations from a nominal length.
const FILE: &str = "characteristic_id;actual;unit;lsl;usl;nominal\nX1;-300.001;mm;-301;-299;-300\nX2;0.004;mm;-0.005;0.005;\nX3;0.004;mm;0.001;0.005;300\nX4;0.004;mm;-0.005;;\nX5;300.001;mm;-0.01;0.01;300\nX6;20000.001;mm;19999;20001;20000\nX7;300.001;mm;-0.01;0.01;\n";

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn n(x: f64) -> CValue {
    CValue::Num(x)
}

fn nums(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| n(*x)).collect())
}

fn number(v: &CValue, path: &[&str]) -> f64 {
    match path.iter().fold(v, |v, k| if let CValue::Obj(o) = v { &o[*k] } else { panic!("{k} {v:?}") }) {
        CValue::Num(x) => *x,
        CValue::Str(s) => s.parse().unwrap(),
        v => panic!("{path:?} {v:?}"),
    }
}

fn texts(v: &CValue, key: &str) -> Vec<String> {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let CValue::Arr(a) = &o[key] else { panic!("{key}") };
    a.iter().map(|t| if let CValue::Str(t) = t { t.clone() } else { panic!("{t:?}") }).collect()
}

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    fn new(name: &str) -> Project {
        let p = Project(temp_dir(name));
        new_project(&p.0);
        p
    }

    /// A call in a session of its own, so everything comes back from the journal.
    fn call(&self, person: bool, command: &str, params: &[(&str, CValue)]) -> Envelope {
        send(&mut self.open(person), command, obj(params))
    }

    fn open(&self, person: bool) -> Track {
        let root = |id: &str, kind: &str, dir: PathBuf| {
            obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
        };
        let all = vec![root("work", "export", self.0.clone()), root("in", "import", self.0.clone())];
        let roots = Roots::from_value(&CValue::Arr(all)).unwrap();
        let mut h = host(if person { confirming_host() } else { plain_host() }, PortKind::Cli, roots);
        if person {
            h.confirm_human().unwrap();
        }
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    }

    fn done(&self, person: bool, command: &str, params: &[(&str, CValue)]) -> CValue {
        let e = self.call(person, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    }

    fn refused(&self, params: &[(&str, CValue)]) -> String {
        let before = journal_headers(&self.0.join("p")).len();
        let e = self.call(false, DERIVE, params);
        assert!(!matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
        assert_eq!(journal_headers(&self.0.join("p")).len(), before);
        format!("{e:?}")
    }

    fn points(&self, points: &[[f64; 3]]) -> String {
        let rows = CValue::Arr(points.iter().map(|p| nums(p)).collect());
        text_at(&self.done(false, "geo.create_point_set@1", &[("name", s("points")), ("points", rows)]), &["element"])
            .unwrap()
    }

    fn fit(&self, command: &str, points: &str, more: &[(&str, CValue)]) -> CValue {
        self.done(false, command, &[&[("element", s(points)), ("name", s("bore"))], more].concat())
    }

    fn circle(&self, points: &[[f64; 3]]) -> String {
        text_at(&self.fit("fit.ls_circle3@1", &self.points(points), &[]), &["element"]).unwrap()
    }

    fn derive(&self, circle: &str, u_point: f64, more: &[(&str, CValue)]) -> CValue {
        let params = [("element", s(circle)), ("name", s("bore-ls")), ("u_point", n(u_point))];
        self.done(false, DERIVE, &[&params, more].concat())
    }

    /// The command as typed, with the project named in the working directory.
    fn typed(&self, words: &[&str]) -> (ExitCode, Envelope) {
        struct NoFiles;
        impl HandleReader for NoFiles {
            fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
                Err("no files here".to_string())
            }
        }
        let argv: Vec<String> =
            words.iter().chain(&["--project", "root:work/p", "--json"]).map(|w| w.to_string()).collect();
        let tree = workspace_tree().unwrap();
        let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
        let d = Dispatch {
            tree: &tree,
            version: "0.0.1",
            args: &mut args,
            gate: &PreSend,
            timeout: Duration::from_secs(60),
        };
        let (mut out, mut err) = (vec![], vec![]);
        let connector = host(plain_host(), PortKind::Cli, roots("work", "export", &self.0));
        let connector = Box::new(HostConnector::new(connector).unwrap());
        let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
        let exit = target::run(d, &argv, None, connector, clock, keys, &mut (), &mut out, &mut err);
        (exit, Envelope::decode(out.strip_suffix(b"\n").unwrap()).unwrap())
    }
}

/// Points at these angles in degrees and radial deviations, on a circle of 10 mm radius in a tilted plane.
fn tilted(angles: &[f64], d: impl Fn(usize) -> f64) -> Vec<[f64; 3]> {
    let (u, v) = ([2.0 / 3.0, 2.0 / 3.0, 1.0 / 3.0], [-2.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0]);
    let at = |(i, a): (usize, &f64)| {
        let ((y, x), r) = (a.to_radians().sin_cos(), 0.01 + d(i));
        [0, 1, 2].map(|k| [0.1, -0.05, 0.02][k] + r * (x * u[k] + y * v[k]))
    };
    angles.iter().enumerate().map(at).collect()
}

fn even(n: usize) -> Vec<f64> {
    (0..n).map(|i| 360.0 * i as f64 / n as f64).collect()
}

fn near(got: f64, want: f64, relative: f64) {
    assert!((got / want - 1.0).abs() < relative, "{got:e} {want:e}");
}

/// AC-1: from the points to the uncertainty of the diameter, with what each answer gives for the next call.
#[test]
fn from_points_to_the_uncertainty_of_a_diameter() {
    let p = Project::new("circle-chain");
    let circle = p.circle(&tilted(&even(8), |_| 0.0));
    let (exit, typed) =
        p.typed(&["unc", "derive-circle-model", "--element", &circle, "--name", "bore-ls", "--u-point", "0.001mm"]);
    assert_eq!((exit, &typed.outcome), (ExitCode::Success, &Outcome::Computed), "{typed:?}");
    let made = typed.result.unwrap();
    let u = 2e-6 / 8f64.sqrt();
    near(number(&made, &["u_diameter"]), u, 1e-9);
    near(number(&made, &["factor"]), 2.0 / 8f64.sqrt(), 1e-9);
    near(number(&made, &["largest_gap"]), std::f64::consts::FRAC_PI_4, 1e-9);
    assert_eq!(number(&made, &["points"]), 8.0);
    let assumed = texts(&made, "assumptions");
    assert!(assumed[0].contains("independent") && assumed[0].contains("u_common") && assumed.len() == 2);
    assert!(texts(&made, "doubts").is_empty());
    // The same call gives the same model.
    assert_eq!(p.derive(&circle, 1e-6, &[]), made);

    std::fs::write(p.0.join("map.json"), MAP).unwrap();
    let csv = "characteristic_id;actual;unit;lsl;usl\nC01;20.004;mm;19.99;20.01\n";
    std::fs::write(p.0.join("one.csv"), csv).unwrap();
    let import = [
        ("source", s("root:in/one.csv")),
        ("map", s("root:in/map.json")),
        ("source_software", s("Other CMM")),
        ("source_version", s("1")),
        ("create_missing", CValue::Bool(true)),
    ];
    p.done(false, "import.results_csv@1", &import);
    let member = |k: &str| if let CValue::Obj(o) = &made { o[k].clone() } else { panic!() };
    let stored = p.done(false, "unc.create_model@1", &[("inline", member("model"))]);
    assert_eq!(text_at(&stored, &["digest"]), text_at(&made, &["model_digest"]));
    let bind = [("model", member("reference")), ("chars", CValue::Arr(vec![s("C01")])), ("map", member("map"))];
    p.done(true, "unc.bind_model@1", &bind);
    let got = p.done(false, "unc.propagate_auto@1", &[("result", s("C01")), ("seed", n(7.0))]);
    assert_eq!(text_at(&got, &["statement", "method"]).as_deref(), Some("LPU"), "{got:?}");
    near(number(&got, &["uncertainty", "U"]), 2.0 * u, 1e-9);
    near(number(&got, &["y"]), 0.020004, 1e-15);
}

/// AC-2: the factor is what the fits themselves do when single points move, for an uneven arrangement in a tilted
/// plane. What is left out is of the order of the residuals over the radius, here 3e-5 with a form of 0.3 um.
#[test]
fn the_factor_is_that_of_the_fits() {
    let p = Project::new("circle-factor");
    let mut t = p.open(false);
    let mut done = |command: &str, params: &[(&str, CValue)]| {
        let e = send(&mut t, command, obj(params));
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    };
    let angles = [0.0, 12.0, 31.0, 77.0, 90.0, 150.0, 171.0];
    let form = [1e-7, -2e-7, 0.0, 3e-7, -1e-7, 1e-7, -2e-7];
    let normal = nums(&[1.0 / 3.0, -2.0 / 3.0, 2.0 / 3.0]);
    for (command, more) in [("fit.ls_circle3@1", vec![]), ("fit.ls_circle2@1", vec![("plane_normal", normal)])] {
        for (size, within) in [(0.0, 1e-6), (1.0, 1e-4)] {
            let mut fit = |moved: Option<(usize, f64)>| {
                let of = |i: usize| size * form[i] + moved.filter(|(k, _)| *k == i).map_or(0.0, |(_, d)| d);
                let rows = CValue::Arr(tilted(&angles, of).iter().map(|p| nums(p)).collect());
                let points = done("geo.create_point_set@1", &[("name", s("points")), ("points", rows)]);
                let points = text_at(&points, &["element"]).unwrap();
                done(command, &[&[("element", s(&points)), ("name", s("bore"))], &more[..]].concat())
            };
            let mut diameter = |step| 2.0 * number(&fit(Some(step)), &["feature", "r"]);
            let slopes = (0..angles.len()).map(|i| (diameter((i, 1e-8)) - diameter((i, -1e-8))) / 2e-8);
            let want = slopes.map(|s| s * s).sum::<f64>().sqrt();
            let circle = text_at(&fit(None), &["element"]).unwrap();
            let made = done(DERIVE, &[("element", s(&circle)), ("name", s("m")), ("u_point", n(1e-6))]);
            near(number(&made, &["factor"]), want, within);
            near(number(&made, &["largest_gap"]), 189f64.to_radians(), 1e-4);
            near(number(&made, &["u_diameter"]), want * 1e-6, within);
        }
    }
}

/// AC-3.
#[test]
fn a_shared_part_is_an_input_of_its_own() {
    let p = Project::new("circle-common");
    let circle = p.circle(&tilted(&even(8), |_| 0.0));
    let made = p.derive(&circle, 1e-6, &[("u_common", n(5e-7)), ("semver", s("1.1.0"))]);
    near(number(&made, &["u_diameter"]), (4e-12 / 8.0 + 1e-12_f64).sqrt(), 1e-9);
    assert_eq!(texts(&made, "map"), ["points:value", "common:model"]);
    let assumed = texts(&made, "assumptions");
    assert!(assumed[0].contains("same shared error") && !assumed.iter().any(|a| a.contains("taken as independent")));
    assert!(text_at(&made, &["reference"]).unwrap().starts_with("um:bore-ls@1.1.0#sha256:"));
    let checked = p.done(false, "unc.validate_model@1", &[("inline", s(&text_at(&made, &["model"]).unwrap()))]);
    assert!(texts(&checked, "findings").is_empty(), "{checked:?}");
}

/// AC-4.
#[test]
fn what_does_not_follow_from_the_points_is_refused() {
    let p = Project::new("circle-refused");
    let on = tilted(&even(12), |i| if i == 5 { 1e-3 } else { 1e-7 * (i % 3) as f64 });
    let points = p.points(&on);
    let of = |made: CValue| text_at(&made, &["element"]).unwrap();
    let circle = of(p.fit("fit.ls_circle3@1", &points, &[]));
    let ask = |element: &str, u: Option<f64>| {
        let mut params = vec![("element", s(element)), ("name", s("m"))];
        params.extend(u.map(|u| ("u_point", n(u))));
        p.refused(&params)
    };
    let none = ask(&circle, None);
    assert!(none.contains("a required member is missing"), "{none}");
    assert!(ask(&circle, Some(0.0)).contains("bad_uncertainty"));
    assert!(ask(&circle, Some(-1e-6)).contains("u_point"));
    let normal = ("plane_normal", nums(&[1.0 / 3.0, -2.0 / 3.0, 2.0 / 3.0]));
    let zone = of(p.fit("fit.mz_circle2@1", &points, std::slice::from_ref(&normal)));
    assert!(ask(&zone, Some(1e-6)).contains("not_least_squares"));
    let plane = of(p.fit("fit.ls_plane@1", &points, &[]));
    assert!(ask(&plane, Some(1e-6)).contains("not_a_circle"));
    assert!(ask(&points, Some(1e-6)).contains("not_a_circle"));
    let fixed = of(p.fit("fit.ls_circle2@1", &points, &[normal, ("radius", n(0.01))]));
    assert!(ask(&fixed, Some(1e-6)).contains("fixed_radius"));
    let policy =
        [("fit", s("fit.circle3.ls")), ("policy", s("robust_scale")), ("k", n(2.0)), ("max_iterations", n(20.0))];
    let rejected = p.fit("fit.reject_outliers@1", &points, &policy);
    assert!(number(&rejected, &["rejection", "excluded_count"]) > 0.0, "{rejected:?}");
    assert!(ask(&of(rejected), Some(1e-6)).contains("points_left_out"));
    // Four holes on a pitch circle.
    let holes: Vec<String> = [0.0, 90.0, 180.0, 270.0]
        .map(|a: f64| {
            let (y, x) = a.to_radians().sin_cos();
            let hole = even(4).into_iter().map(|b| b.to_radians().sin_cos());
            p.circle(&hole.map(|(v, u)| [0.03 * x + 0.002 * u, 0.03 * y + 0.002 * v, 0.0]).collect::<Vec<_>>())
        })
        .to_vec();
    let centres = [
        ("inputs", CValue::Arr(holes.iter().map(|h| s(h)).collect())),
        ("primitive", s("circle3")),
        ("name", s("pitch")),
    ];
    let pitch = of(p.done(false, "construct.fit_centres@1", &centres));
    let why = ask(&pitch, Some(1e-6));
    assert!(why.contains("not_least_squares") && why.contains("construct"), "{why}");
    let named = |name: &str| p.refused(&[("element", s(&circle)), ("name", s(name)), ("u_point", n(1e-6))]);
    assert!(named("Bore 1").contains("name"));
}

/// AC-5 and AC-6: 200 points, whose scatter is compared with the given uncertainty.
#[test]
fn points_that_scatter_more_are_named() {
    let p = Project::new("circle-scatter");
    // One sign after the other: a scatter of 10 um and nothing that a circle could follow.
    let circle = p.circle(&tilted(&even(200), |i| if i % 2 == 0 { 1e-5 } else { -1e-5 }));
    let made = p.derive(&circle, 1e-6, &[]);
    near(number(&made, &["scatter"]), 1e-5 * (200.0 / 197.0_f64).sqrt(), 1e-6);
    near(number(&made, &["factor"]), 2.0 / 200f64.sqrt(), 1e-6);
    let doubts = texts(&made, "doubts");
    assert!(doubts.len() == 1 && doubts[0].contains("scatter"), "{doubts:?}");
    assert!(texts(&p.derive(&circle, 1e-5, &[]), "doubts").is_empty());
    // Three points have no scatter.
    let three = p.derive(&p.circle(&tilted(&even(3), |_| 0.0)), 1e-6, &[]);
    assert!(text_at(&three, &["scatter"]).is_none() && texts(&three, "doubts").is_empty());
}

/// AC-7 and AC-8.
#[test]
fn a_straight_line_that_does_not_hold_is_refused() {
    let p = Project::new("circle-linear");
    let arc = p.circle(&tilted(&[0.0, 7.75, 15.5, 23.25, 31.0], |_| 0.0));
    let ask = |circle: &str, u: f64| [("element", s(circle)), ("name", s("m")), ("u_point", n(u))];
    assert!(p.refused(&ask(&arc, 1e-4)).contains("not_linear"));
    near(number(&p.derive(&arc, 1e-6, &[]), &["u_diameter"]), 5.78e-5, 1e-2);
    // A unit that was forgotten: 1 mm typed as 1 m.
    let whole = p.circle(&tilted(&even(8), |_| 0.0));
    assert!(p.refused(&ask(&whole, 1.0)).contains("not_linear"));

    let normal = [1.0 / 3.0, -2.0 / 3.0, 2.0 / 3.0];
    let mut wavy = tilted(&even(8), |_| 0.0);
    for (i, point) in wavy.iter_mut().enumerate() {
        (0..3).for_each(|k| point[k] += normal[k] * if i % 2 == 0 { 1e-3 } else { -1e-3 });
    }
    let made = p.derive(&p.circle(&wavy), 1e-6, &[]);
    near(number(&made, &["out_of_plane"]), 1e-3 * 1.6f64.sqrt(), 1e-6);
    let doubts = texts(&made, "doubts");
    assert!(doubts.len() == 1 && doubts[0].contains("out of the plane"), "{doubts:?}");
}

/// The definition says what the handler gives.
#[test]
fn the_answer_fits_its_schema() {
    let p = Project::new("circle-schema");
    let made = p.derive(&p.circle(&tilted(&even(5), |_| 0.0)), 1e-6, &[]);
    let (sphere, plane) = (p.sphere([0.0; 3]), p.plane([0.0, 0.0, 0.05], 0.0));
    let known = [("u_first", 1e-6), ("u_second", 1e-6), ("tilt", 1e-5), ("correlation", 0.5)];
    let distance = p.done(false, DISTANCE, &pair(&sphere, &plane, &known));
    let tilts = [("tilt_first", 1e-5), ("tilt_second", 1e-5), ("correlation", 0.0)];
    let angle = p.done(false, ANGLE, &pair(&plane, &p.line([0.0; 3], 0.4), &tilts));
    let defs = fid_unc_fit::command_defs().unwrap();
    for (def, made) in defs.iter().zip([made, distance, angle]) {
        assert!(conforms(&def.result_schema, &made), "{made:?}");
    }
}

// ------------------------------------------------------------------ two features (UNC.MODEL.CONTRIB.PAIR)

const DISTANCE: &str = "unc.derive_distance_model@1";
const ANGLE: &str = "unc.derive_angle_model@1";
/// Three directions at right angles to each other, none along an axis.
const AXES: [[f64; 3]; 3] =
    [[2.0 / 3.0, 2.0 / 3.0, 1.0 / 3.0], [-2.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0], [1.0 / 3.0, -2.0 / 3.0, 2.0 / 3.0]];

/// `at` plus the sum of `by[i]` along the axes.
fn moved(at: [f64; 3], by: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|k| at[k] + (0..3).map(|i| by[i] * AXES[i][k]).sum::<f64>())
}

fn pair(first: &str, second: &str, more: &[(&'static str, f64)]) -> Vec<(&'static str, CValue)> {
    let mut out = vec![("first", s(first)), ("second", s(second)), ("name", s("pair"))];
    out.extend(more.iter().map(|(k, x)| (*k, n(*x))));
    out
}

impl Project {
    fn fitted(&self, command: &str, points: &[[f64; 3]]) -> String {
        text_at(&self.fit(command, &self.points(points), &[]), &["element"]).unwrap()
    }

    fn sphere(&self, c: [f64; 3]) -> String {
        let ends = [0, 1, 2].map(|i| [5e-3, -5e-3].map(|r| moved(c, [0, 1, 2].map(|k| if k == i { r } else { 0.0 }))));
        self.fitted("fit.ls_sphere@1", &ends.concat())
    }

    /// A plane through 4 corners about `c`, across the third axis turned by `tilt` about the second one.
    fn plane(&self, c: [f64; 3], tilt: f64) -> String {
        let corner = |(x, y): (f64, f64)| moved(c, [x * tilt.cos(), y, -x * tilt.sin()]);
        let corners = [(0.01, 0.02), (-0.01, 0.02), (-0.01, -0.02), (0.01, -0.02)];
        self.fitted("fit.ls_plane@1", &corners.map(corner))
    }

    /// A line through `c` along the first axis turned by `tilt` about the second one.
    fn line(&self, c: [f64; 3], tilt: f64) -> String {
        let at = |x: f64| moved(c, [x * tilt.cos(), 0.0, -x * tilt.sin()]);
        self.fitted("fit.ls_line3@1", &[-0.02, 0.0, 0.02].map(at))
    }

    fn refused_by(&self, command: &str, params: &[(&str, CValue)]) -> String {
        let before = journal_headers(&self.0.join("p")).len();
        let e = self.call(false, command, params);
        assert!(!matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
        assert_eq!(journal_headers(&self.0.join("p")).len(), before);
        format!("{e:?}")
    }
}

/// AC-1: from two spheres to the uncertainty of the distance between their centres.
#[test]
fn from_two_spheres_to_the_uncertainty_of_their_distance() {
    let p = Project::new("pair-chain");
    let c = [0.1, -0.05, 0.02];
    let (a, b) = (p.sphere(c), p.sphere(moved(c, [0.03, 0.0, 0.04])));
    let ask = |r: f64| pair(&a, &b, &[("u_first", 1e-6), ("u_second", 2e-6), ("correlation", r)]);
    let alone = p.done(false, DISTANCE, &ask(0.0));
    near(number(&alone, &["distance"]), 0.05, 1e-12);
    near(number(&alone, &["u_distance"]), 5f64.sqrt() * 1e-6, 1e-12);
    assert!(texts(&alone, "assumptions")[0].contains("independent") && text_at(&alone, &["lever"]).is_none());
    let made = p.done(false, DISTANCE, &ask(0.5));
    let u = 3f64.sqrt() * 1e-6;
    near(number(&made, &["u_distance"]), u, 1e-12);
    assert!(texts(&made, "assumptions")[0].contains("stated correlation") && texts(&made, "doubts").is_empty());

    std::fs::write(p.0.join("map.json"), MAP).unwrap();
    let csv = "characteristic_id;actual;unit;lsl;usl\nC01;50.004;mm;49.99;50.01\n";
    std::fs::write(p.0.join("one.csv"), csv).unwrap();
    let import = [
        ("source", s("root:in/one.csv")),
        ("map", s("root:in/map.json")),
        ("source_software", s("Other CMM")),
        ("source_version", s("1")),
        ("create_missing", CValue::Bool(true)),
    ];
    p.done(false, "import.results_csv@1", &import);
    let member = |k: &str| if let CValue::Obj(o) = &made { o[k].clone() } else { panic!() };
    let checked = p.done(false, "unc.validate_model@1", &[("inline", member("model"))]);
    assert!(texts(&checked, "findings").is_empty(), "{checked:?}");
    p.done(false, "unc.create_model@1", &[("inline", member("model"))]);
    let bind = [("model", member("reference")), ("chars", CValue::Arr(vec![s("C01")])), ("map", member("map"))];
    p.done(true, "unc.bind_model@1", &bind);
    let got = p.done(false, "unc.propagate_auto@1", &[("result", s("C01")), ("seed", n(7.0))]);
    assert_eq!(text_at(&got, &["statement", "method"]).as_deref(), Some("LPU"), "{got:?}");
    near(number(&got, &["uncertainty", "U"]), 2.0 * u, 1e-9);
    near(number(&got, &["y"]), 0.050004, 1e-15);
    // The same call as a person types it.
    let (exit, typed) = p.typed(&[
        "unc",
        "derive-distance-model",
        "--first",
        &a,
        "--second",
        &b,
        "--name",
        "pair",
        "--u-first",
        "0.001mm",
        "--u-second",
        "0.002mm",
        "--correlation",
        "0.5",
    ]);
    assert_eq!((exit, typed.result), (ExitCode::Success, Some(made)), "{:?}", typed.error);
}

/// AC-2.
#[test]
fn a_plane_away_from_its_centre_needs_its_direction() {
    let p = Project::new("pair-lever");
    let c = [0.1, -0.05, 0.02];
    let plane = p.plane(c, 0.0);
    let (beside, above) = (p.sphere(moved(c, [0.03, 0.0, 0.05])), p.sphere(moved(c, [0.0, 0.0, -0.05])));
    let known = [("u_first", 1e-6), ("u_second", 2e-6), ("correlation", 0.0)];
    let why = p.refused_by(DISTANCE, &pair(&beside, &plane, &known));
    assert!(why.contains("direction_unknown") && why.contains("3.000e-2 m"), "{why}");
    let with = [&known[..], &[("tilt", 1e-5)]].concat();
    let u = (1.0 + 4.0 + 0.09_f64).sqrt() * 1e-6;
    // Which of the two is the plane makes no difference to the size.
    for (first, second) in [(&beside, &plane), (&plane, &beside)] {
        let made = p.done(false, DISTANCE, &pair(first, second, &with));
        near(number(&made, &["distance"]), 0.05, 1e-9);
        near(number(&made, &["lever"]), 0.03, 1e-9);
        near(number(&made, &["u_distance"]), u, 1e-9);
        assert_eq!(texts(&made, "map"), ["first:value", "second:model", "tilt:model"]);
        assert!(texts(&made, "assumptions").iter().any(|a| a.contains("centre of its points")));
    }
    let made = p.done(false, DISTANCE, &pair(&above, &plane, &known));
    near(number(&made, &["u_distance"]), 5f64.sqrt() * 1e-6, 1e-9);
    let made = p.done(false, DISTANCE, &pair(&above, &plane, &with));
    assert!(texts(&made, "assumptions").iter().any(|a| a.contains("not in the model")), "{made:?}");
    // The centre of the one plane over another one, which is not quite parallel.
    let other = p.plane(moved(c, [0.04, 0.0, 0.05]), 1e-3);
    let made = p.done(false, DISTANCE, &pair(&other, &plane, &with));
    near(number(&made, &["distance"]), 0.05, 1e-9);
    near(number(&made, &["lever"]), 0.04, 1e-9);
    let [doubt] = texts(&made, "doubts").try_into().unwrap();
    assert!(doubt.contains("other points give another one"), "{doubt}");
    let turned = p.plane(moved(c, [0.0, 0.0, 0.05]), 0.02);
    assert!(p.refused_by(DISTANCE, &pair(&turned, &plane, &with)).contains("not_parallel"));
    // Over the centre a small tilt does nothing, and a large one is not small.
    let large = [&known[..], &[("tilt", 1e-2)]].concat();
    assert!(p.refused_by(DISTANCE, &pair(&above, &plane, &large)).contains("not_linear"));
}

/// AC-3.
#[test]
fn angles_between_planes_and_lines() {
    let p = Project::new("pair-angle");
    let c = [0.1, -0.05, 0.02];
    let (plane, tilted) = (p.plane(c, 0.0), p.plane(c, 0.3));
    let (line, axis) = (p.line(c, 0.2), p.line(c, 0.5));
    let with = |r| [("tilt_first", 1e-5), ("tilt_second", 2e-5), ("correlation", r)];
    for (first, second, angle) in
        [(&plane, &tilted, 0.3), (&line, &axis, 0.3), (&plane, &line, 0.2), (&axis, &plane, 0.5)]
    {
        for (r, part) in [(0.0, 5.0_f64), (0.5, 3.0), (-0.5, 7.0)] {
            let made = p.done(false, ANGLE, &pair(first, second, &with(r)));
            near(number(&made, &["angle"]), angle, 1e-9);
            near(number(&made, &["u_angle"]), part.sqrt() * 1e-5, 1e-12);
            assert_eq!(texts(&made, "assumptions").len(), 2, "{made:?}");
        }
    }
    let square = p.plane(c, 90f64.to_radians() - 5e-5);
    let made = p.done(false, ANGLE, &pair(&plane, &square, &with(0.0)));
    assert!(texts(&made, "doubts").iter().any(|a| a.contains("90 degrees")), "{made:?}");
}

impl Project {
    /// Eight points of a circle of 5 mm across the third axis of the world, at these heights in turn.
    fn circle2(&self, [x, y]: [f64; 2], heights: &[f64], more: &[(&str, CValue)]) -> String {
        let at = |i: usize| {
            let (sin, cos) = (i as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
            [x + 5e-3 * cos, y + 5e-3 * sin, heights[i % heights.len()]]
        };
        let normal = [("plane_normal", nums(&[0.0, 0.0, 1.0]))];
        let points = self.points(&(0..8).map(at).collect::<Vec<_>>());
        text_at(&self.fit("fit.ls_circle2@1", &points, &[&normal, more].concat()), &["element"]).unwrap()
    }

    /// Four corners about `c` across the axis `k` of the world.
    fn across(&self, c: [f64; 3], k: usize) -> Vec<[f64; 3]> {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        let corner = |(a, b): (f64, f64)| {
            let mut p = c;
            (p[i], p[j]) = (c[i] + a, c[j] + b);
            p
        };
        [(0.01, 0.02), (-0.01, 0.02), (-0.01, -0.02), (0.01, -0.02)].map(corner).to_vec()
    }

    /// Imports one value and evaluates it with the model that a command made.
    fn evaluated(&self, made: &CValue, id: &str, value: &str) -> CValue {
        std::fs::write(self.0.join("map.json"), MAP).unwrap();
        let file = format!("{id}.csv");
        std::fs::write(self.0.join(&file), format!("characteristic_id;actual;unit;lsl;usl\n{id};{value};0;100\n"))
            .unwrap();
        let import = [
            ("source", s(&format!("root:in/{file}"))),
            ("map", s("root:in/map.json")),
            ("source_software", s("Other CMM")),
            ("source_version", s("1")),
            ("create_missing", CValue::Bool(true)),
            // A file of angles alone names no length unit, and the import asks for one.
            ("unit", s("mm")),
        ];
        self.done(false, "import.results_csv@1", &import);
        let member = |k: &str| if let CValue::Obj(o) = made { o[k].clone() } else { panic!() };
        self.done(false, "unc.create_model@1", &[("inline", member("model"))]);
        let bind = [("model", member("reference")), ("chars", CValue::Arr(vec![s(id)])), ("map", member("map"))];
        self.done(true, "unc.bind_model@1", &bind);
        self.done(false, "unc.propagate_auto@1", &[("result", s(id)), ("seed", n(7.0))])
    }
}

/// REQ-010: the fit in a plane gives no height. The centre is where the points were measured, whatever plane the fit
/// went through, and where they lie at several heights it is not known.
#[test]
fn a_circle_of_a_plane_is_where_its_points_are() {
    let p = Project::new("pair-circle2");
    let known = [("u_first", 1e-6), ("u_second", 1e-6), ("correlation", 0.0)];
    let below = p.fitted("fit.ls_plane@1", &p.across([0.02, 0.01, 0.02], 2));
    let beside = p.fitted("fit.ls_plane@1", &p.across([0.5, 0.01, 0.0], 0));
    let through = [("plane_point", nums(&[0.0, 0.0, 0.1]))];
    let sphere = {
        let c = [0.05, 0.05, 0.1];
        let ends = [0, 1, 2].map(|i| [5e-3, -5e-3].map(|r| [0, 1, 2].map(|k| c[k] + if k == i { r } else { 0.0 })));
        p.fitted("fit.ls_sphere@1", &ends.concat())
    };
    for more in [&[][..], &through] {
        let circle = p.circle2([0.02, 0.01], &[0.1], more);
        let made = p.done(false, DISTANCE, &pair(&circle, &below, &known));
        near(number(&made, &["distance"]), 0.08, 1e-9);
        // 100 mm above the centre of the plane that it is beside.
        assert!(p.refused_by(DISTANCE, &pair(&circle, &beside, &known)).contains("direction_unknown"));
        let made = p.done(false, DISTANCE, &pair(&circle, &beside, &[&known[..], &[("tilt", 1e-4)]].concat()));
        near(number(&made, &["distance"]), 0.48, 1e-9);
        near(number(&made, &["lever"]), 0.1, 1e-9);
        near(number(&made, &["u_distance"]), 102f64.sqrt() * 1e-6, 1e-9);
        // The two numbers of the centre are not mixed up.
        let made = p.done(false, DISTANCE, &pair(&circle, &sphere, &known));
        near(number(&made, &["distance"]), 0.05, 1e-9);
    }
    // At two heights the distance along the axis is not known, and that across it is.
    let uneven = p.circle2([0.02, 0.01], &[0.1, 0.101], &[]);
    let why = p.refused_by(DISTANCE, &pair(&uneven, &below, &known));
    assert!(why.contains("depth_unknown") && why.contains("fit.ls_circle3@1") && why.contains("5.00e-4 m"), "{why}");
    let level = p.circle2([0.05, 0.05], &[0.1, 0.101], &[]);
    near(number(&p.done(false, DISTANCE, &pair(&uneven, &level, &known)), &["distance"]), 0.05, 1e-9);
}

/// The stored model and not only the number beside it: the factors, their signs and the correlation.
#[test]
fn what_the_models_of_a_pair_evaluate_to() {
    let p = Project::new("pair-evaluated");
    let c = [0.1, -0.05, 0.02];
    let (plane, beside) = (p.plane(c, 0.0), p.sphere(moved(c, [0.03, 0.0, 0.05])));
    let known = [("u_first", 1e-6), ("u_second", 2e-6), ("correlation", 0.5), ("tilt", 1e-4)];
    let made = p.done(false, DISTANCE, &pair(&beside, &plane, &known));
    let got = p.evaluated(&made, "D01", "50.004;mm");
    near(number(&got, &["uncertainty", "U"]), 2.0 * 12f64.sqrt() * 1e-6, 1e-9);
    let advice = texts(&got, "advice").join(" ");
    assert!(advice.contains("an arm") && !advice.contains("unc.op.product"), "{advice}");

    // An angle in degrees, as nearly every file has it.
    let made = [("tilt_first", 1e-5), ("tilt_second", 2e-5), ("correlation", 0.5)];
    let made = p.done(false, ANGLE, &[pair(&plane, &p.plane(c, 0.3), &made), vec![("semver", s("2.0.0"))]].concat());
    let got = p.evaluated(&made, "A01", "17.19;deg");
    near(number(&got, &["uncertainty", "U"]), 2.0 * 3f64.sqrt() * 1e-5, 1e-9);
    near(number(&got, &["y"]), 17.19f64.to_radians(), 1e-15);
    let budget = p.done(false, "unc.show_budget@1", &[("result", s("A01"))]);
    near(number(&budget, &["U"]), 2.0 * 3f64.sqrt() * 1e-5, 1e-9);
}

/// REQ-009: the place of the distance is named, and a doubt counts over the way between the two planes.
#[test]
fn planes_that_were_measured_beside_each_other() {
    let p = Project::new("pair-planes");
    let c = [0.1, -0.05, 0.02];
    let (plane, tilted) = (p.plane(c, 0.0), p.plane(moved(c, [0.2, 0.0, 0.05]), 8.7e-5));
    let known = [("u_first", 1e-6), ("u_second", 1e-6), ("correlation", 0.0), ("tilt", 1e-5)];
    let mut distances = Vec::new();
    for (first, second) in [(&tilted, &plane), (&plane, &tilted)] {
        let made = p.done(false, DISTANCE, &pair(first, second, &known));
        distances.push(number(&made, &["distance"]));
        assert!(texts(&made, "assumptions").iter().any(|a| a.contains("the other way round")), "{made:?}");
        let [doubt] = texts(&made, "doubts").try_into().unwrap();
        assert!(doubt.contains("over 200 mm"), "{doubt}");
    }
    near((distances[0] - distances[1]).abs(), 0.2 * 8.7e-5, 1e-3);
    for (tilt, refused) in [(9.9e-3, false), (1.01e-2, true)] {
        let other = p.plane(moved(c, [0.0, 0.0, 0.05]), tilt);
        let e = format!("{:?}", p.call(false, DISTANCE, &pair(&other, &plane, &known)));
        assert_eq!(e.contains("not_parallel"), refused, "{tilt}: {e}");
    }
    // Another fit has no centre of points that a tilt is about.
    let zone = p.fitted("fit.mz_plane@1", &p.across(c, 2));
    let above = p.sphere(moved(c, [0.0, 0.0, 0.05]));
    assert!(p.refused_by(DISTANCE, &pair(&above, &zone, &known)).contains("not_least_squares"));
}

/// Random numbers with a normal distribution, from SplitMix64 and the method of Box and Muller.
struct Draws(u64);

impl Draws {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        (-2.0 * (1.0 - self.unit()).ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
    }

    /// Errors along the three axes of two features, with the correlation `r` on each axis.
    fn two(&mut self, a: f64, b: f64, r: f64) -> [[f64; 3]; 2] {
        let mut out = [[0.0; 3]; 2];
        for k in 0..3 {
            let (x, y) = (self.normal(), self.normal());
            out[0][k] = a * x;
            out[1][k] = b * (r * x + (1.0 - r * r).sqrt() * y);
        }
        out
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|k| a[k] * b[k]).sum()
}

fn deviation(values: &[f64]) -> f64 {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    (values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (values.len() - 1) as f64).sqrt()
}

/// AC-4 and AC-5: what the models say is the spread of distances and angles between features that are moved at random.
/// The geometry is worked out here, about the axes themselves, which the commands do not know of.
#[test]
fn the_spread_of_features_moved_at_random() {
    const TRIALS: usize = 200_000;
    let p = Project::new("pair-trials");
    let c = [0.1, -0.05, 0.02];
    let mut draws = Draws(7);
    let origin = p.sphere(c);
    for (along, within) in [([0.03, 0.01, 0.04], 0.01), ([11.0 * 7f64.sqrt() * 1e-6, 0.0, 0.0], 0.02)] {
        let other = p.sphere(moved(c, along));
        let made = [("u_first", 1e-6), ("u_second", 2e-6), ("correlation", -0.5)];
        let u = number(&p.done(false, DISTANCE, &pair(&origin, &other, &made)), &["u_distance"]);
        let distance = |_| {
            let [a, b] = draws.two(1e-6, 2e-6, -0.5);
            (0..3).map(|k| (along[k] + b[k] - a[k]).powi(2)).sum::<f64>().sqrt()
        };
        near(deviation(&(0..TRIALS).map(distance).collect::<Vec<_>>()), u, within);
    }

    // A correlation along the line says nothing about the errors across it. At the limit they still do little.
    let (r, side) = (0.9, 2f64.sqrt() * 1e-6);
    let left = side * (1.0_f64 - r).sqrt();
    let along = 1.01 * 10.0 * side * side / left;
    let made = [("u_first", 1e-6), ("u_second", 1e-6), ("correlation", r)];
    let made = p.done(false, DISTANCE, &pair(&origin, &p.sphere(moved(c, [along, 0.0, 0.0])), &made));
    let distance = |_| {
        let ([a, b], [free_a, free_b]) = (draws.two(1e-6, 1e-6, r), draws.two(1e-6, 1e-6, 0.0));
        let across = |k: usize| free_b[k] - free_a[k];
        ((along + b[0] - a[0]).powi(2) + across(1).powi(2) + across(2).powi(2)).sqrt()
    };
    near(deviation(&(0..TRIALS).map(distance).collect::<Vec<_>>()), number(&made, &["u_distance"]), 0.02);

    // A plane whose height is known at its centre, and whose normal tilts about both of its axes.
    let plane = p.plane(c, 0.0);
    let over = [0.03, -0.04, 0.05];
    let made = [("u_first", 1e-6), ("u_second", 2e-6), ("correlation", 0.5), ("tilt", 5e-5)];
    let u = number(&p.done(false, DISTANCE, &pair(&p.sphere(moved(c, over)), &plane, &made)), &["u_distance"]);
    let distance = |_| {
        let [a, b] = draws.two(1e-6, 2e-6, 0.5);
        let n = [5e-5 * draws.normal(), 5e-5 * draws.normal(), 1.0];
        let from = [over[0] + a[0], over[1] + a[1], over[2] + a[2] - b[2]];
        (dot(from, n) / dot(n, n).sqrt()).abs()
    };
    near(deviation(&(0..TRIALS).map(distance).collect::<Vec<_>>()), u, 0.01);

    let direction = |angle: f64, tilts: [f64; 3]| {
        let ((s, c), n) = (angle.sin_cos(), [0.0; 3]);
        // `tilts[0]` turns it in the plane of the angle and `tilts[1]` out of it.
        let mut out = n;
        (out[0], out[1], out[2]) = (s + tilts[0] * c, tilts[1], c - tilts[0] * s);
        out
    };
    // The second one is just over the limit for this correlation.
    for (angle, within) in [(0.3, 0.01), (1.01 * 5.0 / 3f64.sqrt() * 1e-3, 0.02)] {
        let made = [("tilt_first", 1e-4), ("tilt_second", 2e-4), ("correlation", 0.5)];
        let made = p.done(false, ANGLE, &pair(&plane, &p.plane(c, angle), &made));
        let between = |_| {
            let [a, b] = draws.two(1e-4, 2e-4, 0.5);
            let (a, b) = (direction(0.0, a), direction(angle, b));
            (dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()).clamp(-1.0, 1.0).acos()
        };
        near(deviation(&(0..TRIALS).map(between).collect::<Vec<_>>()), number(&made, &["u_angle"]), within);
    }
}

/// AC-5, AC-6 and AC-7.
#[test]
fn a_pair_that_nobody_can_say_anything_about_is_refused() {
    let p = Project::new("pair-refused");
    let c = [0.1, -0.05, 0.02];
    let (a, b, close) = (p.sphere(c), p.sphere(moved(c, [0.0, 0.0, 0.05])), p.sphere(moved(c, [2.2e-5, 0.0, 0.0])));
    let (plane, line) = (p.plane(moved(c, [0.0, 0.0, 0.1]), 0.0), p.line(c, 0.1));
    let known = |r: f64| vec![("u_first", 1e-6), ("u_second", 2e-6), ("correlation", r)];
    let no = |first: &str, second: &str, more: &[(&'static str, f64)], code: &str| {
        let why = p.refused_by(DISTANCE, &pair(first, second, more));
        assert!(why.contains(code), "{code}: {why}");
    };
    no(&a, &b, &[("u_first", 1e-6), ("u_second", 2e-6)], "correlation_unknown");
    no(&a, &b, &known(1.0), "bad_correlation");
    no(&a, &b, &known(-1.0), "bad_correlation");
    no(&a, &b, &known(1.5), "correlation");
    no(&a, &b, &[("u_first", 0.0), ("u_second", 2e-6), ("correlation", 0.0)], "bad_uncertainty");
    no(&a, &b, &[known(0.0), vec![("tilt", 1e-5)]].concat(), "tilt is that of a plane");
    no(&a, &a, &known(0.0), "same_feature");
    no(&a, &line, &known(0.0), "unsupported_pair");
    no(&line, &plane, &known(0.0), "unsupported_pair");
    no(&a, &close, &known(0.0), "near_zero");
    let near_by = p.sphere(moved(c, [5e-5, 0.0, 0.0]));
    no(&a, &near_by, &[("u_first", 1e-5), ("u_second", 1e-5), ("correlation", 0.999)], "near_zero");
    let points = p.points(&[c, moved(c, [0.01, 0.0, 0.0]), moved(c, [0.0, 0.01, 0.0]), moved(c, [0.01, 0.01, 0.0])]);
    no(&a, &points, &known(0.0), "not_a_feature");
    let of = |made: CValue| text_at(&made, &["element"]).unwrap();
    let zone = of(p.fit("fit.mz_plane@1", &points, &[]));
    no(&b, &zone, &known(0.0), "not_least_squares");
    // A tilt that turns the plane away altogether.
    let far = p.sphere(moved(c, [0.03, 0.0, -0.9]));
    no(&far, &plane, &[known(0.0), vec![("tilt", 0.5)]].concat(), "not_linear");

    let tilts = |r: f64| [("tilt_first", 1e-4), ("tilt_second", 2e-4), ("correlation", r)];
    let no = |first: &str, second: &str, code: &str| {
        let why = p.refused_by(ANGLE, &pair(first, second, &tilts(0.0)));
        assert!(why.contains(code), "{code}: {why}");
    };
    no(&a, &plane, "unsupported_pair");
    no(&plane, &p.plane(c, 2.2e-3), "near_parallel");
    // With this correlation it is 12 standard uncertainties, but the errors across the angle need not have it.
    let linked = p.refused_by(ANGLE, &pair(&plane, &p.plane(c, 2.2e-3), &tilts(0.5)));
    assert!(linked.contains("near_parallel"), "{linked}");
    no(&plane, &p.line(c, 2.2e-3), "near_parallel");
    no(&plane, &p.line(c, 90f64.to_radians() - 2.2e-3), "near_parallel");
    no(&line, &p.line(c, 0.1 + 2.2e-3), "near_parallel");
    let none = p.refused_by(ANGLE, &pair(&plane, &line, &tilts(0.0)[..2]));
    assert!(none.contains("correlation_unknown"), "{none}");

    // Two features of the same points are not independent, whatever is stated.
    let point = of(p.fit("fit.ls_point@1", &p.points(&[moved(c, [0.0, 0.0, 0.03])]), &[]));
    let corners = p.points(&[c, moved(c, [0.01, 0.0, 0.0]), moved(c, [0.0, 0.01, 0.0]), moved(c, [0.0, 0.0, 0.01])]);
    let (plane, centre) = (of(p.fit("fit.ls_plane@1", &corners, &[])), of(p.fit("fit.ls_sphere@1", &corners, &[])));
    assert!(texts(&p.done(false, DISTANCE, &pair(&point, &b, &known(0.0))), "doubts").is_empty());
    let same = [known(0.0), vec![("tilt", 1e-5)]].concat();
    let made = p.done(false, DISTANCE, &pair(&centre, &plane, &same));
    assert!(texts(&made, "doubts")[0].contains("same points"), "{made:?}");
    let linked = [known(0.5), vec![("tilt", 1e-5)]].concat();
    assert!(texts(&p.done(false, DISTANCE, &pair(&centre, &plane, &linked)), "doubts").is_empty());
}

// ------------------------------------------------------------------ the datasheet of a CMM (UNC.INST.MPE.CMM.MODEL)

const CMM: &str = "unc.derive_cmm_model@1";

fn datasheet(e0: &str, task: &str, more: &[(&'static str, CValue)]) -> Vec<(&'static str, CValue)> {
    [&[("name", s("cmm")), ("e0", s(e0)), ("task", s(task)), ("u_repeat", n(2e-7))], more].concat()
}

fn with_name(ask: &[(&'static str, CValue)], name: &str) -> Vec<(&'static str, CValue)> {
    ask.iter().map(|(k, v)| (*k, if *k == "name" { s(name) } else { v.clone() })).collect()
}

/// AC-1, AC-2 and AC-6: what stands in every datasheet becomes the uncertainty of two lengths with one model, and each
/// has the limit of its own length.
#[test]
fn from_a_datasheet_to_the_uncertainty_of_a_length() {
    let p = Project::new("cmm-chain");
    let made = p.done(false, CMM, &datasheet("1.5 + L/333 um", "length", &[("at", n(0.3))]));
    let limit = |mm: f64| (1.5 + mm / 333.0) * 1e-6;
    let u = |mm: f64| (limit(mm).powi(2) / 3.0 + 4e-14).sqrt();
    near(number(&made, &["limit"]), limit(300.0), 1e-12);
    near(number(&made, &["u"]), u(300.0), 1e-12);
    let terms = texts(&made, "terms");
    assert!(
        terms.len() == 3
            && terms[2].contains("a standard uncertainty of 0.0002 mm")
            && terms[1].contains("ISO 10360-2:2009, 3.6")
            && terms[1].contains("provisional")
    );
    assert!(terms[0].contains("at 100 mm the length error is +-0.0018 mm and at 1000 mm +-0.004503 mm"), "{terms:?}");
    assert!(texts(&made, "doubts").is_empty());

    std::fs::write(p.0.join("map.json"), MAP).unwrap();
    let csv = "characteristic_id;actual;unit;lsl;usl\nL300;300.001;mm;299.99;300.01\nL30;30.001;mm;29.99;30.01\n";
    std::fs::write(p.0.join("one.csv"), csv).unwrap();
    let import = [
        ("source", s("root:in/one.csv")),
        ("map", s("root:in/map.json")),
        ("source_software", s("Other CMM")),
        ("source_version", s("1")),
        ("create_missing", CValue::Bool(true)),
    ];
    p.done(false, "import.results_csv@1", &import);
    let member = |v: &CValue, k: &str| if let CValue::Obj(o) = v { o[k].clone() } else { panic!() };
    p.done(false, "unc.create_model@1", &[("inline", member(&made, "model"))]);
    let both = CValue::Arr(vec![s("L30"), s("L300")]);
    let bind = [("model", member(&made, "reference")), ("chars", both), ("map", member(&made, "map"))];
    p.done(true, "unc.bind_model@1", &bind);
    for (id, mm) in [("L300", 300.0), ("L30", 30.0)] {
        let got = p.done(false, "unc.propagate_auto@1", &[("result", s(id)), ("seed", n(7.0))]);
        assert_eq!(text_at(&got, &["statement", "method"]).as_deref(), Some("MCM"), "{got:?}");
        assert_eq!(texts(&got, "held_back_by"), ["kernel_unreleased"], "no size is fixed");
        near(number(&got, &["uncertainty", "u_std"]), u(mm), 0.01);
    }
    let round = p.done(false, CMM, &datasheet("1.5 + L/333 um", "diameter", &[("at", n(0.3)), ("p_size", n(1.9e-6))]));
    near(number(&round, &["u"]), (u(300.0).powi(2) + 1.9e-6_f64.powi(2) / 3.0).sqrt(), 1e-12);
    assert_eq!(texts(&round, "map"), ["indication:value", "length_error:model", "size_error:model"]);
    let inline = [("inline", member(&round, "model"))];
    assert!(texts(&p.done(false, "unc.validate_model@1", &inline), "findings").is_empty());
    let def = fid_unc_fit::command_defs().unwrap().into_iter().find(|d| d.id == "unc.derive_cmm_model").unwrap();
    assert!(conforms(&def.result_schema, &made) && conforms(&def.result_schema, &round));
}

/// AC-3 to AC-5.
#[test]
fn a_datasheet_that_says_too_little_is_refused() {
    let p = Project::new("cmm-refused");
    let no = |ask: &[(&str, CValue)], code: &str| {
        let why = p.refused_by(CMM, ask);
        assert!(why.contains(code), "{code}: {why}");
    };
    no(&datasheet("1,5 + L/333 um", "length", &[]), "bad_e0");
    no(&datasheet("1.5 + L/333 um", "length", &[("p_size", n(1e-6))]), "size_error_not_for_a_length");
    // Read as um, this datasheet in mm would be 100 times too good, and parts would conform that do not.
    no(&datasheet("0.2 + L/50000", "length", &[]), "the unit is missing");
    let coarse = p.done(false, CMM, &datasheet("0.02 + L/50000 mm", "length", &[]));
    assert!(texts(&coarse, "terms")[0].contains("at 100 mm the length error is +-0.022 mm"), "{coarse:?}");
    assert!(texts(&coarse, "doubts").is_empty());
    // The growth alone in the wrong unit is hardly seen at 100 mm, and a repeatability in mm not at all.
    let doubts = |e0: &str, repeat: f64| {
        let mut ask = datasheet(e0, "length", &[]);
        ask.iter_mut().filter(|(k, _)| *k == "u_repeat").for_each(|(_, v)| *v = n(repeat));
        texts(&p.done(false, CMM, &ask), "doubts").join(" ")
    };
    assert!(doubts("1.5 + L/333000 um", 2e-7).contains("grows by only 0.000003003 mm for each metre"));
    assert!(doubts("1.5 + L/333 um", 2e-4).contains("A repeatability of 0.2 mm is a lot"));
    assert_eq!(doubts("1.5 + L/333 um", 2e-7), "");
    let fine = p.done(false, CMM, &datasheet("0.2 + L/50000 um", "diameter", &[("p_size", n(1.9e-9))]));
    let doubts = texts(&fine, "doubts").join(" ");
    assert!(doubts.contains("A length error of 0.0002") && doubts.contains("A size error of 0.0000019 mm"), "{doubts}");
    no(&datasheet("1.5 + L/333 um", "diameter", &[]), "size_error_needed");
    no(&datasheet("1.5 + L/333 um", "position", &[]), "task");
    no(&datasheet("1.5 um", "length", &[])[..3], "a required member is missing");
    let mut silent = datasheet("1.5 um", "length", &[]);
    silent[3].1 = n(0.0);
    no(&silent, "bad_uncertainty");
    no(&datasheet("1 5 + L/333 um", "length", &[]), "bad_e0");
    no(&datasheet("1.5 + L/333 um", "diameter", &[("p_size", n(1.9))]), "more than 1 mm");
    // A coordinate can be negative, and its limit would shrink.
    assert_eq!(fid_unc_fit::cmm::UNSIGNED, fid_unc::inputs::UNSIGNED_LENGTH);
    std::fs::write(p.0.join("map.json"), MAP).unwrap();
    std::fs::write(p.0.join("one.csv"), FILE).unwrap();
    let import = [
        ("source", s("root:in/one.csv")),
        ("map", s("root:in/map.json")),
        ("source_software", s("Other CMM")),
        ("source_version", s("1")),
        ("create_missing", CValue::Bool(true)),
    ];
    p.done(false, "import.results_csv@1", &import);
    let made = p.done(false, CMM, &datasheet("1.5 + L/333 um", "length", &[]));
    let member = |k: &str| if let CValue::Obj(o) = &made { o[k].clone() } else { panic!() };
    p.done(false, "unc.create_model@1", &[("inline", member("model"))]);
    let bind = [
        ("model", member("reference")),
        ("chars", CValue::Arr(["X1", "X2", "X3", "X4", "X5", "X7"].map(s).to_vec())),
        ("map", member("map")),
    ];
    p.done(true, "unc.bind_model@1", &bind);
    // X2 and X3 are deviations from a nominal length, which its limits or the nominal one show.
    for id in ["X1", "X2", "X3", "X4"] {
        let e = p.call(false, "unc.propagate_auto@1", &[("result", s(id)), ("seed", n(7.0))]);
        assert!(format!("{e:?}").contains("value_negative"), "{e:?}");
    }
    // The whole length, with its tolerances as deviations. Every answer says what the value is taken for.
    assert!(texts(&made, "assumptions").iter().any(|a| a.contains("the whole length")));
    // Without a nominal value the limits are known for deviations because the value is far outside them.
    p.done(false, "unc.propagate_auto@1", &[("result", s("X7")), ("seed", n(7.0))]);
    let got = p.done(false, "unc.propagate_auto@1", &[("result", s("X5")), ("seed", n(7.0))]);
    let u = |a: f64| ((a * a + 1.9 * 1.9) / 3.0 + 0.04).sqrt() * 1e-6;
    near(number(&got, &["uncertainty", "u_std"]), ((1.5 + 300.0 / 333.0_f64).powi(2) / 3.0 + 0.04).sqrt() * 1e-6, 0.01);
    let advice = texts(&got, "advice").join(" ");
    assert!(advice.contains("is taken for the whole length") && !advice.contains("unc.op.product"), "{advice}");
    // A limit without growth is right for a deviation and a coordinate too. The size error is in the stored model.
    let round = p.done(false, CMM, &with_name(&datasheet("1.5 um", "diameter", &[("p_size", n(1.9e-6))]), "round"));
    assert!(!texts(&round, "assumptions").iter().any(|a| a.contains("the whole length")));
    let member = |k: &str| if let CValue::Obj(o) = &round { o[k].clone() } else { panic!() };
    p.done(false, "unc.create_model@1", &[("inline", member("model"))]);
    let bind = [("model", member("reference")), ("chars", CValue::Arr(vec![s("X1")])), ("map", member("map"))];
    p.done(true, "unc.bind_model@1", &bind);
    let got = p.done(false, "unc.propagate_auto@1", &[("result", s("X1")), ("seed", n(7.0))]);
    near(number(&got, &["uncertainty", "u_std"]), u(1.5), 0.01);
    assert!(texts(&got, "advice").is_empty(), "{got:?}");
    assert_eq!(fid_unc_fit::cmm::IN_LIMIT, fid_unc::inputs::IN_LIMIT);
    // Whatever way a number came in, an uncertainty that no such machine reaches says so.
    // The first model needs random trials, the second one is linear, and only that one has a budget.
    for (name, repeat, commands) in [
        ("too-good", 1e-9, ["unc.propagate_auto@1", "unc.propagate_mcm@1", "unc.propagate_lpu@1"]),
        ("too-good-2", 5e-7, ["unc.propagate_auto@1", "unc.propagate_lpu@1", "unc.show_budget@1"]),
    ] {
        let mut ask = with_name(&datasheet("0.1 um", "length", &[]), name);
        ask.iter_mut().filter(|(k, _)| *k == "u_repeat").for_each(|(_, v)| *v = n(repeat));
        let made = p.done(false, CMM, &ask);
        let member = |k: &str| if let CValue::Obj(o) = &made { o[k].clone() } else { panic!() };
        p.done(false, "unc.create_model@1", &[("inline", member("model"))]);
        let bind = [("model", member("reference")), ("chars", CValue::Arr(vec![s("X6")])), ("map", member("map"))];
        p.done(true, "unc.bind_model@1", &bind);
        for command in commands {
            let ask = [("result", s("X6")), ("seed", n(7.0))];
            let seeded = command.contains("auto") || command.contains("mcm");
            let got = p.done(false, command, if seeded { &ask } else { &ask[..1] });
            assert!(texts(&got, "advice").iter().any(|a| a.contains("that it was made from")), "{command} {got:?}");
        }
    }
    // The terms are those of the table that the program ships, with the same clauses.
    let table = fid_unc_inst::mpe::shipped(fid_unc_fit::cmm::TABLE).unwrap();
    assert!(fid_unc_inst::mpe::lint(table.as_bytes()).is_empty());
    let map = fid_unc_inst::mpe::MpeMap::parse(table.as_bytes()).unwrap();
    assert!(!map.reviewed);
    for [symbol, clause, _] in [fid_unc_fit::cmm::LENGTH_TERM, fid_unc_fit::cmm::SIZE_TERM] {
        assert!(map.terms.iter().any(|t| t.symbol == symbol && t.clause == clause), "{symbol}");
    }
}

/// `UNC.DEC.DEFAULT`: a size beside limits that are deviations, and the other way round. Compared as they stand, X5 and
/// X7 would be rejected and are good, and L1 and D1 would be accepted and are bad. The way out that the refusal names
/// leads to a decision that can be released.
#[test]
fn a_size_is_not_compared_with_deviations() {
    let p = Project::new("dec-mismatch");
    std::fs::write(p.0.join("map.json"), MAP).unwrap();
    let import = |rows: &str| {
        let head = "characteristic_id;actual;unit;lsl;usl;nominal\n";
        std::fs::write(p.0.join("one.csv"), format!("{head}{rows}")).unwrap();
        let import = [
            ("source", s("root:in/one.csv")),
            ("map", s("root:in/map.json")),
            ("source_software", s("Other CMM")),
            ("source_version", s("1")),
            ("create_missing", CValue::Bool(true)),
        ];
        p.done(false, "import.results_csv@1", &import);
    };
    // The first step of a project cannot be undone.
    p.points(&[[0.0; 3]]);
    let ids = ["X5", "X7", "L1", "L2", "D1", "C1", "Z1", "S1", "S2", "S3"];
    let decide = |id: &str| [("result", s(id))];
    let certify = || {
        for id in ids {
            let cert = [("char", s(id)), ("U", s("0.001")), ("unit", s("mm")), ("source", s("cert"))];
            p.done(false, "unc.declare_uncertainty@1", &cert);
        }
        let chars = CValue::Arr(ids.map(s).to_vec());
        let rule = [("chars", chars), ("rule", s("dr:guard-band(r=1)@1")), ("reason", s("drawing"))];
        p.done(false, "decide.change_rule@1", &rule);
    };
    import("X5;300.001;mm;-0.01;0.01;300\nX7;300.001;mm;-0.01;0.01;\nL1;299.5;mm;-0.01;;300\nL2;299.5;mm;-0.01;;\nD1;0.5;mm;;300.01;300\nC1;0.45;mm;0;0.5;0.5\nZ1;0.5;mm;;300.01;0\nS1;299.5;mm;299.99;;300\nS2;300.001;mm;299.99;300.01;300\nS3;300.001;mm;299.99;300.01;\n");
    certify();
    for (id, code, helps) in [
        ("X5", "limits_are_deviations", "299.99 and 300.01"),
        ("X7", "size_or_deviation", "put 0 into the nominal column"),
        ("L1", "limits_are_deviations", "299.99 and 300.01"),
        ("L2", "size_or_deviation", "a bad part would be good"),
        ("D1", "value_is_deviation", "with the measured size"),
        // A chamfer of 0.5 with +0.5 and 0.
        ("C1", "size_or_deviation", "/C1: the file does not say"),
    ] {
        for command in ["decide.evaluate_rule@1", "decide.explain_decision@1"] {
            let why = p.refused_by(command, &decide(id));
            assert!(why.contains(code) && why.contains(helps) && why.contains("journal.undo@1"), "{id} {why}");
        }
    }
    for (id, want, warnings) in
        [("Z1", "CONFORMS", 1), ("S1", "NONCONFORMS", 0), ("S2", "CONFORMS", 0), ("S3", "CONFORMS", 1)]
    {
        let d = p.done(false, "decide.evaluate_rule@1", &decide(id));
        assert_eq!(text_at(&d, &["outcome"]).as_deref(), Some(want), "{d:?}");
        assert_eq!(texts(&d, "warnings").len(), warnings, "{d:?}");
    }
    // The declarations and the rule came after the import, so they are undone before it.
    for _ in 0..ids.len() + 2 {
        p.done(true, "journal.undo@1", &[]);
    }
    import("X5;300.001;mm;299.99;300.01;300\nX7;300.001;mm;299.99;300.01;300\nL1;299.5;mm;299.99;;300\nL2;299.5;mm;299.99;;300\nD1;300.5;mm;;300.01;300\nC1;0.45;mm;0.5;1;0.5\nZ1;300.5;mm;;300.01;300\nS1;299.5;mm;299.99;;300\nS2;300.001;mm;299.99;300.01;300\nS3;300.001;mm;299.99;300.01;300\n");
    certify();
    for (id, want) in
        [("X5", "CONFORMS"), ("X7", "CONFORMS"), ("L1", "NONCONFORMS"), ("D1", "NONCONFORMS"), ("C1", "NONCONFORMS")]
    {
        let d = p.done(false, "decide.evaluate_rule@1", &decide(id));
        assert_eq!(text_at(&d, &["outcome"]).as_deref(), Some(want), "{d:?}");
        let CValue::Obj(o) = &d else { panic!() };
        assert_eq!(o["releasable"], CValue::Bool(true), "{d:?}");
    }
}

/// UNC.PROP.STACK as a person types it: the answer fits its schema, has the table, and leaves nothing behind.
#[test]
fn a_stack_is_added_up_from_the_command_line() {
    let p = Project::new("stack");
    let before = journal_headers(&p.0.join("p")).len();
    let chain = "+ housing 50 +0.2 -0; - ring 20 +-0.1; - shaft 29.5 +-0.1";
    let (exit, e) = p.typed(&["unc", "compute-stack", "--chain", chain, "--unit", "mm", "--lower", "0.35"]);
    assert_eq!(exit, ExitCode::Success, "{e:?}");
    let made = e.result.unwrap();
    assert!((number(&made, &["worst_case", "low"]) - 3e-4).abs() < 1e-17);
    assert!((number(&made, &["rss", "high"]) - (6e-4 + 1e-4 * 3f64.sqrt())).abs() < 1e-17);
    assert!((number(&made, &["trials", "high"]) - number(&made, &["rss", "high"])).abs() < 4e-6);
    let table = texts(&made, "printout").join("\n");
    assert!(table.contains("worst case") && table.contains("beyond the limits"), "{table}");
    let defs = fid_unc_fit::command_defs().unwrap();
    let def = defs.iter().find(|d| d.id == "unc.compute_stack").unwrap();
    assert!(conforms(&def.result_schema, &made), "{made:?}");
    assert_eq!(journal_headers(&p.0.join("p")).len(), before);
}

// ------------------------------------------------------------------ one place of a scan (UNC.XFM.PLACE)

const PLACE: &str = "unc.derive_place_model@1";
const CENTRE: V3 = [0.5, -0.2, 0.1];

type V3 = [f64; 3];
type Asked = Vec<(&'static str, CValue)>;

/// A place of a scan that is one view, with the shift and turn of its alignment.
fn place(at: V3, normal: V3, shift: V3, turn: V3) -> Asked {
    let mut out = vec![("name", s("door")), ("place", nums(&at)), ("normal", nums(&normal)), ("centre", nums(&CENTRE))];
    out.extend([("shift", nums(&shift)), ("turn", nums(&turn)), ("u_noise", n(1e-5))]);
    out.extend([("scan", s("scan-3")), ("alignment", s("fit-1")), ("registration", s("none"))]);
    out
}

fn with(ask: Asked, more: &[(&'static str, CValue)]) -> Asked {
    let mut out: Asked = ask.into_iter().filter(|(k, _)| more.iter().all(|(m, _)| m != k)).collect();
    out.extend(more.iter().filter(|(_, v)| *v != CValue::Null).cloned());
    out
}

fn registered(centre: V3, shift: V3, turn: V3) -> Asked {
    vec![
        ("registration", s("stated")),
        ("registration_centre", nums(&centre)),
        ("registration_shift", nums(&shift)),
        ("registration_turn", nums(&turn)),
    ]
}

/// AC-1.
#[test]
fn a_turn_counts_with_its_distance() {
    let p = Project::new("place-chain");
    let ask = place([0.7, -0.2, 0.1], [0.0, 0.0, 4.0], [5e-6; 3], [5e-5; 3]);
    let made = p.done(false, PLACE, &ask);
    near(number(&made, &["u_alignment"]), 125f64.sqrt() * 1e-6, 1e-9);
    near(number(&made, &["u_deviation"]), 1.5e-5, 1e-9);
    near(number(&made, &["lever"]), 0.2, 1e-12);
    assert_eq!(texts(&made, "map"), ["noise:value", "shift_z:model", "turn_y:model"]);
    assert!(texts(&made, "doubts").is_empty());
    let said = texts(&made, "assumptions").join(" ");
    for words in [
        "for the place 700.000, -200.000, 100.000 mm with the normal 0.0000, 0.0000, 1.0000",
        "scan scan-3 and the alignment fit-1 only",
        "at this one place",
        "fewer than ten repetitions",
        "500.000, -200.000, 100.000 mm, 200.000 mm from the place",
        "frame of the nominal geometry",
        "one view",
        "(u_scanner)",
        "(u_surface)",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }

    std::fs::write(p.0.join("map.json"), MAP).unwrap();
    std::fs::write(
        p.0.join("one.csv"),
        "characteristic_id;actual;unit;lsl;usl\nP17;0.12;mm;-0.5;0.5\nP18;0.12;mm;-0.5;0.5\n",
    )
    .unwrap();
    let import = [
        ("source", s("root:in/one.csv")),
        ("map", s("root:in/map.json")),
        ("source_software", s("Other scanner")),
        ("source_version", s("1")),
        ("create_missing", CValue::Bool(true)),
    ];
    p.done(false, "import.results_csv@1", &import);
    let member = |k: &str| if let CValue::Obj(o) = &made { o[k].clone() } else { panic!() };
    p.done(false, "unc.create_model@1", &[("inline", member("model"))]);
    let bind = |chars: &[&str]| {
        let chars = CValue::Arr(chars.iter().map(|c| s(c)).collect());
        [("model", member("reference")), ("chars", chars), ("map", member("map"))]
    };
    // REQ-008: the place farther out would get the uncertainty of this one.
    let why = p.refused_by("unc.bind_model@1", &bind(&["P17", "P18"]));
    assert!(why.contains("one_place_only") && why.contains("P18"), "{why}");
    p.done(true, "unc.bind_model@1", &bind(&["P17"]));
    let why = p.refused_by("unc.bind_model@1", &bind(&["P18"]));
    assert!(why.contains("one_place_only") && why.contains("P18"), "{why}");
    let got = p.done(false, "unc.propagate_auto@1", &[("result", s("P17")), ("seed", n(7.0))]);
    near(number(&got, &["uncertainty", "U"]), 3e-5, 1e-9);
    assert_eq!(number(&got, &["y"]), 1.2e-4);
    assert!(texts(&got, "held_back_by").contains(&"sampled_only".to_owned()), "{got:?}");
    // At the centre no turn reaches the place, and the evaluation says the same.
    let entries = || journal_headers(&p.0.join("p")).len();
    let before = entries();
    let centre =
        p.done(false, PLACE, &with(place(CENTRE, [0.0, 0.0, 1.0], [5e-6; 3], [5e-5; 3]), &[("name", s("mid"))]));
    assert_eq!(entries(), before, "nothing is stored");
    assert_eq!(texts(&centre, "map"), ["noise:value", "shift_z:model"]);
    let own = |k: &str| if let CValue::Obj(o) = &centre { o[k].clone() } else { panic!() };
    p.done(false, "unc.create_model@1", &[("inline", own("model"))]);
    let of_p18 = [("model", own("reference")), ("chars", CValue::Arr(vec![s("P18")])), ("map", own("map"))];
    p.done(true, "unc.bind_model@1", &of_p18);
    // It has no turn in it, and is for one place all the same. The refusal names both and what to do after a mistake.
    let of_p17 = [("model", own("reference")), ("chars", CValue::Arr(vec![s("P17")])), ("map", own("map"))];
    let why = p.refused_by("unc.bind_model@1", &of_p17);
    assert!(["one_place_only", "/P17 and for ", "/P18", "another semver"].iter().all(|w| why.contains(w)), "{why}");
    let at_centre = p.done(false, "unc.propagate_auto@1", &[("result", s("P18")), ("seed", n(7.0))]);
    assert!(texts(&at_centre, "advice").join(" ").contains("one scan at one place"), "{at_centre:?}");
    // Every evaluation says that the model is of one scan and one alignment.
    assert_eq!(fid_unc_fit::place::POSE_KINDS, fid_unc::inputs::POSE_KINDS);
    let advice = texts(&got, "advice").join(" ");
    assert!(advice.contains("um:door@1.0.0 has the uncertainty of one alignment of one scan at one place"), "{advice}");
    assert!(!advice.contains("unc.op.product") && !advice.contains("an arm"), "{advice}");
    let defs = fid_unc_fit::command_defs().unwrap();
    let def = defs.iter().find(|d| d.id == "unc.derive_place_model").unwrap();
    assert!(conforms(&def.result_schema, &made), "{made:?}");

    // The registration has a centre of its own, and what else is stated adds up.
    let more = [
        registered([0.7, -0.2, 0.0], [0.0, 0.0, 8e-6], [3e-5; 3]),
        vec![("u_scanner", n(1.2e-5)), ("u_surface", n(4e-6))],
    ];
    let whole = p.done(false, PLACE, &with(ask, &more.concat()));
    near(number(&whole, &["registration_lever"]), 0.1, 1e-12);
    near(number(&whole, &["u_registration"]), 8e-6, 1e-9);
    near(number(&whole, &["u_deviation"]), (225.0 + 64.0 + 144.0 + 16.0_f64).sqrt() * 1e-6, 1e-9);
    assert!(conforms(&def.result_schema, &whole), "{whole:?}");
    let said = texts(&whole, "assumptions").join(" ");
    assert!(!said.contains("one view") && !said.contains("Not stated"), "{said}");
    assert!(
        said.contains("the registration turns about 700.000, -200.000, 0.000 mm, 100.000 mm from the place"),
        "{said}"
    );
    let [doubt] = texts(&whole, "doubts").try_into().unwrap();
    assert!(doubt.starts_with("registration_shift_x, registration_shift_y: stated to be known exactly"), "{doubt}");
    assert!(texts(
        &p.done(false, "unc.validate_model@1", &[("inline", s(&text_at(&whole, &["model"]).unwrap()))]),
        "findings"
    )
    .is_empty());
}

/// `q` turned about the vector `r` by its length and shifted by `t`.
fn turned(q: V3, r: V3, t: V3) -> V3 {
    let angle = dot(r, r).sqrt();
    let a = r.map(|x| x / angle);
    let across = [a[1] * q[2] - a[2] * q[1], a[2] * q[0] - a[0] * q[2], a[0] * q[1] - a[1] * q[0]];
    let (sin, cos) = angle.sin_cos();
    [0, 1, 2].map(|k| q[k] * cos + across[k] * sin + a[k] * dot(a, q) * (1.0 - cos) + t[k])
}

/// AC-2: the part is shifted and turned at random, first by the registration and then by the alignment, as whole
/// rotations. The spread is that of the model, and the interval holds the true deviation as often as it says.
#[test]
fn the_interval_holds_the_true_deviation() {
    const DRAWS: usize = 10_000;
    let p = Project::new("place-trials");
    let mut draws = Draws(11);
    for (at, normal, view) in [
        ([0.9, 0.3, -0.4], [2.0 / 3.0, -1.0 / 3.0, 2.0 / 3.0], [0.4, 0.4, 0.0]),
        ([0.5, -0.2, 0.1], [0.0, 1.0, 0.0], [2.0, -0.2, 0.1]),
    ] {
        let (shift, turn) = ([5e-6, 2e-5, 1e-5], [3e-5, 1e-5, 6e-5]);
        let (first_shift, first_turn) = ([1e-5, 1e-5, 3e-5], [2e-5, 4e-5, 1e-5]);
        let ask = with(place(at, normal, shift, turn), &registered(view, first_shift, first_turn));
        let u = number(&p.done(false, PLACE, &ask), &["u_deviation"]);
        let mut errors = Vec::new();
        for _ in 0..DRAWS {
            let mut here = at;
            for (centre, shift, turn) in [(view, first_shift, first_turn), (CENTRE, shift, turn)] {
                let [r, t] = draws.two(1.0, 1.0, 0.0);
                let q = [0, 1, 2].map(|k| here[k] - centre[k]);
                let q = turned(q, [0, 1, 2].map(|k| r[k] * turn[k]), [0, 1, 2].map(|k| t[k] * shift[k]));
                here = [0, 1, 2].map(|k| q[k] + centre[k]);
            }
            errors.push(1e-5 * draws.normal() + (0..3).map(|k| normal[k] * (here[k] - at[k])).sum::<f64>());
        }
        near(deviation(&errors), u, 0.03);
        let held = errors.iter().filter(|e| e.abs() <= 2.0 * u).count() as f64 / DRAWS as f64;
        // 95.45 % for a normal distribution, with four standard deviations of the count.
        assert!((held - 0.9545).abs() < 0.0084, "{held}");
    }
}

/// The turn of a place 1 m above the centre whose second order is this part of the limit, with a noise of 10 um alone.
fn limit_turn(part: f64) -> f64 {
    (part * 0.1 * 1e-5 * 2.0).sqrt()
}

fn limit(part: f64) -> Asked {
    place([0.5, -0.2, 1.1], [0.0, 0.0, 1.0], [0.0, 0.0, 2e-7], [0.0, limit_turn(part), 0.0])
}

/// AC-3 to AC-5.
#[test]
fn what_nobody_stated_about_a_scan_is_not_zero() {
    let p = Project::new("place-refused");
    let (at, up) = ([0.7, -0.2, 0.1], [0.0, 0.0, 1.0]);
    let full = || place(at, up, [5e-6; 3], [5e-5; 3]);
    let none = CValue::Null;
    let some = |k: &'static str| [("registration", s("stated")), (k, none.clone())];
    for (without, code, helps) in [
        (vec![("shift", none.clone())], "alignment_not_stated", "--turn 0.003deg"),
        (vec![("turn", none.clone())], "alignment_not_stated", "not zero"),
        (vec![("u_noise", none.clone())], "noise_not_stated", "--u-noise 0.01mm"),
        (vec![("registration", none.clone())], "registration_not_stated", "one view"),
        (some("registration_shift").to_vec(), "registration_not_stated", "--registration-turn 0.002deg"),
        (vec![("centre", none.clone())], "centre_not_stated", "--centre 0mm"),
        (vec![("shift", none.clone())], "alignment_not_stated", "scan and align the same part again"),
    ] {
        let why = p.refused_by(PLACE, &with(full(), &without));
        assert!(why.contains(code) && why.contains(helps), "{why}");
    }
    let mut unclear = registered(CENTRE, [1e-6; 3], [1e-6; 3]);
    unclear[0].1 = s("none");
    for one in 1..4 {
        let why = p.refused_by(PLACE, &with(full(), &[unclear[0].clone(), unclear[one].clone()]));
        assert!(why.contains("registration_unclear"), "{why}");
    }
    for (ask, code) in [
        (place(at, up, [0.0; 3], [0.0; 3]), "bad_uncertainty"),
        (place(at, up, [5e-6, -5e-6, 0.0], [5e-5; 3]), "bad_uncertainty"),
        (place(at, up, [5e-6, 0.05, 0.0], [5e-5; 3]), "more than 10 mm"),
        (place(at, [0.0; 3], [5e-6; 3], [5e-5; 3]), "bad_normal"),
        (place([0.5, -0.2, 0.3], up, [5e-6; 3], [0.0, 0.02, 0.0]), "not_linear"),
        (with(full(), &registered([0.7, -0.2, 0.0], [5e-6; 3], [0.0, 0.03, 0.0])), "turns of the registration"),
        (place(CENTRE, up, [5e-6; 3], [0.0, 0.0, 0.04]), "more than 2 degrees"),
        (with(full(), &unclear), "registration_unclear"),
        (with(full(), &[("u_noise", n(0.0))]), "bad_uncertainty"),
        (with(full(), &[("u_scanner", n(20.0))]), "more than 10 mm"),
        (with(full(), &[("scan", CValue::Null)]), "scan"),
        (with(full(), &[("scan", s(" ?"))]), "scan must be given"),
        // Exact in what counts here: nothing of it would be in the model, and nobody would hear of it again.
        (place(at, up, [5e-6, 5e-6, 0.0], [0.0, 0.0, 5e-5]), "does_not_reach: the alignment"),
        (place([0.5, -0.2, 0.3], up, [0.0; 3], [5e-5; 3]), "does_not_reach: the alignment"),
        (with(full(), &registered(CENTRE, [5e-6, 0.0, 0.0], [0.0; 3])), "does_not_reach: the registration"),
        (with(limit(1.01), &registered(CENTRE, [1e-6; 3], [0.0, 0.0, 1e-9])), "not_linear"),
        (with(limit(0.72), &registered(CENTRE, [1e-9; 3], [0.0, limit_turn(0.72), 0.0])), "not_linear"),
    ] {
        let why = p.refused_by(PLACE, &ask);
        assert!(why.contains(code), "{code}: {why}");
    }
    // Each of two steps may be within the limit and both together not.
    assert!(texts(&p.done(false, PLACE, &limit(0.72)), "doubts").len() < 2);
    let hardly = p.done(false, PLACE, &place(at, up, [1e-9; 3], [2e-9; 3]));
    let [doubt] = texts(&hardly, "doubts").try_into().unwrap();
    assert!(doubt.contains("The alignment adds only") && doubt.contains("scan the part anew each time"), "{doubt}");
    let again = registered([0.7, -0.2, 0.0], [1e-9; 3], [1e-9; 3]);
    let [doubt] = texts(&p.done(false, PLACE, &with(full(), &again)), "doubts").try_into().unwrap();
    assert!(doubt.contains("The registration adds only 0.000001 mm"), "{doubt}");
    let made = p.done(false, PLACE, &place(at, up, [5e-6, 5e-6, 0.0], [5e-5; 3]));
    let [doubt] = texts(&made, "doubts").try_into().unwrap();
    assert!(doubt.starts_with("shift_z: stated to be known exactly"), "{doubt}");
    // Another scan or another alignment is another model.
    let digest =
        |more: &[(&'static str, CValue)]| text_at(&p.done(false, PLACE, &with(full(), more)), &["model_digest"]);
    let own = digest(&[]);
    assert!(own != digest(&[("scan", s("scan-4"))]) && own != digest(&[("alignment", s("fit-2"))]));
    // So is a place farther along the normal, and so are other steps, although the numbers in the model are the same.
    assert!(own != digest(&[("place", nums(&[0.7, -0.2, 0.15]))]));
    assert!(
        own != digest(&[("shift", nums(&[6e-6, 5e-6, 5e-6]))]) && own != digest(&[("turn", nums(&[5e-5, 5e-5, 6e-5]))])
    );
    assert_eq!(own, text_at(&p.done(false, PLACE, &full()), &["model_digest"]));
}
