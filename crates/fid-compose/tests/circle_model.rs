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
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false}]}"#;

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
    let def = fid_unc_fit::command_defs().unwrap().remove(0);
    assert!(conforms(&def.result_schema, &made), "{made:?}");
}
