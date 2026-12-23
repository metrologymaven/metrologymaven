//! Acceptance criteria of spec node ECO.REL.SIGN.CUSTODY. Expected envelopes and signatures come from
//! `fixtures/rel/sign/make_fixtures.py`, which shares no code with the tool.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_sign_core::PublicKey;
use fid_xtask::rel::custody::{approval_record, check_approvers, check_workflow, check_workflows, Approved};
use fid_xtask::rel::keys::{check, KeyRow, KeysError, TEST_KEYS};
use fid_xtask::rel::sign::{self, presign_digest, sign, Key, KeyClass, Published, Request, SignFail, Source, SOURCES};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rel/sign")
}

struct Temp(PathBuf);

impl Temp {
    /// A copy of the fixtures to change.
    fn new(name: &str) -> Temp {
        // The number keeps two tests that chose the same name apart; they run at the same time.
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fid-rel-sign-{name}-{}-{n}", std::process::id()));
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
        // The previous feed of the LTS fixture has the signature of the release key.
        let rows = [row(key, listed), row("release", "release")];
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

fn row(key: &str, class: &str) -> (KeyRow, PublicKey) {
    let public = fid_sign_core::Signer::public_key(&Key::from_pem(&pem(key)).unwrap());
    let text = |s: &str| s.to_string();
    let row = KeyRow {
        file: text("k.pem"),
        class: text(class),
        fingerprint: public.fingerprint().to_string(),
        valid_from: text("2026-01-01"),
        valid_until: text("2099-01-01"),
        status: text("active"),
    };
    (row, public)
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

const TAR: &str = "metrologymaven-fid-1.4.0-ubuntu-x86_64.tar.gz";
const DEB: &str = "metrologymaven-fid-1.4.0-ubuntu-x86_64.deb";
const RPM: &str = "metrologymaven-fid-1.4.0-ubuntu-x86_64.rpm";
const MSI: &str = "metrologymaven-fid-1.4.0-windows-x86_64.msi";

fn parsed(bytes: &[u8]) -> CValue {
    fid_canon::parse(bytes).unwrap()
}

/// Every value of a document with its path, such as `artefacts.0.name`.
fn leaves(v: &CValue, at: &str, out: &mut Vec<(String, CValue)>) {
    let below = |key: &str| if at.is_empty() { key.to_string() } else { format!("{at}.{key}") };
    match v {
        CValue::Obj(o) if !o.is_empty() => o.iter().for_each(|(k, v)| leaves(v, &below(k), out)),
        CValue::Arr(a) if !a.is_empty() => {
            a.iter().enumerate().for_each(|(i, v)| leaves(v, &below(&i.to_string()), out))
        }
        leaf => out.push((at.to_string(), leaf.clone())),
    }
}

fn changed_leaf(v: &mut CValue, path: &str) {
    if path.is_empty() {
        *v = match v {
            CValue::Str(s) => CValue::Str(format!("{s}x")),
            CValue::Num(n) => CValue::Num(*n + 1.0),
            CValue::Bool(b) => CValue::Bool(!*b),
            _ => CValue::Str("x".into()),
        };
        return;
    }
    let (key, rest) = path.split_once('.').unwrap_or((path, ""));
    match v {
        CValue::Obj(o) => changed_leaf(o.get_mut(key).unwrap(), rest),
        CValue::Arr(a) => changed_leaf(&mut a[key.parse::<usize>().unwrap()], rest),
        _ => panic!("{path}"),
    }
}

fn fits(pattern: &str, path: &str) -> bool {
    if pattern == "**" {
        return true;
    }
    let (p, q): (Vec<&str>, Vec<&str>) = (pattern.split('.').collect(), path.split('.').collect());
    p.len() == q.len() && p.iter().zip(&q).all(|(p, q)| *p == "*" || p == q)
}

/// Every field of everything that is signed has a source, and has its value from there.
#[test]
fn every_signed_field_is_approved_or_measured() {
    let t = Temp::new("fields");
    let mut seen = 0;
    for (set, channel) in [("ok", "stable"), ("lts", "lts")] {
        let dir = t.0.join(set);
        let hash = |file: &Path| {
            let bytes = std::fs::read(file).unwrap();
            (fid_canon::digest_bytes(&bytes).to_string().replace("sha256:", ""), bytes.len())
        };
        // What a file is now, and what it was when it was approved.
        let now = |name: &str| {
            let signed = dir.join("signed").join(name);
            hash(&if signed.exists() { signed } else { dir.join("presign").join(name) })
        };
        let approval = parsed(&std::fs::read(t.0.join(format!("{set}-approval.json"))).unwrap());
        let CValue::Obj(approval) = approval else { panic!() };
        for (name, bytes) in t.release(set).unwrap() {
            if name.ends_with(".dsse.json") {
                // An envelope has the statement of the same name, which is checked below.
                let envelope = fid_sign_core::Envelope::from_json(&bytes).unwrap();
                let plain = t.release(set).unwrap().into_iter().find(|(n, _)| *n == name.replace(".dsse", "")).unwrap();
                assert!(envelope.payload == plain.1, "{name}");
                continue;
            }
            if name.starts_with("SHA256SUMS") {
                continue;
            }
            let document = parsed(&bytes);
            let mut fields = Vec::new();
            leaves(&document, "", &mut fields);
            let draft = dir.join("presign").join(if name.starts_with("feeds/") { "feed.json" } else { &name });
            let mut drafts = Vec::new();
            if draft.exists() {
                leaves(&parsed(&std::fs::read(&draft).unwrap()), "", &mut drafts);
            }
            for (path, value) in fields {
                let source = SOURCES.iter().find(|(document, pattern, _)| {
                    let same =
                        *document == name || (*document == "feeds/*.json" && name == format!("feeds/{channel}.json"));
                    same && fits(pattern, &path)
                });
                let (_, _, source) = source.unwrap_or_else(|| panic!("{name}: {path} has no source"));
                let shown = |v: &CValue| match v {
                    CValue::Str(s) => s.clone(),
                    CValue::Num(n) => format!("{n}"),
                    other => format!("{other:?}"),
                };
                let sibling = |key: &str| {
                    let at = path.rsplit_once('.').map_or(String::new(), |(at, _)| format!("{at}.{key}"));
                    let mut all = Vec::new();
                    leaves(&document, "", &mut all);
                    all.into_iter().find(|(p, _)| *p == at).map(|(_, v)| shown(&v))
                };
                let last = path.rsplit('.').next().unwrap();
                let measured = |file: &str| {
                    let (sha256, size) = now(file);
                    match last {
                        "sha256" => assert_eq!(shown(&value), sha256, "{name}: {path}"),
                        "size" => assert_eq!(shown(&value), size.to_string(), "{name}: {path}"),
                        _ => panic!("{name}: {path} is not a digest or a size"),
                    }
                };
                match source {
                    Source::File => measured(&sibling("name").unwrap()),
                    // `sums-statement.json` has no draft; its names and version are those of the manifest.
                    Source::Draft if drafts.is_empty() => {
                        let manifest = std::fs::read_to_string(dir.join("presign/release-manifest.json")).unwrap();
                        assert!(
                            manifest.contains(&format!("\"{}\"", shown(&value))) || shown(&value) == "Arr([])",
                            "{path}"
                        );
                    }
                    Source::Draft => {
                        let approved = drafts.iter().find(|(p, _)| *p == path).map(|(_, v)| v);
                        if approved != Some(&value) {
                            // Not the approved value: then it is that of a file that was signed.
                            let file = sibling("name").or_else(|| sibling("path")).unwrap();
                            measured(file.rsplit('/').next().unwrap());
                        }
                    }
                    Source::Approval => match approval.get(&path) {
                        Some(approved) => assert_eq!(approved, &value, "{path}"),
                        None if path == "keyid" => assert_eq!(shown(&value), TEST_KEYS[0]),
                        None if path == "changed_by_signing" => assert_eq!(value, CValue::Arr(vec![])),
                        None => {
                            let file = sibling("name").unwrap();
                            let want = match last {
                                "name" => file,
                                "approved_sha256" => hash(&dir.join("presign").join(file)).0,
                                "sha256" => hash(&dir.join("signed").join(file)).0,
                                _ => panic!("{path}"),
                            };
                            assert_eq!(shown(&value), want, "{path}");
                        }
                    },
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 200, "{seen}");
}

/// AC-2: a change of any field of any draft, or of any file, after the approval.
#[test]
fn any_change_after_the_approval_stops_the_signing() {
    let t = Temp::new("after");
    let presign = t.0.join("ok/presign");
    for file in files(&presign) {
        let path = presign.join(&file);
        let old = std::fs::read(&path).unwrap();
        let mut fields = vec![(String::new(), CValue::Null)];
        if file.extension().is_some_and(|e| e == "json") {
            fields.clear();
            leaves(&parsed(&old), "", &mut fields);
        }
        for (field, _) in fields {
            let new = if field.is_empty() {
                b"x".to_vec()
            } else {
                let mut document = parsed(&old);
                changed_leaf(&mut document, &field);
                fid_canon::to_canonical_bytes(&document).unwrap()
            };
            std::fs::write(&path, new).unwrap();
            starts(code(t.release("ok")), "SIGN-DIGEST-MISMATCH");
        }
        std::fs::remove_file(&path).unwrap();
        starts(code(t.release("ok")), "SIGN-DIGEST-MISMATCH");
        std::fs::write(&path, old).unwrap();
    }
    std::fs::write(presign.join("more.zip"), "x").unwrap();
    starts(code(t.release("ok")), "SIGN-DIGEST-MISMATCH");
    // The key is not needed to find that out.
    t.refused(&t.cli(&["--key-env", "TEST_KEY"], None), 1, "SIGN-DIGEST-MISMATCH");
}

#[test]
fn finished_statements_are_not_read() {
    // Whatever a job before the signing wrote: it cannot get into the result.
    let t = Temp::new("statements");
    let dir = t.0.join("ok/statements");
    std::fs::create_dir_all(dir.join("feeds")).unwrap();
    for name in ["release-manifest.json", "SHA256SUMS", "feeds/stable.json"] {
        std::fs::write(dir.join(name), "{\"evil\":1}").unwrap();
    }
    same_as_reference(&t.release("ok").unwrap(), "ok");
}

#[test]
fn only_files_that_a_system_signs_may_differ() {
    // A .tar.gz and a .deb are never signed by a system.
    for file in [TAR, DEB, "more.msi"] {
        let t = Temp::new("other");
        std::fs::write(t.0.join("ok/signed").join(file), "other").unwrap();
        starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH");
    }
    // The approved draft says what is for Windows. Another draft is another approval; and even with one,
    // the tools of the system have to have found a signature.
    let t = Temp::new("os");
    t.edit("ok/presign/release-manifest.json", "\"os\":\"ubuntu\"", "\"os\":\"windows\"");
    std::fs::write(t.0.join("ok/signed").join(TAR), "other").unwrap();
    starts(code(t.release("ok")), "SIGN-DIGEST-MISMATCH");
    t.edit("ok/presign/feed.json", "\"os\":\"ubuntu\"", "\"os\":\"windows\"");
    approve_again(&t, "ok");
    starts(code(t.release("ok")), "SIGN-OS-SIGNATURE");
}

#[test]
fn a_file_of_a_system_needs_a_verified_signature() {
    let t = Temp::new("unsigned");
    for file in [MSI.to_string(), RPM.to_string(), format!("{MSI}.spdx.json")] {
        let path = t.0.join("ok/signed").join(&file);
        let old = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        starts(code(t.release("ok")), &format!("SIGN-OS-SIGNATURE {file} is not in signed/"));
        // Not the file that was checked.
        if !file.ends_with(".json") {
            std::fs::write(&path, "other").unwrap();
            starts(code(t.release("ok")), "SIGN-OS-SIGNATURE");
        }
        std::fs::write(&path, old).unwrap();
    }
    for (from, to) in [
        ("\"verified\"", "\"present\""),
        ("\"production\"", "\"test\""),
        ("\"pass\"", "\"block\""),
        ("\"stable\"", "\"beta\""),
        (RPM, "another.rpm"),
    ] {
        let t = Temp::new("readiness");
        t.edit("ok/os-readiness.json", from, to);
        starts(code(t.release("ok")), "SIGN-OS-SIGNATURE");
    }
    std::fs::remove_file(t.0.join("ok/os-readiness.json")).unwrap();
    starts(code(t.release("ok")), "SIGN-OS-SIGNATURE");
}

/// A good signature of the system on something that was not approved.
#[test]
fn a_signed_file_is_the_approved_one_but_for_its_signature() {
    let sha = |b: &[u8]| fid_canon::digest_bytes(b).to_string().replace("sha256:", "");
    for file in [RPM, MSI] {
        let t = Temp::new("content");
        let path = t.0.join("ok/signed").join(file);
        let old = std::fs::read(&path).unwrap();
        let mut new = old.clone();
        *new.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &new).unwrap();
        // The system vouches for it, and the SBOM has its digest.
        t.edit("ok/os-readiness.json", &sha(&old), &sha(&new));
        t.edit(&format!("ok/signed/{file}.spdx.json"), &sha(&old), &sha(&new));
        starts(code(t.release("ok")), &format!("SIGN-RELEASE-MISMATCH signed/{file}: "));
    }
}

#[test]
fn an_sbom_may_change_in_the_digests_of_signed_files_only() {
    let file = format!("ok/signed/{RPM}.spdx.json");
    let one = "1".repeat(64);
    let two = "2".repeat(64);
    for (from, to) in [("a-crate", "b-crate"), (one.as_str(), two.as_str()), ("SPDX-2.3", "SPDX-2.2")] {
        let t = Temp::new("sbom");
        t.edit(&file, from, to);
        starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH");
    }
}

#[test]
fn a_person_can_read_the_record_before_anything_is_signed() {
    let t = Temp::new("check");
    let rows = [row("release", "release")];
    let checked = sign::check(&Request {
        approval: Some(&t.0.join("ok-approval.json")),
        run_id: Some("4711"),
        inputs: &t.0.join("ok"),
        class: KeyClass::Release,
        key: &|| panic!("the key was read"),
        published: Published { rows: &rows, allow_test_keys: true },
    })
    .unwrap();
    let signed = t.release("ok").unwrap();
    for (name, bytes) in &checked {
        let same = signed.iter().find(|(n, _)| n == name).unwrap();
        if name == "signing-record.json" {
            let key = format!("\"keyid\":\"{}\",", TEST_KEYS[0]);
            assert_eq!(String::from_utf8_lossy(&same.1).replace(&key, ""), String::from_utf8_lossy(bytes));
        } else {
            assert!(same.1 == *bytes, "{name}");
        }
    }
    assert_eq!(checked.len(), 6);
    // On the command line, without a key.
    std::fs::create_dir_all(t.0.join("keys")).unwrap();
    std::fs::write(t.0.join("KEYS.md"), format!("{TABLE}\n")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args([
            "rel",
            "sign-check",
            "--inputs",
            "ok",
            "--approval",
            "ok-approval.json",
            "--run-id",
            "4711",
            "--out",
            "out",
        ])
        .current_dir(&t.0)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(files(&t.0.join("out")).len(), 6);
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
        ("\"a-person\"", "\"c-person\"", "SIGN-SELF-APPROVAL"),
        ("[\"b-person\",\"c-person\"]", "[]", "SIGN-NO-APPROVAL"),
        ("[\"b-person\",\"c-person\"]", "\"b-person\"", "SIGN-NO-APPROVAL"),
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

/// Drafts that a person approved although they do not fit together.
#[test]
fn drafts_that_disagree_are_not_signed() {
    let manifest = "release-manifest.json";
    for (file, from, to, want) in [
        ("evidence-statement.json", "\"release\":\"1.4.0\"", "\"release\":\"1.4.1\"", "SIGN-RELEASE-MISMATCH"),
        ("evidence-statement.json", "\"channel\":\"stable\"", "\"channel\":\"lts\"", "SIGN-RELEASE-MISMATCH"),
        ("evidence-statement.json", "\"commit\":\"c", "\"commit\":\"d", "SIGN-RELEASE-MISMATCH"),
        (manifest, "\"version\":\"1.4.0\"", "\"version\":\"1.4.1\"", "SIGN-RELEASE-MISMATCH"),
        (manifest, "\"channel\":\"stable\"", "\"channel\":\"beta\"", "SIGN-RELEASE-MISMATCH"),
        (manifest, "\"MM-2026-0001\"", "\"MM-2026-0009\"", "SIGN-RELEASE-MISMATCH"),
        (manifest, "\"signing_key\":\"release\"", "\"signing_key\":\"nightly\"", "SIGN-KEY-CLASS"),
        ("feed.json", "\"version\":\"1.4.0\"", "\"version\":\"1.3.0\"", "SIGN-RELEASE-MISMATCH"),
        ("feed.json", "https://releases.example/", "https://evil.example/", "SIGN-RELEASE-MISMATCH"),
        ("feed.json", "https://metrologymaven.example/download", "https://evil.example/", "SIGN-RELEASE-MISMATCH"),
        ("feed.json", "\"signing_key\":\"release\"", "\"signing_key\":\"nightly\"", "SIGN-KEY-CLASS"),
        ("feed.json", "\"channel\":\"stable\"", "\"channel\":\"lts\"", "SIGN-RELEASE-MISMATCH"),
        (DEB, "content", "context", "SIGN-RELEASE-MISMATCH"),
    ] {
        let t = Temp::new("disagree");
        t.edit(&format!("ok/presign/{file}"), from, to);
        approve_again(&t, "ok");
        starts(code(t.release("ok")), want);
    }
    // A file that is only on one side.
    let t = Temp::new("more");
    std::fs::write(t.0.join("ok/presign/more.deb"), "x").unwrap();
    approve_again(&t, "ok");
    starts(code(t.release("ok")), "SIGN-RELEASE-MISMATCH more.deb was approved and is not in the release");
    for file in [DEB, "feed.json", "evidence-statement.json", "release-manifest.json"] {
        let t = Temp::new("less");
        std::fs::remove_file(t.0.join("ok/presign").join(file)).unwrap();
        approve_again(&t, "ok");
        starts(code(t.release("ok")), if file == DEB { "SIGN-RELEASE-MISMATCH" } else { "SIGN-INPUT" });
    }
}

#[test]
fn the_other_lines_of_an_lts_feed_come_from_a_signed_feed() {
    let refused = |t: &Temp| {
        approve_again(t, "lts");
        starts(code(t.release("lts")), "SIGN-RELEASE-MISMATCH");
    };
    let t = Temp::new("line");
    t.edit("lts/presign/feed.json", "1.0.9", "1.0.8");
    refused(&t);
    let previous = "lts/presign/previous-feed.dsse.json";
    let t = Temp::new("previous");
    std::fs::remove_file(t.0.join(previous)).unwrap();
    refused(&t);
    // An older feed than the one before this release: its number has to go up.
    let t = Temp::new("sequence");
    t.edit("lts/presign/feed.json", "\"sequence\":5", "\"sequence\":4");
    refused(&t);
    // A line that is gone is not hidden from the reader of the record.
    let t = Temp::new("dropped");
    let feed = std::fs::read_to_string(t.0.join("lts/presign/feed.json")).unwrap();
    let CValue::Obj(mut o) = parsed(feed.as_bytes()) else { panic!() };
    let Some(CValue::Arr(lines)) = o.get_mut("lines") else { panic!() };
    lines.remove(0);
    let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(o)).unwrap();
    std::fs::write(t.0.join("lts/presign/feed.json"), bytes).unwrap();
    approve_again(&t, "lts");
    let signed = t.release("lts").unwrap();
    let record = signed.iter().find(|(n, _)| n == "signing-record.json").unwrap();
    assert!(String::from_utf8_lossy(&record.1).contains("\"dropped_lines\":[\"1.0\"]"));
    // Not signed, signed by the nightly key, or another signed statement.
    let t = Temp::new("unsigned-feed");
    t.edit(previous, "\"sig\":\"", "\"sig\":\"AAAA");
    refused(&t);
    for other in ["expected-nightly/feeds/nightly.dsse.json", "expected-lts/release-manifest.dsse.json"] {
        let t = Temp::new("other-feed");
        std::fs::copy(fixtures().join(other), t.0.join(previous)).unwrap();
        refused(&t);
    }
}

#[test]
fn a_key_signs_only_payloads_of_its_class() {
    let t = Temp::new("class");
    use KeyClass::{Nightly, Release};
    // AC-4: what the caller says does not fit the release.
    starts(code(t.sign_as("ok", Nightly, "nightly", "nightly")), "SIGN-KEY-CLASS");
    let nobody = t.request("ok", Nightly, "nightly", "nightly", None, None);
    starts(code(nobody), "SIGN-KEY-CLASS");
    // It fits, but the key is not what the caller says.
    starts(code(t.sign_as("nightly", Nightly, "release", "release")), "SIGN-KEY-CLASS");
    starts(code(t.sign_as("ok", Release, "nightly", "nightly")), "SIGN-KEY-CLASS");
    starts(code(t.sign_as("ok", Release, "release", "packaging")), "SIGN-KEY-CLASS");
    // A key that is retired or not listed.
    let approval = t.0.join("ok-approval.json");
    let with = |rows: &[(KeyRow, PublicKey)], allow_test_keys: bool| {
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
    let retired = (KeyRow { status: "retired".into(), ..listed.0.clone() }, listed.1.clone());
    starts(with(&[retired], true), "SIGN-KEY-UNAVAILABLE");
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
    let sums = fixtures().join("expected-ok/SHA256SUMS");
    let o = match run(&sums, "fid-release") {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("skipped: no ssh-keygen here");
            return;
        }
        o => o.unwrap(),
    };
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!run(&sums, "file").unwrap().status.success());
    assert!(!run(&fixtures().join("expected-nightly/SHA256SUMS"), "fid-release").unwrap().status.success());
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
    let what =
        Approved { git_ref: "refs/tags/v1.4.0", tag: "v1.4.0", presign_digest: &digest, at: "2026-12-01T09:00:00Z" };
    let run = |by: &str, again: &str| {
        format!(
            r#"{{"id":4711,"head_branch":"v1.4.0","actor":{{"login":"{by}"}},"triggering_actor":{{"login":"{again}"}}}}"#
        )
    };
    let started = run("b-person", "c-person");
    let started = started.as_bytes();
    let row = |state: &str, environment: &str, login: &str, kind: &str| {
        format!(
            r#"{{"state":"{state}","comment":"I approve {digest}","environments":[{{"name":"{environment}"}}],"user":{{"login":"{login}","type":"{kind}"}}}}"#
        )
    };
    let good = row("approved", "release-signing", "a-person", "User");
    let other = row("rejected", "docs", "d-person", "User");
    assert_eq!(approval_record(format!("[{other},{good}]").as_bytes(), started, what).unwrap(), expected);
    for bad in [
        "[]".to_string(),
        format!("[{other}]"),
        format!("[{good},{}]", row("rejected", "release-signing", "b-person", "User")),
        format!("[{}]", row("approved", "release-signing", "helper[bot]", "Bot")),
        "[{}]".to_string(),
    ] {
        assert!(approval_record(bad.as_bytes(), started, what).is_err(), "{bad}");
    }
    let list = format!("[{good}]");
    // What the person wrote names the digest, and the run is of that tag: another digest or tag in the call
    // does not become approved by it.
    let other_digest = format!("sha256:{}", "0".repeat(64));
    for (from, to) in [(digest.as_str(), ""), (digest.as_str(), other_digest.as_str()), ("sha256:", "sha256:0")] {
        let bad = list.replace(from, to);
        assert!(approval_record(bad.as_bytes(), started, what).is_err(), "{bad}");
    }
    let of_branch = run("b-person", "c-person").replace("v1.4.0", "main");
    assert!(approval_record(list.as_bytes(), of_branch.as_bytes(), what).is_err());
    for wrong in [
        Approved { presign_digest: &other_digest, ..what },
        Approved { git_ref: "refs/tags/v1.4.1", tag: "v1.4.1", ..what },
        Approved { git_ref: "refs/heads/v1.4.0", ..what },
        Approved { git_ref: "v1.4.0", ..what },
        Approved { git_ref: "refs/tags/1.4.0", tag: "1.4.0", ..what },
        Approved { presign_digest: "sha256:00", ..what },
        Approved { at: "now", ..what },
    ] {
        assert!(approval_record(list.as_bytes(), started, wrong).is_err(), "{wrong:?}");
    }
    for bad in [
        run("A-Person", "c-person"),
        run("b-person", "a-person"),
        run("", "c-person"),
        r#"{"id":4711,"head_branch":"v1.4.0","actor":{"login":"b-person"}}"#.to_string(),
        r#"{"head_branch":"v1.4.0","actor":{"login":"b-person"},"triggering_actor":{"login":"b-person"}}"#.to_string(),
    ] {
        assert!(approval_record(list.as_bytes(), bad.as_bytes(), what).is_err(), "{bad}");
    }
}
