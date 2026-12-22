//! Every import through the `fid` program itself, with the approved roots in the settings of the
//! machine: the files a user has, and a scan against the exact body of a STEP file.
//!
//! Only `/etc/fiducial/settings.json` gives roots, so each run sees an `/etc` of its own: a folder of
//! the test, mounted in a private mount namespace.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::{new_project, temp_dir, text_at};
use fid_canon::CValue as V;
use fid_surface::{Envelope, Outcome};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A command in a mount namespace of its own, by the user's right or by `sudo`.
fn own_etc() -> Command {
    let works = |c: &mut Command| c.arg("true").output().is_ok_and(|o| o.status.success());
    let user = || {
        let mut c = Command::new("unshare");
        c.args(["-r", "-m", "--"]);
        c
    };
    let root = || {
        let mut c = Command::new("sudo");
        c.args(["-n", "-E", "unshare", "-m", "--"]);
        c
    };
    if works(&mut user()) {
        return user();
    }
    assert!(works(&mut root()), "this test needs `unshare -r -m` or `sudo -n unshare -m`");
    root()
}

struct Machine {
    base: PathBuf,
}
impl Machine {
    fn new(name: &str) -> Machine {
        let base = temp_dir(name);
        new_project(&base);
        fs::create_dir_all(base.join("in")).unwrap();
        fs::create_dir_all(base.join("etc/fiducial")).unwrap();
        for file in ["passwd", "group"] {
            fs::copy(Path::new("/etc").join(file), base.join("etc").join(file)).unwrap();
        }
        let root = |id: &str, kind: &str, path: &Path| {
            format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, path.display())
        };
        let roots = [root("work", "export", &base), root("src", "import", &base.join("in"))].join(",");
        let settings = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{roots}]}}}}"#);
        fs::write(base.join("etc/fiducial/settings.json"), settings).unwrap();
        Machine { base }
    }

    /// Copies a fixture into the import folder and names it as the program does.
    fn file(&self, fixture: &str) -> String {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io").join(fixture);
        let name = from.file_name().unwrap().to_str().unwrap();
        fs::copy(&from, self.base.join("in").join(name)).unwrap();
        format!("root:src/{name}")
    }

    /// Runs `fid <args> --json` on the project, with a parameter document on its standard input.
    fn run(&self, args: &[&str], params: Option<&str>) -> (i32, Envelope) {
        let mut child = own_etc();
        let mut child = child
            .args(["sh", "-c", r#"mount --bind "$1" /etc && shift && exec "$@""#, "sh"])
            .arg(self.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(args)
            .args(params.map_or(&[][..], |_| &["--params", "-"]))
            .arg("--json")
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("FID_PROJECT", "root:work/p")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(params.unwrap_or_default().as_bytes());
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let envelope = Envelope::decode(text.trim_end().as_bytes());
        let envelope = envelope.unwrap_or_else(|e| panic!("{args:?} {e:?}: {text} {:?}", out.stderr));
        (out.status.code().unwrap(), envelope)
    }
    fn commit(&self, args: &[&str], params: Option<&str>) -> V {
        let (code, envelope) = self.run(args, params);
        assert_eq!((code, &envelope.outcome), (0, &Outcome::Committed), "{args:?}: {envelope:?}");
        envelope.result.unwrap()
    }
}
fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    let V::Obj(fields) = v else { panic!("{v:?}") };
    let V::Arr(items) = &fields[key] else { panic!("{key}: {v:?}") };
    items
}
fn elements(result: &V) -> Vec<String> {
    list(result, "elements").iter().map(|v| if let V::Str(s) = v { s.clone() } else { panic!("{v:?}") }).collect()
}

/// A closed block of 100 x 60 x 40 mm as a text STL file, moved by `shift`; its top is `high` higher.
fn block_stl(shift: [f64; 3], high: f64) -> String {
    let corner = |i: usize| {
        let at = [i & 1, i >> 1 & 1, i >> 2 & 1].map(|b| b as f64);
        [100.0 * at[0] + shift[0], 60.0 * at[1] + shift[1], (40.0 + high) * at[2] + shift[2]]
    };
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let mut out = String::from("solid block\n");
    for [a, b, c, d] in sides {
        for t in [[a, b, c], [a, c, d]] {
            out += "facet normal 0 0 0\nouter loop\n";
            for [x, y, z] in t.map(corner) {
                out += &format!("vertex {x} {y} {z}\n");
            }
            out += "endloop\nendfacet\n";
        }
    }
    out + "endsolid block\n"
}

#[test]
fn the_program_imports_every_format() {
    let m = Machine::new("import-cli-formats");
    fs::write(m.base.join("in/part.stl"), block_stl([0.0; 3], 0.0)).unwrap();
    fs::write(m.base.join("in/tri.obj"), "v 0 0 0\nv 10 0 0\nv 0 10 0\nf 1 2 3\n").unwrap();
    let ply = "ply\nformat ascii 1.0\nelement vertex 3\nproperty double x\nproperty double y\nproperty double z\n\
               element face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n9 0 0\n0 9 0\n3 0 1 2\n";
    fs::write(m.base.join("in/tri.ply"), ply).unwrap();
    let [step, tmf, e57, las, table] = [
        "cad/step/asm/two_bolts.stp",
        "mesh/tmf/cube_mm.3mf",
        "cloud/e57/read/two_scans.e57",
        "cloud/las/cmd/small_mm.las",
        "cloud/ascii/nominal_10.csv",
    ]
    .map(|f| m.file(f));
    let mm = ["--unit", "mm"];
    for (command, source, more, made) in [
        ("mesh-stl", "root:src/part.stl", &mm[..], 1),
        ("mesh-ply", "root:src/tri.ply", &mm, 1),
        ("mesh-obj", "root:src/tri.obj", &mm, 1),
        ("mesh-3mf", &tmf, &[], 1),
        ("cloud-e57", &e57, &[], 2),
        ("cloud-las", &las, &[], 1),
        ("cloud-ascii", &table, &mm, 1),
        ("cad-step", &step, &[], 3),
    ] {
        // What a column holds is not a flag of the program.
        let options = r#"{"options":{"role":"nominal","map":"label=id,x=x,y=y,z=z"}}"#;
        let params = (command == "cloud-ascii").then_some(options);
        let result = m.commit(&[&["import", command, "--source", source], more].concat(), params);
        assert_eq!(elements(&result).len(), made, "{command}: {result:?}");
    }
    // A file without a unit is not guessed at.
    fs::write(m.base.join("in/other.stl"), block_stl([1.0; 3], 0.0)).unwrap();
    let (code, refused) = m.run(&["import", "mesh-stl", "--source", "root:src/other.stl"], None);
    assert_eq!((code, refused.outcome), (4, Outcome::Failed));
    assert!(refused.error.unwrap().message.contains("unit_required"));
    fs::remove_dir_all(&m.base).unwrap();
}

/// The scan is in another place than the drawing and its top is 0.05 mm high.
#[test]
fn the_program_finds_the_offset_of_a_scan_from_a_step_file() {
    let m = Machine::new("import-cli-compare");
    let source = m.file("cad/step/cmd/block.stp");
    let nominal = elements(&m.commit(&["import", "cad-step", "--source", &source], None)).remove(0);
    fs::write(m.base.join("in/scan.stl"), block_stl([0.5, -0.25, 0.75], 0.05)).unwrap();
    let import = ["import", "mesh-stl", "--source", "root:src/scan.stl", "--unit", "mm"];
    let actual = elements(&m.commit(&import, None)).remove(0);
    let point = |name: &str, at: &str, vector: &str| {
        format!(
            r#"{{"name":"{name}","nominal":{at},"vector":{vector},"locked":true,"source":{{"Surface":{{"mesh":"{actual}"}}}}}}"#
        )
    };
    let points = [
        point("A1", "[10,10,0]", "[0,0,-1]"),
        point("A2", "[90,10,0]", "[0,0,-1]"),
        point("A3", "[50,50,0]", "[0,0,-1]"),
        point("B1", "[10,0,20]", "[0,-1,0]"),
        point("B2", "[90,0,20]", "[0,-1,0]"),
        point("C1", "[0,30,20]", "[-1,0,0]"),
    ];
    let params = format!(r#"{{"unit":"mm","threshold":1e-7,"max_iterations":50,"points":[{}]}}"#, points.join(","));
    let aligned = m.commit(&["align", "run-rps-vector"], Some(&params));
    let alignment = text_at(&aligned, &["id"]).unwrap();
    let compared = m.commit(
        &["compare", "surface-cad"],
        Some(&format!(
            r#"{{"actual":"{actual}","nominal":"{nominal}","alignment":"{alignment}","method":"shortest","max_distance":0.001,"max_angle":3}}"#
        )),
    );
    let field = text_at(&list(&compared, "outputs")[0], &["element"]).unwrap();
    let bands = "-0.0000001,0.0000001,0.0000499,0.0000501";
    let (code, bins) = m.run(&["compare", "surface-bin", "--field", &field, "--bands", bands], None);
    assert_eq!((code, &bins.outcome), (0, &Outcome::Computed), "{bins:?}");
    let count = |b: &V| {
        let V::Obj(o) = b else { panic!("{b:?}") };
        match &o["count"] {
            V::Num(n) => *n,
            V::Str(s) => s.parse().unwrap(),
            other => panic!("{other:?}"),
        }
    };
    // Four corners are where they should be and four are 0.05 mm high, to a tenth of a micrometre.
    let counts: Vec<f64> = list(&bins.result.unwrap(), "summary").iter().map(count).collect();
    assert_eq!(counts, [0.0, 4.0, 0.0, 4.0, 0.0]);
    fs::remove_dir_all(&m.base).unwrap();
}
