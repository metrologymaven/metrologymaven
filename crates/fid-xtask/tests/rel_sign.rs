//! Acceptance criteria of spec node ECO.REL.SIGN.CUSTODY. Expected envelopes and signatures come from
//! `fixtures/rel/sign/make_fixtures.py`, which shares no code with the tool.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::rel::custody::{approval_record, check_approvers, check_workflow, check_workflows, Approved};
use fid_xtask::rel::keys::{check, KeyRow, KeysError, TEST_KEYS};
use fid_xtask::rel::sign::{presign_digest, sign, Key, KeyClass, Published, Request, SignFail};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rel/sign")
}

struct Temp(PathBuf);

impl Temp {
    /// A copy of the fixtures to change.
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("fid-rel-sign-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for file in files(&fixtures()) {
            let to = dir.join(&file);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(fixtures().join(&file), to).unwrap();
        }
        Temp(dir)
    }

    /// Signs `set` (`ok`, `lts`, `nightly`) with its approval, as the run it is for, with a test key whose
    /// class is what `KEYS.md` would say.
    fn sign_as(&self, set: &str, class: KeyClass, key: &str, listed: &str) -> Result<Files, SignFail> {
        let approval = self.0.join(format!("{set}-approval.json"));
        self.request(set, class, key, listed, approval.exists().then_some(&approval), Some("4711"))
    }

    fn request(
        &self,
        set: &str,
        class: KeyClass,
        key: &str,
        listed: &str,
        approval: Option<&PathBuf>,
        run_id: Option<&str>,
    ) -> Result<Files, SignFail> {
        let rows = [row(key, listed)];
        sign(&Request {
            approval: approval.map(PathBuf::as_path),
            run_id,
            inputs: &self.0.join(set),
            class,
            key: &|| Ok(Key::from_pem(&pem(key)).unwrap()),
            published: Published { rows: &rows, allow_test_keys: true },
        })
    }

    fn release(&self, set: &str) -> Result<Files, SignFail> {
        self.sign_as(set, KeyClass::Release, "release", "release")
    }

    /// The command line, with a key folder of its own.
    fn cli(&self, args: &[&str], key: Option<&str>) -> Output {
        std::fs::create_dir_all(self.0.join("keys")).unwrap();
        if !self.0.join("KEYS.md").exists() {
            std::fs::write(self.0.join("KEYS.md"), format!("{TABLE}\n")).unwrap();
        }
        let mut c = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
        c.args(["rel", "sign", "--inputs", "ok", "--approval", "ok-approval.json", "--run-id", "4711", "--out", "out"]);
        c.args(args).current_dir(&self.0).env_remove("TEST_KEY");
        key.map(|k| c.env("TEST_KEY", k));
        c.output().unwrap()
    }

    fn edit(&self, file: &str, from: &str, to: &str) {
        let path = self.0.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{file} has no {from}");
        std::fs::write(path, text.replace(from, to)).unwrap();
    }

    fn refused(&self, o: &Output, exit: i32, code: &str) {
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(exit), "{err}");
        assert!(err.starts_with(code), "{err}");
        assert!(!self.0.join("out").exists(), "something was written");
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Files = Vec<(String, Vec<u8>)>;

const TABLE: &str = "| File | Class | Fingerprint | Valid from | Valid until | Status |\n|---|---|---|---|---|---|";

fn pem(key: &str) -> String {
    std::fs::read_to_string(fixtures().join(format!("{key}-NEVER-TRUST.pem"))).unwrap()
}

fn row(key: &str, class: &str) -> KeyRow {
    let fingerprint = TEST_KEYS[usize::from(key == "nightly")].to_string();
    let text = |s: &str| s.to_string();
    KeyRow {
        file: text("k.pem"),
        class: text(class),
        fingerprint,
        valid_from: text("2026-01-01"),
        valid_until: text("2099-01-01"),
        status: text("active"),
    }
}

fn code<T>(r: Result<T, SignFail>) -> String {
    match r {
        Ok(_) => "signed".into(),
        Err(e) => e.to_string(),
    }
}

fn starts(got: String, want: &str) {
    assert!(got.starts_with(want), "expected {want}, got: {got}");
}

/// Every file below `dir`, relative and sorted.
fn files(dir: &Path) -> Vec<PathBuf> {
    fn walk(at: &Path, base: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(at).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().to_path_buf());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn same_as_reference(got: &Files, set: &str) {
    let dir = fixtures().join(format!("expected-{set}"));
    let mut names: Vec<PathBuf> = got.iter().map(|(n, _)| PathBuf::from(n)).collect();
    names.sort();
    assert_eq!(names, files(&dir));
    for (name, bytes) in got {
        assert!(std::fs::read(dir.join(name)).unwrap() == *bytes, "{set}: {name} differs");
    }
}

#[test]
fn an_approved_release_gets_the_signatures_of_the_reference() {
    // AC-1, AC-7, and REQ-007: what comes out has nothing of the key.
    let t = Temp::new("ok");
    for set in ["ok", "lts"] {
        let got = t.release(set).unwrap();
        same_as_reference(&got, set);
        assert!(got == t.release(set).unwrap());
        let secret = pem("release").lines().nth(1).unwrap().to_string();
        assert!(got.iter().all(|(_, b)| !String::from_utf8_lossy(b).contains(&secret)));
    }
}

#[test]
fn a_nightly_build_is_signed_with_the_nightly_key_and_no_approval() {
    let t = Temp::new("nightly");
    same_as_reference(&t.sign_as("nightly", KeyClass::Nightly, "nightly", "nightly").unwrap(), "nightly");
}

#[test]
fn any_change_after_the_approval_stops_the_signing() {
    // AC-2: a byte, a new file, a missing file, the verdict.
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("byte", |p| std::fs::write(p.join("metrologymaven-fid-1.4.0-windows-x86_64.msi"), "x").unwrap()),
        ("new", |p| std::fs::write(p.join("more.zip"), "x").unwrap()),
        ("gone", |p| std::fs::remove_file(p.join("metrologymaven-fid-1.4.0-ubuntu-x86_64.deb")).unwrap()),
        ("gates", |p| std::fs::write(p.join("release-gates.json"), "{}").unwrap()),
    ];
    for (name, change) in changes {
        let t = Temp::new(name);
        change(&t.0.join("ok/presign"));
        starts(code(t.release("ok")), "SIGN-DIGEST-MISMATCH");
        let o = t.cli(&["--key-env", "TEST_KEY"], None);
        t.refused(&o, 1, "SIGN-DIGEST-MISMATCH");
    }
}

#[test]
fn nothing_is_signed_without_a_complete_approval() {
    // AC-3
    let t = Temp::new("approval");
    let none = t.request("ok", KeyClass::Release, "release", "release", None, Some("4711"));
    starts(code(none), "SIGN-NO-APPROVAL");
    let gone = t.0.join("gone.json");
    starts(
        code(t.request("ok", KeyClass::Release, "release", "release", Some(&gone), Some("4711"))),
        "SIGN-NO-APPROVAL",
    );
    for (from, to, want) in [
        ("\"a-person\"", "\"\"", "SIGN-NO-APPROVAL"),
        ("\"a-person\"", "\"helper[bot]\"", "SIGN-NO-APPROVAL"),
        ("\"2026-12-01T09:00:00Z\"", "\"yesterday\"", "SIGN-NO-APPROVAL"),
        ("\"run_id\"", "\"run\"", "SIGN-NO-APPROVAL"),
        ("\"started_by\"", "\"by\"", "SIGN-NO-APPROVAL"),
        ("\"v1.4.0\"", "\"1.4\"", "SIGN-NO-APPROVAL"),
        // The one who started the release may not approve it, however the name is written.
        ("\"a-person\"", "\"B-Person\"", "SIGN-SELF-APPROVAL"),
    ] {
        std::fs::copy(fixtures().join("ok-approval.json"), t.0.join("ok-approval.json")).unwrap();
        t.edit("ok-approval.json", from, to);
        starts(code(t.release("ok")), want);
    }
}

#[test]
fn an_approval_is_good_for_its_own_run_only() {
    let t = Temp::new("run");
    let approval = t.0.join("ok-approval.json");
    for run in [None, Some("4712"), Some("")] {
        starts(
            code(t.request("ok", KeyClass::Release, "release", "release", Some(&approval), run)),
            "SIGN-NO-APPROVAL it was given in run 4711",
        );
    }
}

/// Approves what is in `<set>/presign` now.
fn approve_again(t: &Temp, set: &str) {
    let old = presign_digest(&fixtures().join(set).join("presign")).unwrap();
    let new = presign_digest(&t.0.join(set).join("presign")).unwrap();
    std::fs::copy(fixtures().join(format!("{set}-approval.json")), t.0.join(format!("{set}-approval.json"))).unwrap();
    t.edit(&format!("{set}-approval.json"), &old, &new);
}

#[test]
fn only_what_the_gates_passed_is_signed() {
    let gates = "ok/presign/release-gates.json";
    for (from, to, want) in [
        ("\"pass\"", "\"block\"", "SIGN-GATES"),
        ("\"v1.4.0\"", "\"v1.5.0\"", "SIGN-GATES"),
        ("\"channel\":\"stable\"", "\"channel\":\"none\"", "SIGN-GATES"),
        // v1.4.0 is no beta. It can be an LTS release, but these statements are of a stable one.
        ("\"channel\":\"stable\"", "\"channel\":\"beta\"", "SIGN-GATES"),
        ("\"channel\":\"stable\"", "\"channel\":\"lts\"", "SIGN-RELEASE-MISMATCH"),
    ] {
        let t = Temp::new("gates");
        t.edit(gates, from, to);
        approve_again(&t, "ok");
        starts(code(t.release("ok")), want);
    }
    // Another release, approved and passed: these statements are not its own.
    let t = Temp::new("other");
    t.edit(gates, "v1.4.0", "v1.5.0");
    approve_again(&t, "ok");
    t.edit("ok-approval.json", "v1.4.0", "v1.5.0");
    starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH");
}

#[test]
fn only_the_approved_files_are_signed() {
    let deb = "metrologymaven-fid-1.4.0-ubuntu-x86_64.deb";
    let sha = |bytes: &[u8]| fid_canon::digest_bytes(bytes).to_string().replace("sha256:", "");
    let old = sha(&std::fs::read(fixtures().join("ok/presign").join(deb)).unwrap());
    let everywhere = ["SHA256SUMS", "sums-statement.json", "release-manifest.json", "feeds/stable.json"];
    let put = |t: &Temp, file: &str| t.edit(&format!("ok/statements/{file}"), &old, &sha(b"other"));

    // No system signs a .deb, so another one was not approved, even where all statements agree.
    let t = Temp::new("deb");
    everywhere.iter().for_each(|f| put(&t, f));
    starts(code(t.release("ok")), &format!("SIGN-RELEASE-MISMATCH {deb} is not the file that was approved"));
    // The statements have to agree with each other.
    for file in everywhere {
        let t = Temp::new("one");
        put(&t, file);
        starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH");
    }
    // A file that nobody approved, and an approved one that is not there.
    for (more, want) in [(true, "SIGN-RELEASE-MISMATCH"), (false, "SIGN-RELEASE-MISMATCH")] {
        let t = Temp::new("files");
        let presign = t.0.join("ok/presign");
        if more {
            std::fs::remove_file(presign.join(deb)).unwrap();
        } else {
            std::fs::write(presign.join("more.deb"), "x").unwrap();
        }
        approve_again(&t, "ok");
        starts(code(t.release("ok")), want);
    }
}

#[test]
fn a_feed_is_the_one_of_the_approved_release() {
    // The feed of another version, channel, address or key.
    for (from, to, want) in [
        ("\"version\":\"1.4.0\"", "\"version\":\"1.3.0\"", "SIGN-RELEASE-MISMATCH"),
        ("https://releases.example/", "https://evil.example/", "SIGN-RELEASE-MISMATCH"),
        ("https://metrologymaven.example/download", "https://evil.example/", "SIGN-RELEASE-MISMATCH"),
        ("\"signing_key\":\"release\"", "\"signing_key\":\"nightly\"", "SIGN-KEY-CLASS"),
    ] {
        let t = Temp::new("feed");
        t.edit("ok/statements/feeds/stable.json", from, to);
        starts(code(t.release("ok")), want);
    }
    let t = Temp::new("two");
    let feeds = |set: &str| t.0.join(set).join("statements/feeds");
    std::fs::copy(feeds("lts").join("lts.json"), feeds("ok").join("lts.json")).unwrap();
    starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH feeds/lts.json");
    // The other lines of an LTS feed stay as they were approved.
    let t = Temp::new("lts");
    t.edit("lts/statements/feeds/lts.json", "1.0.9", "1.0.8");
    starts(code(t.release("lts")), "SIGN-RELEASE-MISMATCH");
    let t = Temp::new("previous");
    std::fs::remove_file(t.0.join("lts/presign/previous-feed.json")).unwrap();
    approve_again(&t, "lts");
    starts(code(t.release("lts")), "SIGN-RELEASE-MISMATCH");
}

#[test]
fn a_key_signs_only_payloads_of_its_class() {
    let t = Temp::new("class");
    use KeyClass::{Nightly, Release};
    // AC-4: what the caller says does not fit the payload.
    starts(code(t.sign_as("ok", Nightly, "nightly", "nightly")), "SIGN-KEY-CLASS");
    let nobody = t.request("ok", Nightly, "nightly", "nightly", None, None);
    starts(code(nobody), "SIGN-KEY-CLASS");
    let feeds = |set: &str, name: &str| t.0.join(set).join("statements/feeds").join(name);
    std::fs::copy(feeds("ok", "stable.json"), feeds("nightly", "stable.json")).unwrap();
    starts(code(t.sign_as("nightly", Nightly, "nightly", "nightly")), "SIGN-KEY-CLASS feeds/stable.json");
    std::fs::remove_file(feeds("nightly", "stable.json")).unwrap();
    // It fits, but the key is not what the caller says.
    starts(code(t.sign_as("nightly", Nightly, "release", "release")), "SIGN-KEY-CLASS");
    starts(code(t.sign_as("ok", Release, "nightly", "nightly")), "SIGN-KEY-CLASS");
    starts(code(t.sign_as("ok", Release, "release", "packaging")), "SIGN-KEY-CLASS");
    // A key that is retired or not listed.
    let approval = t.0.join("ok-approval.json");
    let with = |rows: &[KeyRow], allow_test_keys: bool| {
        code(sign(&Request {
            approval: Some(&approval),
            run_id: Some("4711"),
            inputs: &t.0.join("ok"),
            class: Release,
            key: &|| Ok(Key::from_pem(&pem("release")).unwrap()),
            published: Published { rows, allow_test_keys },
        }))
    };
    let listed = row("release", "release");
    assert_eq!(with(std::slice::from_ref(&listed), true), "signed");
    starts(with(&[], true), "SIGN-KEY-UNAVAILABLE KEYS.md has no active key");
    starts(with(&[KeyRow { status: "retired".into(), ..listed.clone() }], true), "SIGN-KEY-UNAVAILABLE");
    starts(with(&[listed], false), "SIGN-KEY-UNAVAILABLE");
}

#[test]
fn the_command_line_never_takes_a_test_key() {
    let t = Temp::new("testkey");
    let o = t.cli(&["--key-env", "TEST_KEY"], Some(&pem("release")));
    t.refused(&o, 1, "SIGN-KEY-UNAVAILABLE");
    assert!(String::from_utf8_lossy(&o.stderr).contains("test key"));
    // Nor does the list of the project's keys, where the check is on the public half.
    std::fs::write(
        t.0.join("KEYS.md"),
        format!("{TABLE}\n| `k.pem` | release | {} | 2026-01-01 | 2099-01-01 | active |\n", TEST_KEYS[0]),
    )
    .unwrap();
    let public = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=\n-----END PUBLIC KEY-----\n";
    std::fs::write(t.0.join("keys/k.pem"), public).unwrap();
    let found = check(&t.0.join("keys"), &t.0.join("KEYS.md"), "2026-12-22").unwrap_err();
    assert_eq!(found, [KeysError::TestKey("k.pem".into())]);
    t.refused(&t.cli(&["--key-env", "TEST_KEY"], Some(&pem("release"))), 2, "SIGN-INPUT KEYS-TEST-KEY");
}

#[test]
fn every_private_key_in_the_fixtures_is_a_known_test_key() {
    let root = fixtures().join("../..");
    let mut seen = 0;
    for file in files(&root).iter().filter(|f| f.extension().is_some_and(|e| e == "pem")) {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        if let Ok(key) = Key::from_pem(&text) {
            let fingerprint = fid_sign_core::Signer::public_key(&key).fingerprint().to_string();
            assert!(TEST_KEYS.contains(&fingerprint.as_str()), "{}", file.display());
            seen += 1;
        }
    }
    assert!(seen >= 3, "{seen}");
}

#[test]
fn statements_that_disagree_are_not_signed() {
    for (file, from, to) in [
        ("sums-statement.json", "\"release\":\"1.4.0\"", "\"release\":\"1.4.1\""),
        ("evidence-statement.json", "\"release\":\"1.4.0\"", "\"release\":\"1.4.1\""),
        ("evidence-statement.json", "\"channel\":\"stable\"", "\"channel\":\"lts\""),
        ("evidence-statement.json", "\"commit\":\"c", "\"commit\":\"d"),
        ("release-manifest.json", "\"version\":\"1.4.0\"", "\"version\":\"1.4.1\""),
        ("release-manifest.json", "\"channel\":\"stable\"", "\"channel\":\"beta\""),
        ("SHA256SUMS", ".msi\n", ".msi \n"),
    ] {
        let t = Temp::new("disagree");
        t.edit(&format!("ok/statements/{file}"), from, to);
        starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH");
    }
    for file in ["evidence-statement.json", "SHA256SUMS", "feeds/stable.json"] {
        let t = Temp::new("missing");
        std::fs::remove_file(t.0.join("ok/statements").join(file)).unwrap();
        starts(code(t.release("ok")), "SIGN-INPUT");
    }
}

#[test]
fn a_key_that_is_not_there_or_not_one_is_never_shown() {
    let t = Temp::new("key");
    t.refused(&t.cli(&["--key-env", "TEST_KEY"], None), 1, "SIGN-KEY-UNAVAILABLE TEST_KEY: the variable is not set");
    let secret = "MC4CAQAwBQYDK2VwBCIEIJ1hsZ3v";
    let wrapped = format!("-----BEGIN PRIVATE KEY-----\n{secret}\n-----END PRIVATE KEY-----\n");
    for (name, value) in [
        ("TEST_KEY", secret),
        ("TEST_KEY", &wrapped),
        // The key where the name of its variable should be.
        (secret, ""),
        (&wrapped, ""),
    ] {
        let o = t.cli(&["--key-env", name], Some(value));
        t.refused(&o, 1, "SIGN-KEY-UNAVAILABLE");
        assert!(!String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).contains(secret));
    }
    t.refused(&t.cli(&["--pkcs11", "pkcs11:token=x"], None), 1, "SIGN-KEY-UNAVAILABLE");
}

#[test]
fn an_output_folder_with_files_is_refused() {
    let t = Temp::new("full");
    std::fs::create_dir(t.0.join("out")).unwrap();
    std::fs::write(t.0.join("out/old"), "x").unwrap();
    assert_eq!(t.cli(&["--key-env", "TEST_KEY"], None).status.code(), Some(2));
    assert_eq!(files(&t.0.join("out")), [PathBuf::from("old")]);
}

#[test]
fn ssh_keygen_accepts_the_signature_over_the_checksums() {
    // AC-5
    let run = |sums: &Path, namespace: &str| {
        Command::new("ssh-keygen")
            .args(["-Y", "verify", "-n", namespace, "-I", "release@test.invalid", "-f"])
            .arg(fixtures().join("release-allowed-signers"))
            .arg("-s")
            .arg(fixtures().join("expected-ok/SHA256SUMS.sig"))
            .stdin(std::fs::File::open(sums).unwrap())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    };
    // The first test shows that the tool writes exactly this file.
    let sums = fixtures().join("ok/statements/SHA256SUMS");
    let o = match run(&sums, "fid-release") {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("skipped: no ssh-keygen here");
            return;
        }
        o => o.unwrap(),
    };
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!run(&sums, "file").unwrap().status.success());
    assert!(!run(&fixtures().join("nightly/statements/SHA256SUMS"), "fid-release").unwrap().status.success());
}

#[test]
fn only_a_job_in_the_signing_environment_names_the_release_key() {
    // AC-6: the workflows of this repository, then ones that show the check can fail.
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    assert_eq!(check_workflows(&real).unwrap(), Vec::<String>::new());

    let key = "KEY: ${{ secrets.RELEASE_SIGNING_KEY }}";
    let good = [
        format!("jobs:\n  sign:\n    environment: release-signing\n    env:\n      {key}\n"),
        format!("jobs:\n  sign:\n    env:\n      {key}\n    environment:\n      name: 'release-signing' # asked\n"),
        "# RELEASE_SIGNING_KEY\njobs:\n  a:\n    steps: []\n".to_string(),
    ];
    for w in good {
        assert_eq!(check_workflow("w.yml", &w), Vec::<String>::new(), "{w}");
    }
    let bad = [
        format!("jobs:\n  sign:\n    env:\n      {key}\n"),
        format!("jobs:\n  a:\n    environment: release-signing\n  b:\n    env:\n      {key}\n"),
        format!("jobs:\n  a:\n    environment: release-signing-not\n    env:\n      {key}\n"),
        format!("jobs:\n  a:\n    environment: ${{{{ inputs.env }}}}\n    env:\n      {key}\n"),
        // The name of an environment of a step, of an output, or in a text is not that of the job.
        format!("jobs:\n  a:\n    steps:\n      - environment: release-signing\n        name: release-signing\n    env:\n      {key}\n"),
        format!("env:\n  {key}\njobs:\n  a:\n    environment: release-signing\n"),
        format!("jobs:\n  a:\n    environment: release-signing\nenv:\n  {key}\n"),
        "jobs:\n  a: { env: { K: \"${{ secrets.release_signing_key }}\" } }\n".to_string(),
        "jobs:\n  a:\n    uses: x/y@z\n    secrets: inherit\n".to_string(),
        "jobs:\n  a:\n    uses: x/y@z\n    secrets: \"inherit\"\n".to_string(),
        format!("jobs:\n  a:\n    steps:\n      - run: |\n          # {key}\n"),
        format!("jobs:\n  a:\n    env:\n      X: \"a # {key}\"\n"),
        "jobs:\n  a:\n    env:\n      ALL: ${{ toJSON( secrets ) }}\n".to_string(),
        "jobs:\n  a:\n    env:\n      K: ${{ secrets[inputs.name] }}\n".to_string(),
    ];
    for w in bad {
        assert!(!check_workflow("w.yml", &w).is_empty(), "accepted:\n{w}");
    }
}

#[test]
fn a_bot_among_the_approvers_is_found() {
    let ok = br#"[{"login":"a-person","type":"User","id":1}]"#;
    assert_eq!(check_approvers(ok).unwrap(), Vec::<String>::new());
    for bad in [
        r#"[{"login":"a-person","type":"User"},{"login":"helper[bot]","type":"Bot"}]"#,
        r#"[{"login":"helper[bot]","type":"User"}]"#,
        r#"[{"login":"team","type":"Organization"}]"#,
        "[]",
    ] {
        assert_eq!(check_approvers(bad.as_bytes()).unwrap().len(), 1, "{bad}");
    }
    assert!(check_approvers(br#"[{"login":"a-person"}]"#).is_err());
    assert!(check_approvers(b"{}").is_err());
}

#[test]
fn the_approval_record_is_the_one_the_signing_asks_for() {
    // REQ-003
    let expected = std::fs::read(fixtures().join("ok-approval.json")).unwrap();
    let digest = presign_digest(&fixtures().join("ok/presign")).unwrap();
    let what = Approved {
        tag: "v1.4.0",
        presign_digest: &digest,
        run_id: "4711",
        started_by: "b-person",
        at: "2026-12-01T09:00:00Z",
    };
    let row = |state: &str, environment: &str, login: &str, kind: &str| {
        format!(
            r#"{{"state":"{state}","comment":"","environments":[{{"name":"{environment}"}}],"user":{{"login":"{login}","type":"{kind}"}}}}"#
        )
    };
    let good = row("approved", "release-signing", "a-person", "User");
    let other = row("rejected", "docs", "c-person", "User");
    assert_eq!(approval_record(format!("[{other},{good}]").as_bytes(), what).unwrap(), expected);
    for bad in [
        "[]".to_string(),
        format!("[{other}]"),
        format!("[{good},{}]", row("rejected", "release-signing", "b-person", "User")),
        format!("[{}]", row("approved", "release-signing", "helper[bot]", "Bot")),
        "[{}]".to_string(),
    ] {
        assert!(approval_record(bad.as_bytes(), what).is_err(), "{bad}");
    }
    let list = format!("[{good}]");
    for wrong in [
        Approved { tag: "1.4.0", ..what },
        Approved { presign_digest: "sha256:00", ..what },
        Approved { run_id: "", ..what },
        Approved { started_by: "", ..what },
        Approved { started_by: "A-Person", ..what },
        Approved { at: "now", ..what },
    ] {
        assert!(approval_record(list.as_bytes(), wrong).is_err(), "{wrong:?}");
    }
}
