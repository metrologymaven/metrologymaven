//! `sign.export_package@1` on a real project, and what the verifier finds in the package (TRUST.PKG.EXPORT AC-8 to
//! AC-10, TRUST.REPLAY.RUN AC-6 and AC-7).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_pkg::reader::{FileOpener, PackageReader};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use fid_vreplay::value::{judge, Answer, Call, Judgement, Kernel, Reason, VALUES_PATH};
use std::path::{Path, PathBuf};

const EXPORT: &str = "sign.export_package@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn export_roots(base: &Path) -> fid_bus::policy::fs::Roots {
    let row = |id: &str, path: &Path| obj(&[("id", s(id)), ("kind", s("export")), ("path", s(path.to_str().unwrap()))]);
    let roots = CValue::Arr(vec![row("work", base), row("out", &base.join("out"))]);
    fid_bus::policy::fs::Roots::from_value(&roots).unwrap()
}

struct Project {
    base: PathBuf,
    t: Track,
}

impl Project {
    fn new(name: &str) -> Project {
        let base = temp_dir(name);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir(base.join("out")).unwrap();
        let h = host(plain_host(), PortKind::Cli, export_roots(&base));
        // As a person does it: the journal of a new project begins with a session.
        let mut p = Project { base, t: tracker(h.into_transport()) };
        p.done("project.create_project@1", &[("target", s("root:work/p")), ("label", s("Bracket"))]);
        p.t = tracker({
            let mut h = host(plain_host(), PortKind::Cli, export_roots(&p.base));
            h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
            h.into_transport()
        });
        p
    }

    /// The same project with an agent at work.
    fn into_agent(mut self) -> Project {
        drop(self.t);
        let roots = export_roots(&self.base);
        let mut h =
            InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        self.t = tracker(h.into_transport());
        self
    }

    fn done(&mut self, command: &str, params: &[(&str, CValue)]) -> CValue {
        let e = send(&mut self.t, command, obj(params));
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command}: {e:?}");
        e.result.unwrap()
    }

    /// A measured bore of radius 5 mm, and its fitted cylinder.
    fn bore(&mut self, name: &str) -> (String, String) {
        let points = (0..48).map(|i| {
            let (a, z) =
                (f64::from(i % 12) * std::f64::consts::FRAC_PI_6 + f64::from(i) * 0.02, f64::from(i / 12) * 0.004);
            let r = 0.005 + f64::from(i % 5) * 1e-6;
            CValue::Arr([0.1 + r * a.cos(), 0.05 + r * a.sin(), z].map(CValue::Num).to_vec())
        });
        let set = [("name", s(&format!("{name} points"))), ("points", CValue::Arr(points.collect()))];
        let set = text_at(&self.done("geo.create_point_set@1", &set), &["element"]).unwrap();
        let fit = self.done("fit.ls_cylinder@1", &[("element", s(&set)), ("name", s(name))]);
        (set, text_at(&fit, &["element"]).unwrap())
    }

    fn export(&mut self, elements: &[&str], name: &str) -> Envelope {
        let elements = CValue::Arr(elements.iter().map(|e| s(e)).collect());
        send(&mut self.t, EXPORT, obj(&[("elements", elements), ("root", s("root:out")), ("name", s(name))]))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.base.join("out").join(name)
    }
}

/// The kernel of this build.
struct Native;

impl Kernel for Native {
    fn output(&mut self, call: &Call) -> Result<Vec<u8>, Reason> {
        let asked = fid_kci::KernelCall {
            algorithm: fid_kci::AlgorithmId::parse(&call.algorithm).unwrap(),
            params: call.params.clone(),
            seed: call.seed,
            inputs: vec![(call.input.clone(), fid_kci::kci::sha256::sha256_digest(&call.input))],
        };
        let result = fid_kci::evaluate(&fid_kernel::table().unwrap(), &asked);
        result.map(|r| r.output().to_vec()).map_err(|e| Reason::Kernel(e.to_string()))
    }
}

fn member(file: &Path, path: &str) -> Vec<u8> {
    let mut reader = PackageReader::open(std::fs::File::open(file).unwrap()).unwrap();
    reader.read_member(path, 1 << 28).unwrap().unwrap_or_else(|| panic!("no {path}"))
}

fn judged(file: &Path) -> Judgement {
    judge(&member(file, VALUES_PATH), &member(file, "journal/segment.jsonl"), &mut Native).unwrap()
}

fn verify(args: &[&str]) -> (u8, String) {
    let out = fid_verify::replay::run(&FileOpener, args);
    (out.code, String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
}

/// AC-8 with the kernel of this build: the value in the package is what the kernel calculates from the points.
#[test]
fn ac8_a_value_of_a_real_project_is_calculated_again() {
    let mut p = Project::new("package-value");
    let (_, bore) = p.bore("Bore A");
    let (_, other) = p.bore("Bore B");
    let e = p.export(&[&bore], "bore.fidpkg");
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let result = e.result.unwrap();
    let file = p.file("bore.fidpkg");
    let bytes = std::fs::read(&file).unwrap();
    let sha = fid_canon::digest_bytes(&bytes).to_string();
    assert_eq!(text_at(&result, &["sha256"]), Some(sha));
    let CValue::Obj(o) = &result else { panic!() };
    assert_eq!((&o["bytes"], &o["values"]), (&CValue::Num(bytes.len() as f64), &CValue::Num(1.0)));

    let j = judged(&file);
    assert_eq!((j.values.len(), j.unread), (1, 0));
    let v = &j.values[0];
    assert_eq!((v.row.element.as_str(), v.name.as_deref(), v.later), (bore.as_str(), Some("Bore A"), None));
    assert_eq!(
        v.answer,
        Answer::Same { unchecked: vec!["local_optimum_only".into(), "optimum".into(), "rules".into()] }
    );

    // The entry names no kernel, so that the verifier alone cannot say it.
    let path = file.to_str().unwrap();
    let (code, said) = verify(&[path]);
    assert_eq!(code, 8, "{said}");
    assert!(
        said.contains("0 of 1 value") && said.contains("KERNEL_UNNAMED") && said.contains("not checked names"),
        "{said}"
    );
    let whole = fid_verify::cli::run(&FileOpener, "fid-verify", &[path, "--replay"]);
    let whole = String::from_utf8(whole.stdout).unwrap();
    assert!(whole.contains("values_apart"), "{whole}");

    // Two values, in the order of their IDs, and the export before is in the journal of this one.
    let e = p.export(&[&other, &bore], "both.fidpkg");
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let j = judged(&p.file("both.fidpkg"));
    assert_eq!(j.values.len(), 2);
    assert!(j.values.iter().all(|v| matches!(v.answer, Answer::Same { .. })), "{j:?}");
}

/// AC-9: the package has the events of the journal, and not who made them.
#[test]
fn ac9_the_package_does_not_say_who_measured() {
    let mut p = Project::new("package-privacy");
    let (_, bore) = p.bore("Bore A");
    assert_eq!(p.export(&[&bore], "bore.fidpkg").outcome, Outcome::Committed);
    let segment = String::from_utf8(member(&p.file("bore.fidpkg"), "journal/segment.jsonl")).unwrap();
    let mut events = 0;
    for line in segment.lines() {
        let CValue::Obj(line) = fid_canon::parse(line.as_bytes()).unwrap() else { panic!() };
        let Some(CValue::Obj(payload)) = line.get("payload") else { continue };
        assert!(payload.keys().all(|k| k == "events" || k == "salts"), "{:?}", payload.keys());
        let CValue::Obj(salts) = &payload["salts"] else { panic!() };
        assert!(salts.keys().all(|k| k == "events"));
        events += usize::from(payload.contains_key("events"));
    }
    assert!(events >= 2);
    let user = os_user();
    assert!(!segment.contains(&format!("\"{}\"", user.as_str())), "the user stands in the package");
}

/// AC-11: a value that an agent made is exported like any other, on its own branch and after the promotion, also
/// when others have worked on other branches since. The points may come from main and the fit from the agent.
#[test]
fn ac11_a_promoted_value_of_an_agent_is_exported() {
    let mut p = Project::new("package-agent");
    let (points, mine) = p.bore("Bore A");
    let mut p = p.into_agent();
    let (_, theirs) = p.bore("Bore B");
    let mixed = p.done("fit.ls_cylinder@1", &[("element", s(&points)), ("name", s("Bore A again"))]);
    let mixed = text_at(&mixed, &["element"]).unwrap();
    let all = [mine.as_str(), theirs.as_str(), mixed.as_str()];
    let same = |file: &Path| {
        let j = judged(file);
        assert_eq!((j.values.len(), j.unread), (3, 0));
        assert!(j.values.iter().all(|v| matches!(v.answer, Answer::Same { .. }) && v.later.is_none()), "{j:?}");
    };
    let e = p.export(&all, "branch.fidpkg");
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    same(&p.file("branch.fidpkg"));

    let diff = p.done("journal.diff_branch@1", &[("source", s("agent/claude/1")), ("target", s("main"))]);
    let digest = fid_canon::digest(&diff).unwrap().to_string();
    let head = |side: &str| s(&text_at(&diff, &[side, "head"]).unwrap());
    p.done(
        "journal.promote_branch@1",
        &[
            ("source", s("agent/claude/1")),
            ("target", s("main")),
            ("source_head", head("source")),
            ("target_head", head("target")),
            ("diff", s(&digest)),
        ],
    );
    // The agent goes on elsewhere, so the last step of the journal is on a branch that main knows nothing of.
    p.bore("Bore C");
    drop(p.t);
    let mut h = host(plain_host(), PortKind::Cli, export_roots(&p.base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut p = Project { base: p.base, t: tracker(h.into_transport()) };
    let e = p.export(&all, "main.fidpkg");
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    same(&p.file("main.fidpkg"));
}

/// AC-10: refusals say what is wrong, and leave neither a file nor an entry.
#[test]
fn ac10_what_cannot_be_exported() {
    let mut p = Project::new("package-refused");
    let (points, bore) = p.bore("Bore A");
    assert_eq!(p.export(&[&bore], "taken.fidpkg").outcome, Outcome::Committed);
    let before = std::fs::read(p.file("taken.fidpkg")).unwrap();
    let entries = journal_headers(&p.base.join("p")).len();
    let nobody = "01900000-0000-7000-8000-000000000001";
    for (elements, name, says) in [
        (vec![points.as_str()], "a.fidpkg", "is of the kind element.point_set, and this needs the kind feature"),
        (vec![bore.as_str(), points.as_str()], "a.fidpkg", "/elements/1"),
        (vec![nobody], "a.fidpkg", "/elements/0"),
        (vec![bore.as_str()], "taken.fidpkg", "pkg.exists"),
        (vec![], "a.fidpkg", "elements"),
        (vec![bore.as_str()], "../a.fidpkg", "name"),
        (vec![bore.as_str()], "a.zip", "name"),
    ] {
        let e = p.export(&elements, name);
        assert_eq!(e.outcome, Outcome::Failed, "{name}: {e:?}");
        assert!(format!("{:?}", e.error).contains(says), "{says}: {e:?}");
    }
    assert_eq!(std::fs::read(p.file("taken.fidpkg")).unwrap(), before);
    assert_eq!(std::fs::read_dir(p.base.join("out")).unwrap().count(), 1);
    assert_eq!(journal_headers(&p.base.join("p")).len(), entries);
    // A preview says the same size and digest, and writes nothing.
    let more = [("elements", CValue::Arr(vec![s(&bore)])), ("root", s("root:out")), ("name", s("b.fidpkg"))];
    let looked = p.done(EXPORT, &[&more[..], &[("preview", CValue::Bool(true))]].concat());
    assert_eq!(std::fs::read_dir(p.base.join("out")).unwrap().count(), 1);
    let written = p.done(EXPORT, &more);
    assert_eq!(text_at(&looked, &["sha256"]), text_at(&written, &["sha256"]));
}

/// AC-8, and AC-6 and AC-7 of TRUST.REPLAY.RUN, with the reference kernel in the sandbox. Needs a module that this
/// repository does not hold (`fid-vreplay/tests/real_kernel.rs` says how to build it).
#[test]
#[ignore = "needs FID_KERNEL_WASM, the sealed kernel module"]
fn a_trial_with_the_reference_kernel() {
    let kernel = std::env::var("FID_KERNEL_WASM").expect("FID_KERNEL_WASM");
    let mut p = Project::new("package-trial");
    let (_, bore) = p.bore("Bore A");
    assert_eq!(p.export(&[&bore], "bore.fidpkg").outcome, Outcome::Committed);
    let file = p.file("bore.fidpkg");
    let (code, said) = verify(&[file.to_str().unwrap(), "--kernel", &kernel]);
    println!("{said}");
    assert_eq!(code, 8, "{said}");
    let mut lines = said.lines().skip(1);
    assert!(lines.next().unwrap().contains("a trial with a kernel that the project did not name"), "{said}");
    assert!(lines.next().unwrap().contains("1 of 1 value"), "{said}");
}

/// D-076, 9: an export is made again byte for byte from the entries, although the session that made it left its
/// header in the journal only with it, and although its file is gone. `replay_record.rs` relies on this.
#[test]
fn an_export_replays_from_its_entry() {
    assert!(fid_compose::observe::AUDITED.contains(&EXPORT));
    let mut p = Project::new("package-replay");
    let (_, bore) = p.bore("bore");
    let first = p.export(&[&bore], "first.fidpkg");
    assert_eq!(first.outcome, Outcome::Committed, "{first:?}");
    // The first command of a session: its header comes into the journal with this entry.
    let roots = CValue::Arr(vec![
        obj(&[("id", s("work")), ("kind", s("export")), ("path", s(p.base.to_str().unwrap()))]),
        obj(&[("id", s("out")), ("kind", s("export")), ("path", s(p.base.join("out").to_str().unwrap()))]),
    ]);
    p.t = tracker(host(plain_host(), PortKind::Cli, Default::default()).into_transport());
    let mut h = host(plain_host(), PortKind::Cli, fid_bus::policy::fs::Roots::from_value(&roots).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    p.t = tracker(h.into_transport());
    let second = p.export(&[&bore], "second.fidpkg");
    assert_eq!(second.outcome, Outcome::Committed, "{second:?}");
    let last = text_at(first.result.as_ref().unwrap(), &["sha256"]);
    assert_ne!(last, text_at(second.result.as_ref().unwrap(), &["sha256"]), "it holds the entry of the first one");
    p.t = tracker(host(plain_host(), PortKind::Cli, Default::default()).into_transport());
    std::fs::remove_dir_all(p.base.join("out")).unwrap();
    let report = worker(&p.base.join("p"), &p.base.join("fid-replay-0"), &[]).unwrap();
    let CValue::Obj(o) = &report else { panic!() };
    let CValue::Arr(entries) = &o["entries"] else { panic!("{report:?}") };
    let of = |e: &&CValue| text_at(e, &["command"]).as_deref() == Some(EXPORT);
    let found: Vec<_> =
        entries.iter().filter(of).map(|e| (text_at(e, &["outcome"]), text_at(e, &["reason"]))).collect();
    assert_eq!(found, [(Some("IDENTICAL".to_owned()), None), (Some("IDENTICAL".to_owned()), None)]);
}
