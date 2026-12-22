//! AC-1 to AC-7 of `PLAT.DEPLOY.MCONF`, with the settings of its specification.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use fid_canon::CValue;
use fid_policy::{
    effective, policy_path, ManagedPolicy, PolicyFault, PolicyWarning, SchemaError, SettingsSchema, Source,
    MAX_POLICY_BYTES,
};
use std::path::PathBuf;

struct Settings;

impl SettingsSchema for Settings {
    fn knows(&self, key: &str) -> bool {
        ["telemetry.enabled", "update.check_online", "io.import_roots", "io.export_roots", "io.scale", "io.map"]
            .contains(&key)
    }

    fn validate(&self, key: &str, value: &CValue) -> Result<CValue, SchemaError> {
        let ok = match (key, value) {
            ("telemetry.enabled" | "update.check_online", CValue::Bool(_)) => true,
            ("io.import_roots" | "io.export_roots", CValue::Arr(a)) => a.iter().all(|v| matches!(v, CValue::Str(_))),
            ("io.scale", CValue::Num(_)) | ("io.map", CValue::Obj(_)) => true,
            _ => false,
        };
        if ok {
            Ok(value.clone())
        } else {
            Err(SchemaError::BadValue("another type".to_string()))
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plat/deploy").join(name)
}

fn parse(text: &str) -> Result<ManagedPolicy, PolicyFault> {
    ManagedPolicy::parse(text.as_bytes(), &Settings)
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("fid-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ac1_and_ac7_a_policy_value_counts_and_is_shown_with_the_file() {
    let path = fixture("policy-telemetry-off.toml");
    let policy = ManagedPolicy::load(&path, &Settings, true).unwrap();
    let (yes, no) = (CValue::Bool(true), CValue::Bool(false));
    assert_eq!(effective("telemetry.enabled", &policy, Some(&yes), Some(&yes), &yes), (&no, Source::Managed));
    assert!(policy.is_locked("telemetry.enabled") && !policy.is_locked("update.check_online"));
    assert_eq!(effective("update.check_online", &policy, Some(&no), Some(&yes), &yes), (&no, Source::Project));
    assert_eq!(effective("update.check_online", &policy, None, Some(&no), &yes), (&no, Source::User));
    assert_eq!(effective("update.check_online", &policy, None, None, &yes), (&yes, Source::Default));

    // The digest was found with sha256sum.
    let digest = "2662510dd1de967cb1f9ad5100b93219528cf08cb5a9706378ebb064d0ec4be1";
    let expected =
        format!(r#"{{"file_sha256":"sha256:{digest}","locked":{{"telemetry.enabled":false}},"warnings":[]}}"#);
    let again = ManagedPolicy::load(&path, &Settings, true).unwrap();
    assert_eq!(String::from_utf8(policy.locked_keys().unwrap()).unwrap(), expected);
    assert_eq!(policy.locked_keys().unwrap(), again.locked_keys().unwrap());
}

#[test]
fn ac2_without_a_file_nothing_is_locked() {
    let dir = Folder::new("none");
    for path in [dir.0.join("policy.toml"), dir.0.join("no/such/policy.toml")] {
        let policy = ManagedPolicy::load(&path, &Settings, false).unwrap();
        assert!(policy.locked().is_empty() && policy.digest().is_none() && policy.warnings().is_empty());
        assert_eq!(policy.locked_keys().unwrap(), br#"{"locked":{},"warnings":[]}"#);
    }
}

#[test]
fn ac3_to_ac5_a_file_that_cannot_be_used_is_an_error() {
    let load = |name: &str| ManagedPolicy::load(&fixture(name), &Settings, true).unwrap_err();
    let e = load("policy-unknown-key.toml");
    assert_eq!(e.fault, PolicyFault::UnknownKey { key: "telemetry.enabeld".into(), line: 1 });
    let said = e.to_string();
    assert!(said.contains("policy-unknown-key.toml, line 1: there is no setting telemetry.enabeld"), "{said}");
    let e = load("policy-bad-type.toml");
    assert!(matches!(&e.fault, PolicyFault::BadValue { key, line: 2, .. } if key == "io.export_roots"), "{e:?}");

    let dir = Folder::new("large");
    let path = dir.0.join("policy.toml");
    std::fs::write(&path, "#".repeat(300 * 1024)).unwrap();
    assert_eq!(ManagedPolicy::load(&path, &Settings, true).unwrap_err().fault, PolicyFault::TooLarge);
    std::fs::write(&path, "#".repeat(MAX_POLICY_BYTES)).unwrap();
    assert!(ManagedPolicy::load(&path, &Settings, true).unwrap().locked().is_empty());
    // Something is there and is no file.
    let e = ManagedPolicy::load(&dir.0, &Settings, true).unwrap_err();
    assert_eq!(e.fault.code(), "io");
    #[cfg(unix)]
    {
        let link = dir.0.join("link.toml");
        std::os::unix::fs::symlink(dir.0.join("nowhere"), &link).unwrap();
        assert_eq!(ManagedPolicy::load(&link, &Settings, true).unwrap_err().fault.code(), "io");
        // Neither is a folder that is a link leading nowhere the same as none.
        assert_eq!(ManagedPolicy::load(&link.join("policy.toml"), &Settings, true).unwrap_err().fault.code(), "io");
    }
}

#[test]
fn ac6_a_file_that_the_user_can_change_applies_with_a_warning() {
    let dir = Folder::new("writable");
    let path = dir.0.join("policy.toml");
    std::fs::write(&path, "[telemetry]\nenabled = false\n").unwrap();
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    let policy = ManagedPolicy::load(&path, &Settings, false).unwrap();
    assert!(policy.is_locked("telemetry.enabled"));
    assert_eq!(policy.warnings(), [PolicyWarning::PolicyWritableByUser]);
    assert!(ManagedPolicy::load(&path, &Settings, true).unwrap().warnings().is_empty());
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
}

#[test]
fn every_form_of_a_key_is_read_and_everything_else_refused() {
    let policy = parse("io.scale = 2\nupdate = { check_online = true }\n[io.map]\na = [1, {b = 'c'}]\n").unwrap();
    let json = String::from_utf8(policy.locked_keys().unwrap()).unwrap();
    assert!(
        json.contains(r#""locked":{"io.map":{"a":[1,{"b":"c"}]},"io.scale":2,"update.check_online":true}"#),
        "{json}"
    );

    let fault = |text: &str| parse(text).unwrap_err();
    for (text, code, line) in [
        ("[telemetry]\n", "unknown_key", 1),
        ("\n[telemetry.enabled.more]\nx = 1", "bad_value", 2),
        ("'telemetry.enabled' = false", "unknown_key", 1),
        ("[[io]]\nscale = 1", "unknown_key", 1),
        ("[meta]\nowner = 'x'", "unknown_key", 1),
        ("[meta]\ndescription = 1", "bad_value", 1),
        ("meta = 1", "unknown_key", 1),
        ("[io]\n\nscale = 1979-05-27", "bad_value", 3),
        ("[io]\nscale = inf", "bad_value", 2),
        ("[io]\nscale = 9007199254740993", "bad_value", 2),
        ("[io]\nscale = 1\nscale = 2", "parse", 3),
        ("[io]\nscale = ", "parse", 2),
    ] {
        let fault = fault(text);
        let at = match &fault {
            PolicyFault::Parse { line, .. } | PolicyFault::UnknownKey { line, .. } => *line,
            PolicyFault::BadValue { line, .. } => *line,
            _ => 0,
        };
        assert_eq!((fault.code(), at), (code, line), "{text:?}: {fault:?}");
    }
    let fault = ManagedPolicy::parse(b"[io]\n\xff", &Settings).unwrap_err();
    assert_eq!((fault.code(), matches!(fault, PolicyFault::Parse { line: 2, .. })), ("parse", true));
    // Deep nesting and long dotted names end in an error and not in a full stack.
    for text in
        [format!("io.map = {}{}", "[".repeat(100_000), "]".repeat(100_000)), format!("{}a = 1", "a.".repeat(100_000))]
    {
        assert!(parse(&text).is_err());
    }
}

#[test]
fn the_place_of_the_file() {
    let none = |_: &str| None;
    assert_eq!(policy_path("linux", none).unwrap(), PathBuf::from("/etc/fiducial/policy.toml"));
    let mac = "/Library/Application Support/Fiducial/policy.toml";
    assert_eq!(policy_path("macos", none).unwrap(), PathBuf::from(mac));
    assert_eq!(policy_path("windows", none), None);
    let env = |k: &str| (k == "ProgramData").then(|| "C:/ProgramData".into());
    assert_eq!(policy_path("windows", env).unwrap(), PathBuf::from("C:/ProgramData/Fiducial/policy.toml"));
}
