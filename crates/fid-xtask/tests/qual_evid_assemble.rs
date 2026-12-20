//! Acceptance criteria of spec node QUAL.EVID.ASSEMBLE. The reports and the expected files are
//! written by `fixtures/qual/evid/assemble/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_qual::evid::layout::{MemberKind, Statement};
use fid_xtask::qual::evid::assemble::{parse_members, run, AsmError, Known};
use fid_xtask::rel::version::Channel;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixtures() -> PathBuf {
    root().join("fixtures/qual/evid/assemble")
}

fn release_list() -> PathBuf {
    root().join("release/evidence-members.toml")
}

/// Every file below `dir`, by its path with `/`.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(d) = open.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap().replace('\\', "/");
                out.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    out
}

struct Case {
    dir: PathBuf,
    inputs: PathBuf,
    list: PathBuf,
}

impl Case {
    /// A copy of the inputs in a new folder for this test.
    fn new(name: &str) -> Case {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-evid-assemble").join(name);
        let _ = fs::remove_dir_all(&dir);
        for (file, bytes) in files(&fixtures().join("inputs")) {
            let dest = dir.join("inputs").join(file);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(dest, bytes).unwrap();
        }
        Case { inputs: dir.join("inputs"), dir, list: release_list() }
    }

    fn out(&self) -> PathBuf {
        self.dir.join("out")
    }

    fn change(&self, file: &str, from: &str, to: &str) {
        let path = self.inputs.join(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{file}: {from}");
        fs::write(path, text.replace(from, to)).unwrap();
    }

    fn run_as(&self, release: &str, channel: &str) -> (i32, String) {
        let complete = fs::read(fixtures().join("expected/complete/statement.json")).unwrap();
        let commit = Statement::from_json(&complete).unwrap().commit().to_string();
        let run = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
            .args(["qual", "evidence", "assemble", "--release", release, "--channel", channel, "--commit", &commit])
            .args([Path::new("--inputs"), &self.inputs, Path::new("--members"), &self.list])
            .args([Path::new("--out"), &self.out()])
            .output()
            .unwrap();
        (run.status.code().unwrap(), String::from_utf8(run.stdout).unwrap())
    }

    fn run(&self) -> (i32, String) {
        self.run_as("v1.4.0", "stable")
    }

    /// The run must stop with the expected completeness file and nothing else.
    fn stops_as(&self, expected: &str) -> String {
        let (code, printed) = self.run();
        assert_eq!(code, 1, "{printed}");
        let expected = files(&fixtures().join("expected").join(expected));
        assert_eq!(files(&self.out().join("evidence")), expected);
        printed
    }

    /// The text of the completeness file of a run that stops.
    fn problems(&self) -> String {
        let (code, printed) = self.run();
        assert_eq!(code, 1, "{printed}");
        let mut files = files(&self.out().join("evidence"));
        assert_eq!(files.len(), 1, "{:?}", files.keys());
        String::from_utf8(files.remove("completeness.json").unwrap()).unwrap()
    }
}

/// The files of the bundle must be those that the statement lists, and the expected two.
fn assert_bundle(case: &Case, expected: &str) -> Statement {
    let mut bundle = files(&case.out().join("evidence"));
    for (name, bytes) in files(&fixtures().join("expected").join(expected)) {
        assert_eq!(bundle.remove(&name).unwrap(), bytes, "{name}");
    }
    let bytes = fs::read(case.out().join("evidence/statement.json")).unwrap();
    let statement = Statement::from_json(&bytes).unwrap();
    for m in statement.members().iter().filter(|m| m.published) {
        let copy = bundle.remove(&m.path).unwrap();
        assert!(files(&case.inputs).values().any(|input| *input == copy), "{}", m.path);
        assert_eq!(fid_canon::digest_bytes(&copy).to_string(), format!("sha256:{}", m.sha256));
    }
    assert!(bundle.is_empty(), "{:?}", bundle.keys());
    statement
}

#[test]
fn ac1_whole_inputs_give_the_bundle() {
    let case = Case::new("complete");
    let (code, printed) = case.run();
    assert_eq!((code, printed.as_str()), (0, "evidence: complete, 12 members\n"));
    let statement = assert_bundle(&case, "complete");
    assert!(statement.members().iter().all(|m| m.published));
    // A second run does not add to a bundle that is there.
    let (code, printed) = case.run();
    assert_eq!(code, 2);
    assert!(printed.starts_with("ASM-CONFIG: --out ") && printed.ends_with(" is not empty\n"), "{printed}");
}

#[test]
fn ac2_a_missing_member_stops_the_release() {
    let case = Case::new("missing-vex");
    fs::remove_file(case.inputs.join("sbom/vex.json")).unwrap();
    let printed = case.stops_as("missing-vex");
    assert!(printed.starts_with("missing vex/vex.json (vex): there is no sbom/vex.json\n"), "{printed}");
}

#[test]
fn ac3_a_report_about_another_kernel_stops_the_release() {
    let case = Case::new("wrong-kernel");
    let statistics = fs::read_to_string(case.inputs.join("ors/statistics.json")).unwrap();
    let digest = &statistics[statistics.find("sha256:").unwrap()..][..71];
    case.change("ors/statistics.json", digest, &format!("sha256:{}", "0".repeat(64)));
    case.stops_as("wrong-kernel");
}

#[test]
fn ac4_a_restricted_member_is_listed_and_not_copied() {
    let mut case = Case::new("restricted");
    case.list = fixtures().join("restricted.toml");
    assert_eq!(case.run().0, 0);
    let statement = assert_bundle(&case, "restricted");
    assert_eq!(statement.members().iter().filter(|m| !m.published).count(), 1);
    // A check that failed is listed as such; whether the release goes on is for its own gate.
    let mut case = Case::new("restricted-failed");
    case.list = fixtures().join("restricted.toml");
    case.change("kernel/validation-report.json", "\"ok\"", "\"not ok\"");
    assert_eq!(case.run().0, 0);
    let text = fs::read_to_string(case.out().join("evidence/statement.json")).unwrap();
    assert!(text.contains("\"pass_status\":\"fail\""), "{text}");
}

/// Each change of one report is found, with the member and the reason.
#[test]
fn reports_that_do_not_fit_are_named() {
    let zeros = "0".repeat(64);
    let cases = [
        (
            "kernel/xart-report.json",
            "\"wasm_artifact_sha256\":\"sha256:",
            format!("\"wasm_artifact_sha256\":\"sha256:{zeros}"),
            "xart_report",
            "but kernel_wasm of the kernel manifest is sha256:",
        ),
        (
            "kernel/xart-report.json",
            "\"wasm_artifact_sha256\"",
            "\"another_field\"".into(),
            "xart_report",
            "/wasm_artifact_sha256: is not there or no text",
        ),
        (
            "kernel/xart-report.json",
            "\"pass\"",
            "\"maybe\"".into(),
            "xart_report",
            "/gate is neither \\\"pass\\\" nor \\\"fail\\\"",
        ),
        (
            "kernel/validation-report.json",
            "\"rdl_suite_digest\":\"sha256:",
            "\"rdl_suite_digest\":\"".into(),
            "validation_report",
            "but rdl_suite of the kernel manifest is sha256:",
        ),
        (
            "kernel/rdl-release.json",
            "\"suite_digest\":\"sha256:",
            "\"suite_digest\":\"sha256:x".into(),
            "rdl_release",
            "but rdl_suite of the kernel manifest is sha256:",
        ),
        ("replay/corpus-report.json", "{", "".into(), "replay_corpus", "cannot be read as JSON"),
        // Also where no field is compared.
        ("sbom/vex.json", "{", "".into(), "vex", "cannot be read as JSON"),
        (
            "kernel/kernel-manifest.json",
            "{\"artifacts\"",
            "{ \"artifacts\"".into(),
            "kernel_manifest",
            "no kernel manifest: ",
        ),
    ];
    for (i, (file, from, to, kind, why)) in cases.into_iter().enumerate() {
        let case = Case::new(&format!("change-{i}"));
        case.change(file, from, &to);
        let text = case.problems();
        assert_eq!(text.matches("\"problem\":\"mismatched\"").count(), 1, "{text}");
        assert!(text.contains(&format!("\"kind\":\"{kind}\"")) && text.contains(why), "{why}: {text}");
    }
    // All problems are listed at once, sorted by kind.
    let case = Case::new("several");
    fs::write(case.inputs.join("sbom/vex.json"), "").unwrap();
    fs::remove_file(case.inputs.join("evidence/anomalies.json")).unwrap();
    case.change("kernel/xart-report.json", "\"pass\"", "1");
    let text = case.problems();
    let places: Vec<usize> = ["anomalies/anomalies.json", "vex/vex.json", "xart_report/xart-report.json"]
        .iter()
        .map(|p| text.find(p).unwrap())
        .collect();
    assert!(places.is_sorted() && text.contains("the file is empty"), "{text}");
}

/// The members of a nightly build need not be whole; what is there is still compared.
#[test]
fn a_member_that_is_not_required_may_be_absent() {
    let mut case = Case::new("nightly");
    let list = fs::read_to_string(release_list()).unwrap();
    case.list = case.dir.join("members.toml");
    // Without the manifest nothing could be compared, so it stays required.
    let none = list.replace("required = true", "required = false");
    fs::write(&case.list, &none).unwrap();
    let (code, printed) = case.run_as("v1.4.0-nightly.20261216", "nightly");
    assert!(code == 2 && printed.contains("exactly one kernel_manifest, a required one"), "{printed}");
    fs::write(&case.list, none.replacen("required = false", "required = true", 1)).unwrap();
    fs::remove_file(case.inputs.join("sbom/vex.json")).unwrap();
    let (code, printed) = case.run_as("v1.4.0-nightly.20261216", "nightly");
    assert_eq!(code, 0, "{printed}");
    assert_eq!(printed, "note: vex/vex.json is not required and not there\nevidence: complete, 11 members\n");
    // A report that is there is compared, required or not.
    let other = Case { list: case.list.clone(), ..Case::new("nightly-wrong") };
    other.change("kernel/xart-report.json", "\"wasm_artifact_sha256\":\"sha256:", "\"wasm_artifact_sha256\":\"");
    let (code, printed) = other.run_as("v1.4.0-nightly.20261216", "nightly");
    assert!(code == 1 && printed.contains("mismatched xart_report/xart-report.json"), "{printed}");
    // REQ-QUAL.EVID.ASSEMBLE-001: for a release this list will not do, and nothing is written.
    let case = Case { list: case.list, ..Case::new("not-required") };
    let (code, printed) = case.run();
    assert_eq!(code, 2);
    assert_eq!(printed, "ASM-CONFIG: channel stable needs a required member of kind anomalies\n");
    assert!(!case.out().exists());
}

/// One entry for the SBOMs of all downloads: each is a member, and none is missing only if one is there.
#[test]
fn an_entry_with_a_star_takes_every_file_that_ends_so() {
    let case = Case::new("star");
    fs::write(case.inputs.join("sbom/a.spdx.json"), "{}").unwrap();
    fs::write(case.inputs.join("sbom/a.spdx.json.txt"), "{}").unwrap();
    assert_eq!(case.run().0, 0);
    let bundle = files(&case.out().join("evidence/sbom"));
    let names: Vec<&str> = bundle.keys().map(String::as_str).collect();
    assert_eq!(names, ["a.spdx.json", "metrology-maven-linux.spdx.json", "metrology-maven-windows.spdx.json"]);
    let case = Case::new("star-none");
    for system in ["linux", "windows"] {
        fs::remove_file(case.inputs.join(format!("sbom/metrology-maven-{system}.spdx.json"))).unwrap();
    }
    let text = case.problems();
    assert!(text.contains("\"path\":\"sbom/*.spdx.json\",\"problem\":\"missing\""), "{text}");
}

/// A manifest with two modules does not say which of them a report is about.
#[test]
fn two_modules_in_the_manifest_fit_no_report() {
    let case = Case::new("modules");
    let file = "kernel/kernel-manifest.json";
    let text = fs::read_to_string(case.inputs.join(file)).unwrap();
    let start = text.find("{\"role\":\"wasm\"").unwrap();
    let module = &text[start..=start + text[start..].find('}').unwrap()];
    let second = module.replace("wasm32-wasip1", "wasm32-wasip2");
    case.change(file, module, &format!("{module},{second}"));
    let text = case.problems();
    assert!(!text.contains("no kernel manifest"), "{text}");
    assert_eq!(text.matches("has not exactly one kernel_wasm").count(), 2, "{text}");
}

/// The digest of the core can be asked for besides the one that stands for the kernel.
#[test]
fn a_report_can_name_the_core_as_well() {
    let mut case = Case::new("core");
    case.list = case.dir.join("members.toml");
    let (from, to) =
        ("names = { \"/wasm_artifact_sha256\"", "names = { \"/core\" = \"kernel_core\", \"/wasm_artifact_sha256\"");
    let list = fs::read_to_string(release_list()).unwrap();
    assert_eq!(list.matches(from).count(), 1);
    fs::write(&case.list, list.replace(from, to)).unwrap();
    let manifest = fs::read_to_string(case.inputs.join("kernel/kernel-manifest.json")).unwrap();
    let (_, digest) = manifest.split_once("\"core_digest\":\"").unwrap();
    case.change("kernel/xart-report.json", "{", &format!("{{\"core\":\"{}\",", &digest[..71]));
    let (code, printed) = case.run();
    assert_eq!(code, 0, "{printed}");
    let wrong = Case { list: case.list.clone(), ..Case::new("core-wrong") };
    wrong.change("kernel/xart-report.json", "{", &format!("{{\"core\":\"sha256:{}\",", "0".repeat(64)));
    assert!(wrong.problems().contains("but kernel_core of the kernel manifest is sha256:"));
}

/// What the statement could not list is a problem of that file, and the gate gets to read it.
#[test]
fn files_that_cannot_be_members_are_named() {
    let case = Case::new("name");
    fs::write(case.inputs.join("sbom/Setup.spdx.json"), "{}").unwrap();
    let text = case.problems();
    assert!(text.contains("cannot have a file of this name") && text.contains("sbom/Setup.spdx.json"), "{text}");
    let list = fs::read_to_string(release_list()).unwrap();
    // `sbom/*.json` takes the files of two other entries as well.
    let mut case = Case::new("twice");
    case.list = case.dir.join("members.toml");
    fs::write(&case.list, list.replace("sbom/*.spdx.json", "sbom/*.json")).unwrap();
    let text = case.problems();
    assert_eq!(text.matches("the file is another member already").count(), 2, "{text}");
    // Two folders, one name.
    let mut case = Case::new("place");
    case.list = case.dir.join("members.toml");
    let second = "\n[[member]]\nkind = \"vex\"\ninput = \"more/vex.json\"\nproducer = \"X\"\nrequired = true\nredistribution = \"public\"\n";
    fs::write(&case.list, list + second).unwrap();
    fs::create_dir(case.inputs.join("more")).unwrap();
    fs::write(case.inputs.join("more/vex.json"), "{}").unwrap();
    assert_eq!(case.problems().matches("two files have this place in the bundle").count(), 1);
}

#[test]
fn wrong_calls_write_nothing() {
    let case = Case::new("calls");
    let list = fs::read(release_list()).unwrap();
    fs::write(case.dir.join("members.toml"), list).unwrap();
    for commit in ["", "1234", &"A".repeat(40), &"g".repeat(40)] {
        let e = run("v1.4.0", Channel::Stable, commit, &case.inputs, &case.dir.join("members.toml"), &case.out());
        assert!(matches!(e, Err(AsmError::Config(m)) if m.starts_with("--commit")), "{commit}");
        assert!(!case.out().exists());
    }
    for (release, channel) in [("1.4.0", "stable"), ("v1.4.0-beta.1", "stable"), ("v1.4.0", "canary")] {
        assert_eq!(case.run_as(release, channel).0, 2, "{release} {channel}");
        assert!(!case.out().exists());
    }
    // A folder in the place of a file.
    fs::remove_file(case.inputs.join("sbom/vex.json")).unwrap();
    fs::create_dir(case.inputs.join("sbom/vex.json")).unwrap();
    let (code, printed) = case.run();
    assert_eq!((code, printed.as_str()), (2, "ASM-IO: sbom/vex.json: is no file\n"));
}

/// REQ-005. Windows lets only some users make links, so this runs elsewhere.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_inputs_is_refused() {
    let case = Case::new("link");
    let (vex, outside) = (case.inputs.join("sbom/vex.json"), case.dir.join("vex.json"));
    fs::rename(&vex, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &vex).unwrap();
    assert_eq!(case.run(), (2, "ASM-IO: sbom/vex.json: leads out of --inputs\n".to_string()));
    assert!(!case.out().exists());
}

#[test]
fn the_list_of_the_release_is_whole() {
    let list = fs::read(release_list()).unwrap();
    let specs = parse_members(&list, Channel::Stable).unwrap();
    assert_eq!(specs.len(), MemberKind::ALL.len());
    let judged: Vec<_> = specs.iter().filter(|s| s.status.is_some()).map(|s| s.kind).collect();
    assert_eq!(judged, [MemberKind::XartReport, MemberKind::VulnGate]);
    assert!(specs.iter().all(|s| s.omission_reason.is_none()));
    let xart = specs.iter().find(|s| s.kind == MemberKind::XartReport).unwrap();
    assert_eq!(xart.names, [("/wasm_artifact_sha256".to_string(), Known::KernelWasm)]);
}

#[test]
fn a_wrong_list_is_refused() {
    let list = fs::read_to_string(release_list()).unwrap();
    let xart = "names = { \"/wasm_artifact_sha256\" = \"kernel_wasm\" }";
    let suite = ", \"/rdl_suite_digest\" = \"rdl_suite\"";
    let vex = "input = \"sbom/vex.json\"";
    for (from, to, why) in [
        ("members/1", "members/2", "needs schema"),
        (xart, "", "a xart_report has to name the kernel"),
        (xart, "names = { \"/wasm_artifact_sha256\" = \"rdl_suite\" }", "a xart_report has to name the kernel"),
        // Two builds can have one core.
        (xart, "names = { \"/core\" = \"kernel_core\" }", "a xart_report has to name the kernel"),
        (xart, "names = { \"/wasm_artifact_sha256\" = \"wasm\" }", "is no field with a known digest"),
        (xart, "names = { \"wasm_artifact_sha256\" = \"kernel_wasm\" }", "is no field with a known digest"),
        (suite, "", "a validation_report has to name the reference data"),
        ("names = { \"/suite_digest\" = \"rdl_suite\" }", "", "a rdl_release has to name the reference data"),
        ("pass = \"pass\", fail = \"fail\"", "pass = \"pass\", fail = \"pass\"", "two different texts"),
        ("pass = \"pass\", fail = \"fail\"", "pass = \"pass\"", "status must have field, pass and fail"),
        (vex, "input = \"../vex.json\"", "input must be a plain path"),
        (vex, "input = \"/vex.json\"", "input must be a plain path"),
        (vex, "input = \"sbom\\\\vex.json\"", "input must be a plain path"),
        (vex, "input = \"sbom/v*.json\"", "input may have one *"),
        (vex, "input = \"sbom/*\"", "input may have one *"),
        (vex, "input = \"*/vex.json\"", "input may have one *"),
        (vex, "input = \"sbom/**.json\"", "input may have one *"),
        (vex, "input = \"sbom/vuln-gate.json\"", "sbom/vuln-gate.json is in the list twice"),
        (vex, "input = \"sbom/vex.json\"\nomission_reason = \"x\"", "a public member has no omission_reason"),
        (vex, "input = \"sbom/vex.json\"\nnote = \"x\"", "there is no field \"note\""),
        ("kind = \"vex\"", "kind = \"vax\"", "\"vax\" is no kind of member"),
        ("kind = \"vex\"", "kind = \"kernel_manifest\"", "exactly one kernel_manifest"),
        ("kind = \"vex\"", "kind = \"sbom\"", "needs a required member of kind vex"),
        ("input = \"kernel/kernel-manifest.json\"", "input = \"kernel/*.json\"", "exactly one kernel_manifest"),
    ] {
        assert_eq!(list.matches(from).count(), 1, "{from}");
        let e = parse_members(list.replace(from, to).as_bytes(), Channel::Beta).unwrap_err();
        assert!(matches!(&e, AsmError::Config(m) if m.contains(why)), "{why}: {e}");
    }
}
