//! Every command that writes a file to an export folder treats a file that is there in the same way: it is
//! kept, and replaced only if the caller says `overwrite`. A link, a read-only file and a file of a project are
//! never replaced, the journal names the file that was, and all of it is asked before anything is computed.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod common;
use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Bool, Str};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
};

fn s(t: &str) -> CValue {
    Str(t.into())
}
fn project(base: &Path) -> Track {
    let root =
        |dir: &Path, id: &str, kind: &str| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    let roots =
        Roots::from_value(&Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")])).unwrap();
    let mut h = host(plain_host(), PortKind::Cli, roots);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn done(t: &mut Track, command: &str, args: &[(&str, CValue)]) -> CValue {
    let reply = send(t, command, obj(args));
    assert_eq!(reply.outcome, Outcome::Committed, "{command}: {reply:?}");
    reply.result.unwrap()
}
/// The element of a kind that an import made; it does not say so itself.
fn element(t: &mut Track, kind: &str) -> String {
    let list = send(t, "project.list_elements@1", obj(&[])).result.unwrap();
    let CValue::Obj(list) = list else { panic!() };
    let Arr(rows) = &list["elements"] else { panic!() };
    let row = rows.iter().find(|r| text_at(r, &["type"]).as_deref() == Some(kind));
    text_at(row.unwrap(), &["id"]).unwrap()
}

/// How many entries of the journal say that a file with these bytes was replaced.
fn records_of(dir: &Path, old: &[u8]) -> usize {
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(old).0);
    let member = format!(r#""replaced":{{"bytes":"{}","sha256":"{}"}}"#, old.len(), digest.as_str());
    let (mut open, mut found) = (vec![dir.join("blobs")], 0);
    while let Some(at) = open.pop() {
        for entry in fs::read_dir(at).unwrap().map(|e| e.unwrap().path()) {
            if entry.is_dir() {
                open.push(entry);
            } else if fs::read(&entry).unwrap().windows(member.len()).any(|w| w == member.as_bytes()) {
                found += 1;
            }
        }
    }
    found
}
/// The text of a refusal, or nothing.
fn told(reply: &fid_surface::Envelope) -> String {
    format!("{:?}", reply.error)
}

#[test]
fn a_file_that_is_there_is_replaced_only_when_asked() {
    let base = temp_dir("overwrite");
    new_project(&base);
    for folder in ["in", "piweb"] {
        fs::create_dir(base.join(folder)).unwrap();
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io");
    fs::copy(fixtures.join("mesh/tmf/cube_mm.3mf"), base.join("in/cube.3mf")).unwrap();
    fs::copy(fixtures.join("qif/json/cmd/ok.json"), base.join("in/data.json")).unwrap();
    fs::write(base.join("in/points.csv"), "x,y,z\n0,0,0\n10,0,0\n10,5,0\n0,5,1\n").unwrap();
    let dfq = "K0100 1\nK1001 P1\nK1900 source_software=Gauge\nK2001/1 C1\nK2002/1 Bore\nK2142/1 mm\nK0001/1/1 3.5\n";
    fs::write(base.join("in/series.dfq"), dfq).unwrap();

    let mut t = project(&base);
    let mut make = |command: &str, args: &[(&str, CValue)]| done(&mut t, command, args);
    make("import.mesh_3mf@1", &[("source", s("root:src/cube.3mf"))]);
    make("import.qif_json@1", &[("source", s("root:src/data.json"))]);
    make("import.results_aqdef@1", &[("source", s("root:src/series.dfq")), ("create_missing", Bool(true))]);
    let points = fid_canon::parse(b"[[0,0,0],[0.1,0,0],[0.1,0.05,0],[0,0.05,0]]").unwrap();
    let points = make("geo.create_point_set@1", &[("name", s("points")), ("points", points)]);
    let points = text_at(&points, &["element"]).unwrap();
    let plane = make("fit.ls_plane@1", &[("name", s("plane")), ("element", s(&points))]);
    let plane = text_at(&plane, &["element"]).unwrap();
    let report = make("report.apply_template@1", &[("template", s("tmpl:deviation-summary")), ("title", s("T"))]);
    let report = text_at(&report, &["report_id"]).unwrap();
    let table = make(
        "import.cloud_ascii@1",
        &[
            ("source", s("root:src/points.csv")),
            ("unit", s("mm")),
            ("role", s("actual")),
            ("options", obj(&[("confirm_mapping", Bool(true))])),
        ],
    );
    let CValue::Obj(table) = table else { panic!() };
    let Arr(clouds) = &table["elements"] else { panic!() };
    let cloud = clouds[0].clone();
    let (mesh, document) = (element(&mut t, "geo.mesh"), element(&mut t, "qif.document"));

    let target = |name: &str| ("target", s(&format!("root:work/{name}")));
    let into = |key: &'static str, name: &str| vec![("resolved", s(&report)), ("root", s("root:work")), (key, s(name))];
    let one = |source: &CValue, name: &str| {
        vec![("source", source.clone()), ("options", obj(&[("unit", s("mm"))])), target(name)]
    };
    let step = vec![("elements", Arr(vec![s(&plane)])), target("a.step"), ("unit", s("mm")), ("frame", s("world"))];
    type Args = Vec<(&'static str, CValue)>;
    let exports: Vec<(&str, Args, &str)> = vec![
        ("export.mesh_3mf@1", vec![("meshes", Arr(vec![s(&mesh)])), target("a.3mf")], "a.3mf"),
        ("export.qif_json@1", vec![("source", s(&document)), target("a.json")], "a.json"),
        ("export.cad_step@1", step, "a.step"),
        ("export.results_aqdef@1", vec![("stages", s("active")), target("a.dfq")], "a.dfq"),
        ("export.results_piweb@1", vec![("stages", s("active")), ("target_dir", s("root:work/piweb"))], "piweb"),
        ("export.mesh_stl@1", one(&s(&mesh), "a.stl"), "a.stl"),
        ("export.mesh_ply@1", one(&s(&mesh), "a.ply"), "a.ply"),
        ("export.mesh_obj@1", one(&s(&mesh), "a.obj"), "a.obj"),
        ("export.cloud_ascii@1", one(&cloud, "a.csv"), "a.csv"),
        ("export.cloud_las@1", vec![("source", cloud.clone()), target("a.las")], "a.las"),
        ("report.export_pdf@1", into("name", "a.pdf"), "a.pdf"),
        ("report.export_html@1", into("name", "a.html"), "a.html"),
        ("report.export_spreadsheet@1", into("name", "a.xlsx"), "a.xlsx"),
        ("report.export_csv@1", into("base", "a"), "a-meta.json"),
    ];
    // A new export has to be in this list.
    for domain in ["export", "report"] {
        let all = send(&mut t, "registry.list_commands@1", obj(&[("domain", s(domain))])).result.unwrap();
        let CValue::Obj(all) = all else { panic!() };
        let Arr(all) = &all["commands"] else { panic!() };
        for id in all.iter().map(|c| text_at(c, &["id"]).unwrap()) {
            let writes = domain == "export" || id.starts_with("report.export_");
            let known = exports.iter().any(|e| e.0.starts_with(&id));
            // The formats are only listed, and the pack is not available yet.
            let other = ["export.list_formats", "report.export_balloon_pack"].iter().any(|o| id.starts_with(o));
            assert!(!writes || known || other, "{id}");
        }
    }
    let other = base.join("other.txt");
    fs::write(&other, "other").unwrap();
    let mut wrong = Vec::new();
    for (command, args, name) in exports {
        done(&mut t, command, &args);
        let mut file = base.join(name);
        if file.is_dir() {
            file = fs::read_dir(&file).unwrap().next().unwrap().unwrap().path();
        }
        let mut again = args.clone();
        again.push(("overwrite", Bool(true)));
        // Every file is another one, so that the journal has a record of each.
        let older = format!("older {command}");
        let older = older.as_bytes();
        fs::write(&file, older).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        // Nothing is computed for a target that is in the way: not even what it is about is looked up. The name
        // of a PiWeb file comes from the results, so they are read first.
        if command != "export.results_piweb@1" {
            let nothing = |args: &[(&'static str, CValue)]| -> Vec<(&'static str, CValue)> {
                let nobody = "01890a5d-ac96-774b-bcce-b302099a8057";
                let other = |(key, value): &(&'static str, CValue)| match (*key, value) {
                    ("meshes" | "elements", _) => (*key, Arr(vec![s(nobody)])),
                    ("source" | "resolved", _) => (*key, s(nobody)),
                    ("stages", _) => (*key, s("no such stage")),
                    _ => (*key, value.clone()),
                };
                args.iter().map(other).collect()
            };
            let early = told(&send(&mut t, command, obj(&nothing(&args))));
            if !early.contains("--overwrite") {
                wrong.push(format!("{command}: found late that the file exists: {early}"));
            }
            let mut gone = nothing(&args);
            for (_, value) in gone.iter_mut().filter(|(key, _)| ["target", "root"].contains(key)) {
                let Str(path) = value else { panic!() };
                *path = path.replace("root:work", "root:work/no-such-folder");
            }
            let early = told(&send(&mut t, command, obj(&gone)));
            // The root of a report has no folder in it, which the schema says.
            if !["folder does not exist", "pattern at"].iter().any(|w| early.contains(w)) {
                wrong.push(format!("{command}: found late that the folder does not exist: {early}"));
            }
        }
        let kept = send(&mut t, command, obj(&args));
        if !told(&kept).contains("--overwrite") || fs::read(&file).unwrap() != older {
            wrong.push(format!("{command}: replaced without being asked"));
        }
        let replaced = send(&mut t, command, obj(&again));
        if replaced.outcome != Outcome::Committed || fs::read(&file).unwrap() == older {
            wrong.push(format!("{command}: not replaced: {:?}", replaced.error));
        }
        if fs::metadata(&file).unwrap().permissions().mode() & 0o777 != 0o600 {
            wrong.push(format!("{command}: the new file has other rights"));
        }
        if records_of(&base.join("p"), older) != 1 {
            wrong.push(format!("{command}: the journal does not name the file that was replaced"));
        }
        fs::write(&file, older).unwrap();
        // As if the export folder lay in a project.
        let marker = file.parent().unwrap().join("project.db");
        fs::write(&marker, "").unwrap();
        let inside = send(&mut t, command, obj(&again));
        if inside.error.is_none() || fs::read(&file).unwrap() != older {
            wrong.push(format!("{command}: replaced a file of a project"));
        }
        fs::remove_file(&marker).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        let protected = send(&mut t, command, obj(&again));
        if protected.error.is_none() || fs::read(&file).unwrap() != older {
            wrong.push(format!("{command}: replaced a read-only file"));
        }
        fs::remove_file(&file).unwrap();
        symlink(&other, &file).unwrap();
        let linked = send(&mut t, command, obj(&again));
        if linked.error.is_none() || !file.is_symlink() || fs::read(&other).unwrap() != b"other" {
            wrong.push(format!("{command}: replaced a link"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    fs::remove_dir_all(base).unwrap();
}

/// The tables of an earlier, longer report beside the new ones look like a part of it.
#[test]
fn every_table_of_an_earlier_export_counts() {
    let base = temp_dir("overwrite-tables");
    new_project(&base);
    fs::create_dir(base.join("in")).unwrap();
    let mut t = project(&base);
    let made = done(&mut t, "report.apply_template@1", &[("template", s("tmpl:deviation-summary")), ("title", s("T"))]);
    let report = text_at(&made, &["report_id"]).unwrap();
    let args = vec![("resolved", s(&report)), ("root", s("root:work")), ("base", s("a"))];
    let again = [args.clone(), vec![("overwrite", Bool(true))]].concat();
    let tables = |base: &Path| -> Vec<(String, Vec<u8>)> {
        let files = fs::read_dir(base).unwrap().map(|f| f.unwrap());
        let files = files.filter(|f| f.file_name().to_string_lossy().starts_with("a-"));
        let mut all: Vec<_> =
            files.map(|f| (f.file_name().into_string().unwrap(), fs::read(f.path()).unwrap())).collect();
        all.sort();
        all
    };
    // One table is in the way, and nothing says that there is an export.
    fs::write(base.join("a-02.csv"), "older").unwrap();
    let kept = told(&send(&mut t, "report.export_csv@1", obj(&args)));
    assert!(kept.contains("--overwrite"), "{kept}");
    assert_eq!(tables(&base), [("a-02.csv".to_owned(), b"older".to_vec())]);
    fs::remove_file(base.join("a-02.csv")).unwrap();
    done(&mut t, "report.export_csv@1", &args);
    done(&mut t, "report.export_csv@1", &again);
    // The earlier report had more tables.
    fs::write(base.join("a-77.csv"), "older").unwrap();
    let before = tables(&base);
    let refused = told(&send(&mut t, "report.export_csv@1", obj(&again)));
    assert!(refused.contains("a-77.csv is of an earlier export with more tables"), "{refused}");
    assert_eq!(tables(&base), before);
    fs::remove_dir_all(base).unwrap();
}
