//! `import.cad_step@1` (IO.CAD.STEP.CMD) over the project bus: what a person gets who opens a STEP
//! file, and that nothing changes when the file is refused.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::{conforms, host, journal_headers, new_project, obj, plain_host, send, temp_dir, tracker, Track};
use fid_bus::policy::fs::Roots;
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue as V;
use fid_compose::{InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const IMPORT: &str = "import.cad_step@1";

fn s(t: &str) -> V {
    V::Str(t.into())
}

fn part(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step").join(name)
}

/// A project in the folder `work`, and the given parts in the import folder `cad`.
fn folder(name: &str, parts: &[&str]) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    fs::create_dir_all(base.join("cad")).unwrap();
    for p in parts {
        let from = part(p);
        fs::copy(&from, base.join("cad").join(from.file_name().unwrap())).unwrap();
    }
    base
}

fn open(base: &Path) -> Track {
    tracker(opened(base).into_transport())
}

fn opened(base: &Path) -> InProcessHost {
    let root =
        |id: &str, kind: &str, at: &Path| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(at.to_str().unwrap()))]);
    let roots = V::Arr(vec![root("work", "export", base), root("cad", "import", &base.join("cad"))]);
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    h
}

fn import(t: &mut Track, file: &str) -> Envelope {
    send(t, IMPORT, obj(&[("source", s(&format!("root:cad/{file}")))]))
}

/// An entry before the import: the journal does not undo the first entry of a project.
fn first_entry(t: &mut Track) {
    let points = obj(&[("name", s("first")), ("unit", s("mm")), ("coordinates", s("0 0 0"))]);
    done(send(t, "geo.create_point_set@1", points));
}

fn done(env: Envelope) -> V {
    assert!(matches!(env.outcome, Outcome::Committed | Outcome::Computed), "{env:?}");
    env.result.unwrap()
}

fn at<'a>(v: &'a V, path: &[&str]) -> &'a V {
    path.iter().fold(v, |v, k| match v {
        V::Obj(o) => o.get(*k).unwrap_or_else(|| panic!("no {k} in {v:?}")),
        V::Arr(a) => &a[k.parse::<usize>().unwrap()],
        _ => panic!("{k}: {v:?}"),
    })
}

fn num(v: &V, path: &[&str]) -> f64 {
    match at(v, path) {
        V::Num(x) => *x,
        other => panic!("{other:?}"),
    }
}

fn text<'a>(v: &'a V, path: &[&str]) -> &'a str {
    match at(v, path) {
        V::Str(x) => x,
        other => panic!("{other:?}"),
    }
}

fn entries(base: &Path) -> usize {
    journal_headers(&base.join("p")).len()
}

/// A refusal with this code that adds nothing to the journal.
fn refused(base: &Path, t: &mut Track, file: &str, code: &str) {
    let before = entries(base);
    let env = import(t, file);
    assert_eq!(env.outcome, Outcome::Failed, "{env:?}");
    assert!(format!("{:?}", env.error).contains(code), "{code}: {:?}", env.error);
    assert_eq!(entries(base), before);
}

#[test]
fn ac1_a_cube_and_what_the_answer_says() {
    let base = folder("cad-cube", &["brep/cube_ap242.stp"]);
    let mut t = open(&base);
    let before = entries(&base);
    let a = done(import(&mut t, "cube_ap242.stp"));
    assert_eq!(entries(&base), before + 1);
    assert_eq!(text(&a, &["part"]), "cube 20");
    assert_eq!((num(&a, &["bodies"]), num(&a, &["faces"])), (1.0, 6.0));
    assert_eq!(at(&a, &["extent", "size_m"]), &V::Arr(vec![V::Num(0.02); 3]));
    assert_eq!((text(&a, &["unit_of_file"]), text(&a, &["schema"])), ("mm", "AP242"));
    assert_eq!((at(&a, &["complete"]), num(&a, &["left_out_count"])), (&V::Bool(true), 0.0));
    assert_eq!((text(&a, &["elements", "0", "name"]), text(&a, &["elements", "0", "role"])), ("cube", "nominal"));
    assert_eq!(at(&a, &["notes"]), &V::Arr(vec![]));
    // The answer is the one the manifest declares.
    let def = fid_io_cad::command_defs().unwrap().remove(0);
    assert!(conforms(&def.result_schema, &a), "{a:?}");
    // The file is in the store under its digest.
    let bytes = fs::read(part("brep/cube_ap242.stp")).unwrap();
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
    assert_eq!(text(&a, &["source_sha256"]), digest.as_str());
    let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
    assert_eq!(store.blobs().read_object(&digest, 1 << 20).unwrap(), bytes);
}

#[test]
fn ac2_the_same_bytes_have_the_same_ids_in_every_project() {
    let ids = ["cad-same-a", "cad-same-b"].map(|name| {
        let base = folder(name, &["brep/void.stp"]);
        let mut t = open(&base);
        let a = done(import(&mut t, "void.stp"));
        let id = text(&a, &["elements", "0", "id"]).to_string();
        let d = done(send(&mut t, "geo.describe_body@1", obj(&[("body", s(&id))])));
        (text(&a, &["elements", "0", "body_digest"]).to_string(), at(&d, &["ids"]).clone())
    });
    assert_eq!(ids[0], ids[1]);
}

#[test]
fn ac5_ac10_files_that_are_refused_change_nothing() {
    let base = folder("cad-refused", &["hdr/ap209.stp", "brep/wires.stp", "brep/cube_ap242.stp", "hdr/no_unit.stp"]);
    let whole = fs::read(part("brep/cube_ap242.stp")).unwrap();
    fs::write(base.join("cad/half.stp"), &whole[..whole.len() / 2]).unwrap();
    fs::write(base.join("cad/text.stp"), "This is no STEP file.").unwrap();
    let mut t = open(&base);
    refused(&base, &mut t, "ap209.stp", "step_schema_unsupported");
    refused(&base, &mut t, "wires.stp", "no_bodies");
    refused(&base, &mut t, "half.stp", "The file ends too early");
    refused(&base, &mut t, "text.stp", "does not begin like a STEP file");
    refused(&base, &mut t, "no_unit.stp", "unit_required");
    refused(&base, &mut t, "missing.stp", "does not exist");
    // The same file twice.
    done(import(&mut t, "cube_ap242.stp"));
    refused(&base, &mut t, "cube_ap242.stp", "in the project already");
}

#[test]
fn ac6_a_trial_writes_nothing() {
    let base = folder("cad-dry", &["brep/cube_ap242.stp"]);
    let mut t = open(&base);
    let before = entries(&base);
    let blobs = |base: &Path| walk(&base.join("p/blobs"));
    let files = blobs(&base);
    let params = obj(&[("source", s("root:cad/cube_ap242.stp"))]);
    let command = fid_types::CommandId::parse(IMPORT).unwrap();
    let id = t.submit_dry_run(command, params, Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    let env = t.take(id).unwrap().envelope;
    assert_eq!(env.outcome, Outcome::DryRun, "{env:?}");
    let r = env.result.unwrap();
    let said = at(&r, &["events", "0", "body", "answer"]).clone();
    assert_eq!((text(&said, &["part"]), num(&said, &["bodies"])), ("cube 20", 1.0));
    assert_eq!((entries(&base), blobs(&base)), (before, files));
    // The trial says what the import then says.
    assert_eq!(done(import(&mut t, "cube_ap242.stp")), said);
}

fn walk(dir: &Path) -> usize {
    let Ok(list) = fs::read_dir(dir) else { return 0 };
    list.map(|e| e.unwrap().path()).map(|p| if p.is_dir() { walk(&p) } else { 1 }).sum()
}

#[test]
fn ac9_every_cad_command_takes_the_body_and_undo_takes_it_away() {
    let base = folder("cad-use", &["brep/block_with_hole.stp"]);
    let mut t = open(&base);
    first_entry(&mut t);
    let a = done(import(&mut t, "block_with_hole.stp"));
    let id = text(&a, &["elements", "0", "id"]).to_string();
    let look = |t: &mut Track| {
        let d = done(send(t, "geo.describe_body@1", obj(&[("body", s(&id))])));
        assert_eq!(num(&d, &["counts", "faces"]), 7.0);
        assert_eq!(text(&d, &["body_digest"]), text(&a, &["elements", "0", "body_digest"]));
        done(send(t, "geo.validate_body@1", obj(&[("body", s(&id))])))
    };
    let valid = look(&mut t);
    // Measured points on the top of the block, beside the hole, 0.03 mm too high.
    let rows: Vec<String> = [[2.0, 2.0], [38.0, 3.0], [37.0, 38.0], [3.0, 36.0], [20.0, 4.0]]
        .iter()
        .map(|p| format!("{} {} 10.03", p[0], p[1]))
        .collect();
    let points = obj(&[("name", s("scan")), ("unit", s("mm")), ("coordinates", s(&rows.join("; ")))]);
    let made = done(send(&mut t, "geo.create_point_set@1", points));
    let scan = text(&made, &["element"]).to_string();
    let compare = [
        ("actual", s(&scan)),
        ("nominal", s(&id)),
        ("alignment", s("none")),
        ("method", s("shortest")),
        ("max_distance", V::Num(1e-3)),
        ("max_angle", V::Num(0.5)),
    ];
    let field = done(send(&mut t, "compare.surface_cad@1", obj(&compare)));
    assert_eq!(num(&field, &["report", "valid"]), 5.0);
    // All five stand 0.03 mm out of the material.
    let bands = V::Arr([-1e-4, 2.99e-5, 3.01e-5, 1e-4].map(V::Num).to_vec());
    let id_of_field = text(&field, &["outputs", "0", "element"]).to_string();
    let bins = done(send(&mut t, "compare.surface_bin@1", obj(&[("field", s(&id_of_field)), ("bands", bands)])));
    assert_eq!(at(&bins, &["bins"]), &V::Arr(vec![V::Num(2.0); 5]), "{bins:?}");
    // Nominal elements from the faces.
    let file = fs::read_to_string(part("brep/block_with_hole.stp")).unwrap();
    let faces = file.lines().filter_map(|l| l.split_once("=ADVANCED_FACE")).map(|(n, _)| s(n)).collect();
    let extract = obj(&[("body", s(&id)), ("faces", V::Arr(faces))]);
    let env = send(&mut t, "geo.extract_nominal@1", extract);
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    let V::Arr(made) = at(&env.result.unwrap(), &["created"]).clone() else { panic!() };
    assert_eq!(made.len(), 7);
    // The project opens again and has the same body.
    drop(t);
    let mut t = open(&base);
    assert_eq!(look(&mut t), valid);
    // Undo goes back before the import, one command at a time.
    for _ in 0..4 {
        done(send(&mut t, "journal.undo@1", obj(&[])));
    }
    let env = send(&mut t, "geo.describe_body@1", obj(&[("body", s(&id))]));
    assert_eq!(env.outcome, Outcome::Failed);
    done(import(&mut t, "block_with_hole.stp"));
    look(&mut t);
}

#[test]
fn an_incomplete_file_says_what_is_missing() {
    let base = folder("cad-incomplete", &["brep/skipped_surface.stp"]);
    let mut t = open(&base);
    let a = done(import(&mut t, "skipped_surface.stp"));
    assert_eq!((at(&a, &["complete"]), num(&a, &["left_out_count"])), (&V::Bool(false), 1.0));
    assert_eq!(num(&a, &["elements", "0", "faces_missing"]), 1.0);
    let line = at(&a, &["left_out", "0"]);
    assert_eq!(text(line, &["code"]), "geometry_skipped.unsupported");
    assert!(text(line, &["says"]).contains("SURFACE_REPLICA"));
    assert!(text(&a, &["notes", "0"]).contains("1 faces are missing"));
}

/// One open shell of `n` by `n` square faces of 1 mm that share their edges.
fn sheet(n: usize) -> String {
    use std::fmt::Write;
    let whole = fs::read_to_string(part("brep/cube_ap242.stp")).unwrap();
    let head = whole.split_once("DATA;").unwrap().0;
    let mut o = format!("{head}DATA;\n");
    let mut id = 0;
    let mut add = |text: String| {
        id += 1;
        writeln!(o, "#{id}={text};").unwrap();
        id
    };
    let point =
        |add: &mut dyn FnMut(String) -> usize, x: usize, y: usize| add(format!("CARTESIAN_POINT('',({x}.,{y}.,0.))"));
    let origin = point(&mut add, 0, 0);
    let dirs = ["1.,0.,0.", "0.,1.,0.", "0.,0.,1."].map(|d| add(format!("DIRECTION('',({d}))")));
    let axes = add(format!("AXIS2_PLACEMENT_3D('',#{origin},#{},#{})", dirs[2], dirs[0]));
    let plane = add(format!("PLANE('',#{axes})"));
    let along = [0, 1].map(|k| add(format!("VECTOR('',#{},1.)", dirs[k])));
    let at = |i: usize, j: usize| i * (n + 1) + j;
    let mut points = vec![];
    for i in 0..=n {
        for j in 0..=n {
            let p = point(&mut add, i, j);
            points.push((p, add(format!("VERTEX_POINT('',#{p})"))));
        }
    }
    let mut edges = [vec![0; (n + 1) * (n + 1)], vec![0; (n + 1) * (n + 1)]];
    for i in 0..=n {
        for j in 0..=n {
            for (k, (a, b)) in [(i + 1, j), (i, j + 1)].into_iter().enumerate() {
                if a <= n && b <= n {
                    let ((p, from), (_, to)) = (points[at(i, j)], points[at(a, b)]);
                    let line = add(format!("LINE('',#{p},#{})", along[k]));
                    edges[k][at(i, j)] = add(format!("EDGE_CURVE('',#{from},#{to},#{line},.T.)"));
                }
            }
        }
    }
    let mut faces = vec![];
    for i in 0..n {
        for j in 0..n {
            let sides = [
                (edges[0][at(i, j)], "T"),
                (edges[1][at(i + 1, j)], "T"),
                (edges[0][at(i, j + 1)], "F"),
                (edges[1][at(i, j)], "F"),
            ];
            let sides = sides.map(|(e, s)| format!("#{}", add(format!("ORIENTED_EDGE('',*,*,#{e},.{s}.)")))).join(",");
            let ring = add(format!("EDGE_LOOP('',({sides}))"));
            let bound = add(format!("FACE_OUTER_BOUND('',#{ring},.T.)"));
            faces.push(format!("#{}", add(format!("ADVANCED_FACE('',(#{bound}),#{plane},.T.)"))));
        }
    }
    let shell = add(format!("OPEN_SHELL('',({}))", faces.join(",")));
    let model = add(format!("SHELL_BASED_SURFACE_MODEL('sheet',(#{shell}))"));
    let mm = add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))".into());
    let rad = add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))".into());
    let context = add(format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{rad}))REPRESENTATION_CONTEXT('',''))"
    ));
    add(format!("MANIFOLD_SURFACE_SHAPE_REPRESENTATION('',(#{model}),#{context})"));
    o + "ENDSEC;\nEND-ISO-10303-21;\n"
}

#[test]
fn ac11_a_large_body_is_kept_in_pieces_and_a_cancelled_one_not_at_all() {
    const N: usize = 135;
    let base = folder("cad-large", &[]);
    fs::write(base.join("cad/sheet.stp"), sheet(N)).unwrap();
    let (before, blobs) = (entries(&base), walk(&base.join("p/blobs")));
    // Cancelled as soon as the call runs.
    let mut port = opened(&base).into_port();
    let canceller = port.canceller();
    let watcher = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while !canceller.cancel() {
            assert!(start.elapsed() < Duration::from_secs(60), "the call never ran");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::time::Instant::now()
    });
    let command = fid_types::CommandId::parse(IMPORT).unwrap();
    let params = obj(&[("source", s("root:cad/sheet.stp"))]);
    let reply = port.call(&BusCall { command, params, dry_run: false });
    let ended = std::time::Instant::now();
    assert!(matches!(&reply, ApiReply::Failed(e) if format!("{e:?}").contains("cancelled")), "{reply:?}");
    assert!(ended.duration_since(watcher.join().unwrap()) < Duration::from_secs(15));
    drop(port);
    assert_eq!((entries(&base), walk(&base.join("p/blobs"))), (before, blobs));

    let mut t = open(&base);
    let a = done(import(&mut t, "sheet.stp"));
    assert_eq!((num(&a, &["bodies"]), num(&a, &["faces"])), (1.0, (N * N) as f64));
    let digest = text(&a, &["elements", "0", "body_digest"]);
    drop(t);
    let object = recorded(&base).0;
    assert_ne!(text(&object, &["bodies", "0", "object"]), digest, "the encoding fits into one blob");
    let mut t = open(&base);
    let d = done(send(&mut t, "geo.describe_body@1", obj(&[("body", at(&a, &["elements", "0", "id"]).clone())])));
    assert_eq!(text(&d, &["body_digest"]), digest);
}

/// The body of the import event in the journal, and how many there are.
fn recorded(base: &Path) -> (V, usize) {
    use fid_journal::{Field, Journal};
    let store = fid_store::Store::open(&base.join("p"), OpenMode::Write).unwrap();
    let mut found = vec![];
    Journal::on_store(&store, "record")
        .unwrap()
        .for_each_verified_entry::<()>(|entry| {
            let Some(V::Arr(events)) = entry.payload.values.get(&Field::Events) else { return Ok(()) };
            let events = events.iter().map(|e| fid_bus::handler::Event::from_value(e.clone()).unwrap());
            found.extend(events.filter(|e| e.type_id().as_str() == IMPORT).map(|e| e.body().clone()));
            Ok(())
        })
        .unwrap()
        .unwrap();
    (found.pop().unwrap(), found.len() + 1)
}

/// The command is a function of the bytes of the file and of the project: run again on the state
/// before the import, it gives the event in the journal. Only the commitment to the principal is
/// another one, because each journal entry has its own salt, and with it the digest over it.
#[test]
fn ac8_the_event_is_the_same_when_it_is_made_again() {
    let base = folder("cad-again", &["brep/spline_seam.stp"]);
    let mut t = open(&base);
    first_entry(&mut t);
    let a = done(import(&mut t, "spline_seam.stp"));
    done(send(&mut t, "journal.undo@1", obj(&[])));
    drop(t);
    let (event, count) = recorded(&base);
    assert_eq!((count, at(&event, &["answer"])), (1, &a));
    let mut port = opened(&base).into_port();
    let command = fid_types::CommandId::parse(IMPORT).unwrap();
    let params = obj(&[("source", s("root:cad/spline_seam.stp"))]);
    let ApiReply::DryRun { result } = port.call(&BusCall { command, params, dry_run: true }) else { panic!() };
    let again = at(&result, &["events", "0", "body"]);
    let words = |v: &V| String::from_utf8(fid_canon::to_canonical_bytes(v).unwrap()).unwrap();
    let salted = |event: &V| {
        let provenance = at(event, &["record", "provenance"]);
        let digest = text(event, &["record", "provenance_sha256"]);
        let made = fid_types::Digest::from_bytes(fid_canon::digest_bytes(words(provenance).as_bytes()).0);
        assert_eq!(digest, made.as_str());
        let commit = text(provenance, &["principal", "commit"]);
        words(event).replace(commit, "C").replace(digest, "P")
    };
    assert_ne!(words(again), words(&event));
    assert_eq!(salted(again), salted(&event));
}
