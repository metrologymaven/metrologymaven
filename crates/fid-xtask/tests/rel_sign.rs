//! Acceptance criteria of spec node ECO.REL.SIGN.CUSTODY. Expected envelopes and signatures come from
//! `fixtures/rel/sign/make_fixtures.py`, which shares no code with the tool.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::rel::custody::{approval_record, check_approvers, check_workflow, check_workflows, Approved};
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

    fn sign(&self, inputs: &str, key: &str, class: &str, approval: bool) -> Output {
        self.sign_to("out", inputs, key, class, approval)
    }

    fn sign_to(&self, out: &str, inputs: &str, key: &str, class: &str, approval: bool) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
        c.args(["rel", "sign", "--inputs", inputs, "--key-env", "TEST_KEY", "--out", out]).current_dir(&self.0);
        if !class.is_empty() {
            c.args(["--key-class", class]);
        }
        if approval {
            c.args(["--approval", "approval.json"]);
        }
        c.env_remove("TEST_KEY");
        if !key.is_empty() {
            c.env("TEST_KEY", std::fs::read_to_string(fixtures().join(format!("{key}-NEVER-TRUST.pem"))).unwrap());
        }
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

fn same_tree(a: &Path, b: &Path) {
    assert_eq!(files(a), files(b));
    for f in files(a) {
        assert!(std::fs::read(a.join(&f)).unwrap() == std::fs::read(b.join(&f)).unwrap(), "{} differs", f.display());
    }
}

#[test]
fn an_approved_release_gets_the_signatures_of_the_reference() {
    // AC-1, AC-7
    let t = Temp::new("ok");
    // The class is `release` when the call does not say.
    let first = t.sign("ok", "release", "", true);
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    assert!(t.sign_to("again", "ok", "release", "release", true).status.success());
    same_tree(&t.0.join("out"), &fixtures().join("expected-ok"));
    same_tree(&t.0.join("out"), &t.0.join("again"));
    // REQ-007: what was written and printed has nothing of the key.
    let pem = std::fs::read_to_string(fixtures().join("release-NEVER-TRUST.pem")).unwrap();
    let secret = pem.lines().nth(1).unwrap();
    let mut seen = [first.stdout, first.stderr].concat();
    for f in files(&t.0.join("out")) {
        seen.extend(std::fs::read(t.0.join("out").join(f)).unwrap());
    }
    assert!(!String::from_utf8_lossy(&seen).contains(secret));
}

#[test]
fn a_nightly_build_is_signed_with_the_nightly_key_and_no_approval() {
    let t = Temp::new("nightly");
    let o = t.sign("nightly", "nightly", "nightly", false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    same_tree(&t.0.join("out"), &fixtures().join("expected-nightly"));
}

#[test]
fn any_change_after_the_approval_stops_the_signing() {
    // AC-2: a byte, a new file, a missing file, the verdict.
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("byte", |p| std::fs::write(p.join("fid-1.4.0-ubuntu.deb"), "unsigned ubuntu.deB\n").unwrap()),
        ("new", |p| std::fs::write(p.join("more.zip"), "x").unwrap()),
        ("gone", |p| std::fs::remove_file(p.join("fid-1.4.0-ubuntu.deb.spdx.json")).unwrap()),
        ("gates", |p| std::fs::write(p.join("release-gates.json"), "{}").unwrap()),
    ];
    for (name, change) in changes {
        let t = Temp::new(name);
        change(&t.0.join("ok/presign"));
        t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-DIGEST-MISMATCH");
        // The key is not needed to find that out.
        t.refused(&t.sign("ok", "", "release", true), 1, "SIGN-DIGEST-MISMATCH");
    }
}

#[test]
fn nothing_is_signed_without_a_complete_approval() {
    // AC-3
    let t = Temp::new("approval");
    t.refused(&t.sign("ok", "release", "release", false), 1, "SIGN-NO-APPROVAL");
    std::fs::remove_file(t.0.join("approval.json")).unwrap();
    t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-NO-APPROVAL");
    for (from, to) in [
        ("\"a-person\"", "\"\""),
        ("\"a-person\"", "\"helper[bot]\""),
        ("\"2026-12-01T09:00:00Z\"", "\"yesterday\""),
        ("\"run_id\"", "\"run\""),
        ("\"v1.4.0\"", "\"1.4\""),
    ] {
        std::fs::copy(fixtures().join("approval.json"), t.0.join("approval.json")).unwrap();
        t.edit("approval.json", from, to);
        t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-NO-APPROVAL");
    }
}

/// Approves what is in `ok/presign` now.
fn approve_again(t: &Temp, tag: &str) {
    let old = fid_xtask::rel::sign::presign_digest(&fixtures().join("ok/presign")).unwrap();
    let new = fid_xtask::rel::sign::presign_digest(&t.0.join("ok/presign")).unwrap();
    t.edit("approval.json", &old, &new);
    t.edit("approval.json", "v1.4.0", tag);
}

#[test]
fn a_blocked_release_or_one_of_another_tag_is_not_signed() {
    let t = Temp::new("block");
    t.edit("ok/presign/release-gates.json", "\"pass\"", "\"block\"");
    approve_again(&t, "v1.4.0");
    t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-GATES");
    let t = Temp::new("tag");
    approve_again(&t, "v1.5.0");
    t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-GATES");
    t.edit("ok/presign/release-gates.json", "v1.4.0", "v1.5.0");
    std::fs::copy(fixtures().join("approval.json"), t.0.join("approval.json")).unwrap();
    approve_again(&t, "v1.5.0");
    t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-RELEASE-MISMATCH");
}

#[test]
fn a_key_signs_only_payloads_of_its_class() {
    // AC-4: release payloads with the nightly key, all of them and one feed among nightly ones.
    let t = Temp::new("class");
    t.refused(&t.sign("ok", "nightly", "nightly", false), 1, "SIGN-KEY-CLASS");
    t.refused(&t.sign("ok", "nightly", "nightly", true), 1, "SIGN-KEY-CLASS");
    let feeds = |set: &str, name: &str| t.0.join(set).join("statements/feeds").join(name);
    std::fs::copy(feeds("ok", "stable.json"), feeds("nightly", "stable.json")).unwrap();
    t.refused(&t.sign("nightly", "nightly", "nightly", false), 1, "SIGN-KEY-CLASS feeds/stable.json");
    std::fs::copy(feeds("nightly", "nightly.json"), feeds("ok", "nightly.json")).unwrap();
    t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-KEY-CLASS feeds/nightly.json");
    // A feed under the name of another channel.
    std::fs::copy(feeds("ok", "stable.json"), feeds("nightly", "nightly.json")).unwrap();
    std::fs::remove_file(feeds("nightly", "stable.json")).unwrap();
    t.refused(&t.sign("nightly", "nightly", "nightly", false), 2, "SIGN-INPUT feeds/nightly.json");
}

#[test]
fn statements_that_disagree_are_not_signed() {
    for (file, from, to) in [
        ("sums-statement.json", "\"release\":\"1.4.0\"", "\"release\":\"1.4.1\""),
        ("evidence-statement.json", "\"release\":\"1.4.0\"", "\"release\":\"1.4.1\""),
        ("release-manifest.json", "\"version\":\"1.4.0\"", "\"version\":\"1.4.1\""),
        ("release-manifest.json", "\"channel\":\"stable\"", "\"channel\":\"beta\""),
        ("SHA256SUMS", ".msi\n", ".msi \n"),
    ] {
        let t = Temp::new("disagree");
        t.edit(&format!("ok/statements/{file}"), from, to);
        t.refused(&t.sign("ok", "release", "release", true), 1, "SIGN-RELEASE-MISMATCH");
    }
    for file in ["evidence-statement.json", "SHA256SUMS", "feeds/stable.json"] {
        let t = Temp::new("missing");
        std::fs::remove_file(t.0.join("ok/statements").join(file)).unwrap();
        let _ = std::fs::remove_file(t.0.join("ok/statements/feeds/lts.json"));
        t.refused(&t.sign("ok", "release", "release", true), 2, "SIGN-INPUT");
    }
}

#[test]
fn a_key_that_is_not_there_or_not_one_is_named_but_never_shown() {
    let t = Temp::new("key");
    t.refused(&t.sign("ok", "", "release", true), 1, "SIGN-KEY-UNAVAILABLE TEST_KEY: the variable is not set");
    let mut c = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
    c.args(["rel", "sign", "--approval", "approval.json", "--inputs", "ok", "--out", "out"]).current_dir(&t.0);
    for bad in ["hunter2", "-----BEGIN PRIVATE KEY-----\nhunter2\n-----END PRIVATE KEY-----\n"] {
        c.env("TEST_KEY", bad);
        let o = Command::new(c.get_program())
            .args(c.get_args())
            .args(["--key-env", "TEST_KEY"])
            .env("TEST_KEY", bad)
            .current_dir(&t.0)
            .output()
            .unwrap();
        t.refused(&o, 1, "SIGN-KEY-UNAVAILABLE");
        assert!(!String::from_utf8_lossy(&o.stderr).contains("hunter2"));
    }
    let o = c.args(["--pkcs11", "pkcs11:token=x"]).output().unwrap();
    t.refused(&o, 1, "SIGN-KEY-UNAVAILABLE");
}

#[test]
fn an_output_folder_with_files_is_refused() {
    let t = Temp::new("full");
    std::fs::create_dir(t.0.join("out")).unwrap();
    std::fs::write(t.0.join("out/old"), "x").unwrap();
    let o = t.sign("ok", "release", "release", true);
    assert_eq!(o.status.code(), Some(2));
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
    let expected = std::fs::read(fixtures().join("approval.json")).unwrap();
    let digest = fid_xtask::rel::sign::presign_digest(&fixtures().join("ok/presign")).unwrap();
    let what = Approved { tag: "v1.4.0", presign_digest: &digest, run_id: "4711", at: "2026-12-01T09:00:00Z" };
    let row = |state: &str, environment: &str, login: &str, kind: &str| {
        format!(
            r#"{{"state":"{state}","comment":"","environments":[{{"name":"{environment}"}}],"user":{{"login":"{login}","type":"{kind}"}}}}"#
        )
    };
    let good = row("approved", "release-signing", "a-person", "User");
    let other = row("rejected", "docs", "b-person", "User");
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
        Approved { at: "now", ..what },
    ] {
        assert!(approval_record(list.as_bytes(), wrong).is_err(), "{wrong:?}");
    }
}
