//! Acceptance criteria of spec node KRN.MAN.MANI.GEN (AC-1, AC-3, AC-4 and the typed errors)
//! at library level. Every expected file comes from `fixtures/man/gen-toy-v1/make_fixtures.py`
//! (Python hashlib, json and tomllib, and the pure-Python KRN.MAN.MANI.IMPL oracle), never from
//! this crate. The runner path (`fid-xart` and the pinned WASM runner, AC-2) runs in CI through
//! `scripts/manifest-gen-ci.sh`; here the self-report is supplied by fakes that behave like the
//! runner's table.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use fid_kci::kci::sha256_digest;
use fid_kci::Digest;
use fid_manifest_gen::gen::{
    self, expected_answer, field, parse_artifacts, parse_xart_table, render_constant, self_report_call_set,
    ArtifactList, ArtifactSpec, Config, GenError, SelfReport, SelfReporter, TableIdentity,
};

fn toy() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/man/gen-toy-v1")
}

fn read(rel: &str) -> Vec<u8> {
    fs::read(toy().join(rel)).unwrap()
}

fn core_digest() -> Digest {
    Digest::parse(String::from_utf8(read("expected-core-digest.txt")).unwrap().trim_end()).unwrap()
}

/// A fresh copy of the toy fixture under the test temp directory.
fn copy(name: &str) -> PathBuf {
    fn walk(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let target = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &target);
            } else {
                fs::copy(e.path(), &target).unwrap();
            }
        }
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gen-toy").join(name);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    walk(&toy(), &dir);
    dir
}

fn core_in(dir: &Path) -> Result<gen::StageOne, GenError> {
    gen::core(&Config::load(&dir.join("manifest-gen.toml")).unwrap())
}

#[test]
fn ac1_stage_one_equals_the_expected_core_and_constant() {
    let stage = core_in(&toy()).unwrap();
    assert_eq!(stage.manifest.canonical_json(), read("expected-core.json").as_slice());
    assert_eq!(stage.manifest.core_digest(), &core_digest());
    assert_eq!(stage.constant, read("expected-constant.rs"));
    assert_eq!(stage.constant_path, "shim/src/manifest_core_digest.rs");
    assert!(stage.manifest.artifacts().is_empty());
}

/// AC-4 (first half) for stage one, and no circularity: two copies in different directories
/// give the same bytes, and writing the generated constant into the workspace (as a release
/// build does) changes nothing in the core.
#[test]
fn ac4_stage_one_is_identical_across_directories_and_after_embedding() {
    let a = copy("ac4-a");
    let b = copy("ac4-b");
    let sa = core_in(&a).unwrap();
    let sb = core_in(&b).unwrap();
    assert_eq!(sa.manifest.canonical_json(), sb.manifest.canonical_json());
    assert_eq!(sa.constant, sb.constant);
    fs::write(a.join("ws").join(&sa.constant_path), sa.constant.as_slice()).unwrap();
    let again = core_in(&a).unwrap();
    assert_eq!(again.manifest.canonical_json(), read("expected-core.json").as_slice());
}

/// AC-4 (error path): a missing RDL release file is `MissingSource{reference_suite_digest}`;
/// every other source names its own field.
#[test]
fn ac4_missing_sources_name_their_field() {
    let cases = [
        ("rdl-release.json", field::REFERENCE_SUITE),
        ("rdl-freeze.json", field::REFERENCE_SUITE),
        ("solver-limits.json", field::SOLVER_LIMITS),
        ("toolchain-record.json", field::TOOLCHAIN),
        ("wasm-runtime.toml", field::REPLAY_RUNTIME),
        ("native-gate.toml", field::NATIVE_GATE),
        ("cards/geo-point-dist.toml", field::ALGORITHMS),
        ("metadata.json", field::ALGORITHMS),
        ("tracked-files.txt", field::SOURCE_TREE),
    ];
    for (i, &(file, f)) in cases.iter().enumerate() {
        let dir = copy(&format!("missing-{i}"));
        fs::remove_file(dir.join(file)).unwrap();
        let e = core_in(&dir).unwrap_err();
        assert_eq!(e, GenError::MissingSource { field: f }, "{file}");
        assert_eq!(e.code(), "missing_source");
    }
    let dir = copy("missing-rdl-key");
    let cfg = String::from_utf8(read("manifest-gen.toml")).unwrap().replace("rdl_release = \"rdl-release.json\"\n", "");
    fs::write(dir.join("manifest-gen.toml"), cfg).unwrap();
    assert_eq!(core_in(&dir).unwrap_err().to_string(), "missing_source: reference_suite_digest");
}

fn edit_config(name: &str, from: &str, to: &str) -> PathBuf {
    let dir = copy(name);
    let cfg = String::from_utf8(read("manifest-gen.toml")).unwrap();
    assert!(cfg.contains(from), "{from}");
    fs::write(dir.join("manifest-gen.toml"), cfg.replace(from, to)).unwrap();
    dir
}

#[test]
fn constant_inside_an_implementation_closure_is_refused() {
    let dir = edit_config(
        "constant-in-closure",
        "constant = \"shim/src/manifest_core_digest.rs\"",
        "constant = \"crates/knum/src/lib.rs\"",
    );
    // A well-formed constant there, so the closure check (not the content check) decides.
    fs::write(dir.join("ws/crates/knum/src/lib.rs"), render_constant(None)).unwrap();
    assert_eq!(
        core_in(&dir).unwrap_err(),
        GenError::ConstantInClosure { constant: "crates/knum/src/lib.rs".to_string() }
    );
}

/// A list of data sets that only has the name of a final release was frozen by nobody.
#[test]
fn a_release_needs_the_event_that_froze_it() {
    let dir = copy("freeze-other");
    // The same data sets under another final name, with its own right digest.
    let text = String::from_utf8(read("rdl-release.json")).unwrap();
    let covered = text.split(",\"suite_digest\"").next().unwrap().replace("rdl-release-0.1.0", "rdl-release-0.2.0");
    let digest = sha256_digest(format!("{covered}}}").as_bytes());
    fs::write(dir.join("rdl-release.json"), format!("{covered},\"suite_digest\":\"{digest}\"}}")).unwrap();
    let e = core_in(&dir).unwrap_err().to_string();
    assert!(e.contains("froze another release than rdl-release-0.2.0"), "{e}");
    let dir = copy("freeze-broken");
    let event = String::from_utf8(read("rdl-freeze.json")).unwrap().replace("rdl-freeze/v1", "rdl-freeze/v0");
    fs::write(dir.join("rdl-freeze.json"), event).unwrap();
    assert!(core_in(&dir).unwrap_err().to_string().contains("freeze event"));
}

/// The limits of the real solver can be in a manifest.
#[test]
fn the_committed_solver_limits_are_read() {
    let file = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-solv/solver-limits.json")).unwrap();
    let dir = copy("limits-real");
    fs::write(dir.join("solver-limits.json"), &file).unwrap();
    let core = core_in(&dir).unwrap();
    let text = String::from_utf8(core.manifest.canonical_json().to_vec()).unwrap();
    assert!(text.contains(&format!("\"solver_limits_digest\":\"{}\"", sha256_digest(&file).as_str())));
}

#[test]
fn malformed_sources_are_refused() {
    // Solver limits that are not canonical, lack something, or are another file.
    let limits = String::from_utf8(read("solver-limits.json")).unwrap();
    let no_version = limits.replace(",\"version\":1", "");
    let change = |from: &str, to: &str| {
        assert!(limits.contains(from), "{from}");
        limits.replace(from, to)
    };
    let canonical = "not in canonical form (RFC 8785, no trailing newline)";
    let parts = "no limits: constants, name and version";
    let (head, tail) = limits.split_once("\"name\"").unwrap();
    let swapped = format!("{{\"name\"{},{}}}", tail.trim_end_matches('}'), head.trim_matches(['{', ',']));
    let other = String::from_utf8(read("toolchain-record.json")).unwrap();
    for (text, why) in [
        (format!("{limits}\n"), canonical),
        (change(":200", ":200.0"), canonical),
        (change(":200", ":2e2"), canonical),
        (swapped, canonical),
        (no_version, parts),
        (change("\"version\":1", "\"version\":\"1\""), parts),
        (format!("{{\"constants\":[],\"name\"{tail}"), parts),
        (change("conic.limits", "other.limits"), "the name of the limits is not fid-solv.conic.limits"),
        (other, parts),
    ] {
        let dir = copy("limits-invalid");
        fs::write(dir.join("solver-limits.json"), text).unwrap();
        let e = core_in(&dir).unwrap_err();
        assert!(matches!(e, GenError::SourceInvalid { field: "solver_limits_digest", .. }), "{e}");
        assert!(e.to_string().ends_with(why), "{e}");
    }
    // A toolchain record for another lockfile.
    let dir = copy("record-lockfile");
    let lock = sha256_digest(&read("ws/Cargo.lock"));
    let other = sha256_digest(b"another Cargo.lock");
    let record = String::from_utf8(read("toolchain-record.json")).unwrap().replace(lock.as_str(), other.as_str());
    fs::write(dir.join("toolchain-record.json"), record).unwrap();
    assert!(matches!(core_in(&dir).unwrap_err(), GenError::SourceInvalid { field: "toolchain_digest", .. }));
    // Two pre-releases, a name that the suite digest does not cover, and a file that has
    // only the digest.
    let release = String::from_utf8(read("rdl-release.json")).unwrap();
    let renamed = release.replace("rdl-release-0.1.0", "rdl-release-0.2.0");
    assert_ne!(renamed, release);
    let early = |file| String::from_utf8(read(file)).unwrap();
    let digest = &release[release.find("\"suite_digest\"").unwrap()..];
    let cases = [
        (early("rdl-candidate.json"), "rdl-release-0.1.0-candidate.1 is a pre-release"),
        (early("rdl-rc.json"), "rdl-release-0.1.0-rc.1 is a pre-release"),
        (renamed, "suite_digest is not that of the members and the name"),
        (format!("{{{digest}"), "schema, name and suite_digest have to be strings"),
    ];
    for (text, why) in cases {
        let dir = copy("rdl-invalid");
        fs::write(dir.join("rdl-release.json"), text).unwrap();
        let e = core_in(&dir).unwrap_err();
        assert!(matches!(e, GenError::SourceInvalid { field: "reference_suite_digest", .. }), "{e}");
        assert!(e.to_string().ends_with(why), "{e}");
    }
    // An unknown native_gate value.
    let dir = copy("gate-unknown");
    fs::write(dir.join("native-gate.toml"), "native_gate = \"always\"\n").unwrap();
    assert!(matches!(core_in(&dir).unwrap_err(), GenError::SourceInvalid { field: "native_gate", .. }));
    // A card for another algorithm.
    let dir = copy("card-other-id");
    fs::copy(dir.join("cards/fit-plane-lsq.toml"), dir.join("cards/geo-point-dist.toml")).unwrap();
    assert!(matches!(core_in(&dir).unwrap_err(), GenError::SourceInvalid { field: "algorithms", .. }));
    // A name the schema refuses.
    let dir = edit_config("bad-name", "name = \"toy-kernel\"", "name = \"Toy\"");
    assert!(matches!(core_in(&dir).unwrap_err(), GenError::SchemaInvalid(_)));
    // Unknown configuration keys.
    let dir = edit_config("unknown-key", "schema = \"1\"", "schema = \"1\"\nextra = \"x\"");
    let e = Config::load(&dir.join("manifest-gen.toml")).unwrap_err();
    assert!(matches!(e, GenError::SourceInvalid { field: "config", .. }), "{e}");
}

/// The excluded constant must be exactly the generator's output: `None`, or a well-formed
/// digest (an embedded constant from an earlier run is accepted and changes nothing).
#[test]
fn hand_edited_constant_is_constant_invalid() {
    let constant = "shim/src/manifest_core_digest.rs";
    let ok = copy("constant-some");
    fs::write(ok.join("ws").join(constant), render_constant(Some(&sha256_digest(b"any")))).unwrap();
    assert_eq!(core_in(&ok).unwrap().manifest.canonical_json(), read("expected-core.json").as_slice());
    let none = render_constant(None);
    let some = String::from_utf8(read("expected-constant.rs")).unwrap();
    let cases: Vec<(&str, Option<Vec<u8>>)> = vec![
        ("not the generator's output", Some(b"pub const MANIFEST_CORE_DIGEST: Option<&str> = None;\n".to_vec())),
        ("not the generator's output", Some([none.as_slice(), b"// extra\n"].concat())),
        ("not the generator's output", Some(some.replace("sha256:", "sha256:0").into_bytes())),
        ("not the generator's output", Some(some.replace("Some(\"", "Some( \"").into_bytes())),
        ("missing", None),
    ];
    for (i, (reason, bytes)) in cases.into_iter().enumerate() {
        let dir = copy(&format!("constant-bad-{i}"));
        let path = dir.join("ws").join(constant);
        match bytes {
            Some(b) => fs::write(path.as_path(), b).unwrap(),
            None => fs::remove_file(path.as_path()).unwrap(),
        }
        assert_eq!(
            core_in(&dir).unwrap_err(),
            GenError::ConstantInvalid { constant: constant.to_string(), reason },
            "case {i}"
        );
    }
}

#[test]
fn reserved_module_is_refused_in_the_configuration() {
    let dir = edit_config("reserved", "id = \"geo.point.dist@1.2.0\"", "id = \"kernel.point.dist@1.2.0\"");
    let e = Config::load(&dir.join("manifest-gen.toml")).unwrap_err();
    assert!(matches!(e, GenError::SourceInvalid { field: "config", .. }), "{e}");
}

#[test]
fn committed_constants_are_the_generated_none_form() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let kernel = fs::read(repo.join("crates/fid-kernel/src/manifest_core_digest.rs")).unwrap();
    assert_eq!(kernel, render_constant(None), "edit by fid-manifest-gen only");
    assert_eq!(read("ws/shim/src/manifest_core_digest.rs"), render_constant(None));
    assert_eq!(render_constant(Some(&core_digest())), read("expected-constant.rs"));
}

#[test]
fn expected_answer_is_the_kernel_envelope() {
    assert_eq!(expected_answer(&core_digest()).unwrap(), read("expected-self-report.json"));
    assert_eq!(
        self_report_call_set(),
        b"# KRN.MAN.MANI.GEN self-report\nmanifest_core_digest\t{\"algorithm\":\"kernel.manifest.core_digest@1.0.0\",\"inputs\":[],\"params\":\"\"}\n"
    );
}

/// Behaves like the `fid-xart` table: the artifact file's SHA-256 and the SHA-256 of `answer`.
/// It records the commands it was given.
struct Fake {
    answer: Result<(u8, Vec<u8>), String>,
    file_digest: Option<Digest>,
    commands: Vec<Vec<String>>,
}

fn fake(answer: Result<(u8, Vec<u8>), String>) -> Fake {
    Fake { answer, file_digest: None, commands: Vec::new() }
}

impl SelfReporter for Fake {
    fn report(&mut self, artifact: &ArtifactSpec, command: &[String], call_set: &[u8]) -> Result<SelfReport, String> {
        assert_eq!(call_set, self_report_call_set());
        self.commands.push(command.to_vec());
        let (exit, stdout) = self.answer.clone()?;
        let artifact_sha256 = self.file_digest.unwrap_or_else(|| sha256_digest(&fs::read(&artifact.file).unwrap()));
        Ok(SelfReport { artifact_sha256, exit, result_digest: sha256_digest(&stdout) })
    }
}

fn under(dir: &Path, p: &str) -> String {
    dir.join(p).to_string_lossy().into_owned()
}

/// The fixture's list with every path made absolute (the tests do not change directory).
fn artifacts(dir: &Path, list: &str) -> ArtifactList {
    let mut l = parse_artifacts(&fs::read(dir.join(list)).unwrap()).unwrap();
    l.runtime = l.runtime.map(|p| under(dir, &p));
    l.allow = l.allow.map(|p| under(dir, &p));
    for a in &mut l.artifacts {
        a.file = under(dir, &a.file);
    }
    l
}

#[test]
fn ac1_finish_equals_the_expected_manifest() {
    let list = artifacts(&toy(), "artifacts.toml");
    assert_eq!(list.artifacts.len(), 1);
    let a = &list.artifacts[0];
    assert_eq!((a.label().as_str(), a.kind()), ("wasm-wasm32-wasip1", "wasm"));
    let mut f = fake(Ok((0, read("expected-self-report.json"))));
    let m = gen::finish(&read("expected-core.json"), &list, &mut f).unwrap();
    // The command is derived: the pinned runner with the listed runtime, allowlist and file.
    assert_eq!(
        f.commands,
        vec![vec![
            "fid-wasm-check".to_string(),
            "run".to_string(),
            under(&toy(), "wasm-runtime.toml"),
            under(&toy(), "wasm-imports.allow"),
            a.file.clone(),
        ]]
    );
    assert_eq!(m.canonical_json(), read("expected-manifest.json").as_slice());
    let digest = String::from_utf8(read("expected-manifest-digest.txt")).unwrap();
    assert_eq!(m.manifest_digest().as_str(), digest.trim_end());
}

/// AC-3: an artifact built from a different core (its answer is the toy module `other-core`'s
/// payload), an artifact without a digest (a kernel error) and an artifact that cannot answer.
#[test]
fn ac3_a_different_core_is_core_digest_mismatch() {
    let list = artifacts(&toy(), "artifacts-other-core.toml");
    let core = read("expected-core.json");
    let other = Digest::parse("sha256:0000000000000000000000000000000000000000000000000000000000000001").unwrap();
    let e = gen::finish(&core, &list, &mut fake(Ok((0, expected_answer(&other).unwrap())))).unwrap_err();
    assert_eq!(e, GenError::CoreDigestMismatch { artifact: "wasm-wasm32-wasip1".to_string() });
    assert_eq!(e.to_string(), "core_digest_mismatch: wasm-wasm32-wasip1");
    let unset = br#"{"error":"manifest_core_digest_unset"}"#.to_vec();
    assert_eq!(gen::finish(&core, &list, &mut fake(Ok((1, unset)))).unwrap_err().code(), "core_digest_mismatch");
    // A `fid` that was built from another core (D-090).
    let mut hosts = list.clone();
    hosts.artifacts[0].role = "host".to_string();
    hosts.artifacts[0].target = "x86_64-unknown-linux-gnu".to_string();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gen-host");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("fid"), b"\x7fELF\x02\x01\x01\x00").unwrap();
    hosts.artifacts[0].file = dir.join("fid").to_string_lossy().into_owned();
    let mut other_fid = fake(Ok((0, expected_answer(&other).unwrap())));
    let e = gen::finish(&core, &hosts, &mut other_fid).unwrap_err();
    assert_eq!(e, GenError::CoreDigestMismatch { artifact: "host-x86_64-unknown-linux-gnu".to_string() });
    assert_eq!(other_fid.commands, [[hosts.artifacts[0].file.clone(), "kernel-call".to_string()]]);
    // The right bytes with a kernel-error exit are still a mismatch.
    let right = read("expected-self-report.json");
    assert_eq!(
        gen::finish(&core, &list, &mut fake(Ok((1, right.clone())))).unwrap_err().code(),
        "core_digest_mismatch"
    );
    assert_eq!(
        gen::finish(&core, &list, &mut fake(Err("timeout".to_string()))).unwrap_err(),
        GenError::SelfReportFailed { artifact: "wasm-wasm32-wasip1".to_string(), reason: "timeout".to_string() }
    );
    // The runner hashed a file other than the one finish hashed.
    let mut swapped = fake(Ok((0, right)));
    swapped.file_digest = Some(other);
    assert_eq!(gen::finish(&core, &list, &mut swapped).unwrap_err().code(), "self_report_failed");
}

/// The trust chain: a list cannot name its own command, so the file hashed is the file that
/// answers; native commands are the file itself; and the runner's runtime settings must be the
/// core's replay runtime.
#[test]
fn commands_are_derived_and_the_runtime_is_the_cores() {
    // An attempted command that runs another file is refused.
    let attempt = "runtime = \"wasm-runtime.toml\"\nallow = \"wasm-imports.allow\"\n\n[[artifact]]\nrole = \"wasm\"\n\
                   target = \"wasm32-wasip1\"\nfile = \"artifacts/toy-kernel.wasm\"\n\
                   command = [\"fid-wasm-check\", \"run\", \"wasm-runtime.toml\", \"wasm-imports.allow\", \"artifacts/other-core.wasm\"]\n";
    let e = parse_artifacts(attempt.as_bytes()).unwrap_err();
    assert_eq!(e, GenError::SourceInvalid { field: "artifacts", reason: "unknown key artifact.command".to_string() });
    // A native artifact runs as exactly its file.
    let native =
        parse_artifacts(b"[[artifact]]\nrole = \"native\"\ntarget = \"x86_64-unknown-linux-gnu\"\nfile = \"./k\"\n")
            .unwrap();
    assert_eq!(native.artifacts[0].command(&native), Some(vec!["./k".to_string()]));
    // `fid` runs as its file and the one argument with which it speaks the call protocol (D-090).
    let text = b"[[artifact]]\nrole = \"host\"\ntarget = \"x86_64-unknown-linux-gnu\"\nfile = \"dist/fid\"\n";
    let host = parse_artifacts(text).unwrap();
    assert_eq!(host.artifacts[0].command(&host), Some(vec!["dist/fid".to_string(), "kernel-call".to_string()]));
    assert_eq!(
        (host.artifacts[0].kind(), host.artifacts[0].label().as_str()),
        ("native", "host-x86_64-unknown-linux-gnu")
    );
    // A runtime file other than the core's is refused before any artifact runs.
    let mut list = artifacts(&toy(), "artifacts.toml");
    list.runtime = Some(under(&toy(), "native-gate.toml"));
    let mut f = fake(Ok((0, read("expected-self-report.json"))));
    let e = gen::finish(&read("expected-core.json"), &list, &mut f).unwrap_err();
    assert!(matches!(e, GenError::SourceInvalid { field: "replay_runtime", .. }), "{e}");
    assert!(f.commands.is_empty());
}

#[test]
fn finish_refuses_bad_stage_one_and_artifact_lists() {
    let list = artifacts(&toy(), "artifacts.toml");
    let mut f = fake(Ok((0, read("expected-self-report.json"))));
    // Not canonical (a trailing newline).
    let mut core = read("expected-core.json");
    core.push(b'\n');
    assert!(matches!(gen::finish(&core, &list, &mut f).unwrap_err(), GenError::SchemaInvalid(_)));
    // A full manifest is not a stage-one manifest.
    assert!(matches!(
        gen::finish(&read("expected-manifest.json"), &list, &mut f).unwrap_err(),
        GenError::SourceInvalid { field: "core", .. }
    ));
    let empty = ArtifactList { artifacts: Vec::new(), ..list.clone() };
    assert!(matches!(
        gen::finish(&read("expected-core.json"), &empty, &mut f).unwrap_err(),
        GenError::SourceInvalid { field: "artifacts", .. }
    ));
    // The same artifact twice is refused by the schema (artifacts strictly sorted).
    let twice = ArtifactList { artifacts: vec![list.artifacts[0].clone(), list.artifacts[0].clone()], ..list.clone() };
    assert!(matches!(
        gen::finish(&read("expected-core.json"), &twice, &mut f).unwrap_err(),
        GenError::SchemaInvalid(_)
    ));
    let head = "runtime = \"r\"\nallow = \"a\"\n";
    for bad in [
        String::new(),
        "other = 1\n".to_string(),
        format!("{head}[[artifact]]\nrole = \"wasm\"\ntarget = \"t\"\nfile = \"f\"\nextra = 1\n"),
        // Labels are checked before they are used in file names.
        format!("{head}[[artifact]]\nrole = \"../x\"\ntarget = \"t\"\nfile = \"f\"\n"),
        format!("{head}[[artifact]]\nrole = \"wasm\"\ntarget = \"../x\"\nfile = \"f\"\n"),
        format!("{head}[[artifact]]\nrole = \"wasm\"\ntarget = \"a..b\"\nfile = \"f\"\n"),
        format!("{head}[[artifact]]\nrole = \"Wasm\"\ntarget = \"t\"\nfile = \"f\"\n"),
        format!("{head}[[artifact]]\nrole = \"wasm\"\ntarget = \"t/u\"\nfile = \"f\"\n"),
        // A file read as an option, a native file that would be searched on PATH, a wasm
        // artifact without runtime settings.
        format!("{head}[[artifact]]\nrole = \"wasm\"\ntarget = \"t\"\nfile = \"-f\"\n"),
        format!("{head}[[artifact]]\nrole = \"native\"\ntarget = \"t\"\nfile = \"kernel\"\n"),
        "[[artifact]]\nrole = \"wasm\"\ntarget = \"t\"\nfile = \"f\"\n".to_string(),
    ] {
        assert!(matches!(parse_artifacts(bad.as_bytes()).unwrap_err(), GenError::SourceInvalid { .. }), "{bad:?}");
    }
}

#[test]
fn xart_table_rows_are_read_strictly() {
    let set = sha256_digest(&self_report_call_set());
    let ok = format!(
        "{{\"artifact\":\"wasm-wasm32-wasip1\",\"artifact_sha256\":\"{a}\",\"call_set_digest\":\"{set}\",\"host\":\"manifest-gen\",\
         \"kind\":\"wasm\",\"rows\":[{{\"algorithm\":\"kernel.manifest.core_digest@1.0.0\",\"call\":\"0\",\"exit\":\"0\",\
         \"name\":\"manifest_core_digest\",\"result_digest\":\"{r}\"}}],\"schema\":\"fid-xart-table@1\"}}",
        a = core_digest(),
        r = sha256_digest(b"x"),
    );
    let id =
        TableIdentity { artifact: "wasm-wasm32-wasip1".to_string(), kind: "wasm".to_string(), call_set_digest: set };
    let report = parse_xart_table(ok.as_bytes(), &id).unwrap();
    assert_eq!(report, SelfReport { artifact_sha256: core_digest(), exit: 0, result_digest: sha256_digest(b"x") });
    let other_set = sha256_digest(b"another call set").to_string();
    for (from, to) in [
        ("fid-xart-table@1", "fid-xart-table@2"),
        ("\"exit\":\"0\"", "\"exit\":\"2\""),
        ("manifest_core_digest\"", "other\""),
        ("\"rows\":[", "\"rows\":[{},"),
        ("\"artifact\":\"wasm-wasm32-wasip1\"", "\"artifact\":\"native-x\""),
        ("\"kind\":\"wasm\"", "\"kind\":\"native\""),
        ("\"host\":\"manifest-gen\"", "\"host\":\"other\""),
        (set.as_str(), other_set.as_str()),
        ("kernel.manifest.core_digest@1.0.0", "test.echo.identity@1.0.0"),
        ("\"call\":\"0\"", "\"call\":\"1\""),
    ] {
        assert!(parse_xart_table(ok.replace(from, to).as_bytes(), &id).is_err(), "{to}");
    }
}

/// A native artifact runs as its own file, so it must be an executable format (ELF, PE or
/// Mach-O), never a script; a WASM artifact must be a module.
#[test]
fn artifacts_must_be_binaries_of_their_kind() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gen-magic");
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("kernel.sh");
    fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
    let elf = dir.join("kernel-elf");
    fs::write(&elf, [0x7f, b'E', b'L', b'F', 2, 1, 1, 0]).unwrap();
    let native = |file: &Path| ArtifactList {
        wasm_check: "fid-wasm-check".to_string(),
        runtime: None,
        allow: None,
        artifacts: vec![ArtifactSpec {
            role: "native".to_string(),
            target: "x86_64-unknown-linux-gnu".to_string(),
            file: file.to_string_lossy().into_owned(),
        }],
    };
    let core = read("expected-core.json");
    let mut f = fake(Ok((0, read("expected-self-report.json"))));
    let e = gen::finish(&core, &native(&script), &mut f).unwrap_err();
    assert!(matches!(e, GenError::SourceInvalid { field: "artifacts", .. }), "{e}");
    assert!(f.commands.is_empty());
    // An ELF file passes the format check and is asked for its core digest.
    let m = gen::finish(&core, &native(&elf), &mut f).unwrap();
    assert_eq!(f.commands.len(), 1);
    assert_eq!(m.artifacts()[0].role, "native");
    // A WASM artifact that is not a module.
    let mut list = artifacts(&toy(), "artifacts.toml");
    list.artifacts[0].file = elf.to_string_lossy().into_owned();
    let e = gen::finish(&core, &list, &mut f).unwrap_err();
    assert!(matches!(e, GenError::SourceInvalid { field: "artifacts", .. }), "{e}");
}
