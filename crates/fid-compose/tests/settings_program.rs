//! `CORE.STO.SET` and `CORE.STO.PRIV` with the real `fid` program: every call is a process of its
//! own, with a home and a machine settings file of its own.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::{journal_headers, text_at};
use computer::Computer;
use fid_canon::CValue;
use fid_surface::ErrorCode;
use std::path::PathBuf;

const KEEP: &str = "journal.activity_log_keep";

fn journal(pc: &Computer) -> PathBuf {
    pc.base.join("home/.config/fiducial/catalog-settings")
}

/// `(value, source)` of the settings below `prefix`, by key.
fn values(pc: &Computer, args: &[&str]) -> Vec<(String, CValue, String, Option<CValue>)> {
    let rows = pc.done(None, &[&["settings", "list-values"], args].concat()).1;
    let CValue::Arr(rows) = rows else { panic!("{rows:?}") };
    let row = |r: &CValue| {
        let CValue::Obj(o) = r else { panic!() };
        let text = |k: &str| text_at(r, &[k]).unwrap();
        (text("key"), o["value"].clone(), text("source_scope"), o.get("ignored").cloned())
    };
    rows.iter().map(row).collect()
}

#[test]
fn settings_are_kept_for_the_user_and_journaled_apart() {
    let pc = Computer::with_project("settings");
    let project = pc.base.join("work/p");
    let before = journal_headers(&project).len();

    // AC-1: a fresh computer has the defaults, and reading makes nothing.
    let fresh = values(&pc, &[]);
    assert!(fresh.len() >= 12, "{fresh:?}");
    let approved = |k: &str| k == "bus.fs_roots";
    assert!(fresh.iter().all(|(k, _, source, ignored)| (source == "default") != approved(k) && ignored.is_none()));
    let mut keys: Vec<&String> = fresh.iter().map(|r| &r.0).collect();
    keys.sort();
    assert!(fresh.iter().map(|r| &r.0).eq(keys), "sorted by key");
    assert!(!journal(&pc).exists());

    // A dry run and a refusal make nothing either.
    let set = ["settings", "set-value", "--key", KEEP, "--scope", "user", "--value", "3"];
    pc.done(None, &[&set[..], &["--dry-run"]].concat());
    let no = |args: &[&str]| pc.refused(None, &[&["settings"], args].concat());
    let (code, message) = no(&["set-value", "--key", KEEP, "--scope", "user", "--value", "-1"]);
    assert!(code == ErrorCode::ValidationError && message.starts_with("validation"), "{message}");
    assert!(no(&["set-value", "--key", KEEP, "--scope", "project", "--value", "3"]).1.contains("scope_not_allowed"));
    assert!(no(&["set-value", "--key", "no.such", "--scope", "user", "--value", "3"]).1.contains("unknown_key"));
    // AC-4: the administrator's settings, as a script and as this program lets anyone.
    let (code, message) = no(&["set-value", "--key", "bus.fs_roots", "--scope", "machine", "--value", "[]"]);
    assert!(code == ErrorCode::PolicyRefused && message.contains("admin_setting"), "{message}");
    let admin = ["set-admin-value", "--key", "bus.fs_roots", "--scope", "machine", "--value", "[]"];
    assert!(matches!(no(&admin).0, ErrorCode::PolicyRefused | ErrorCode::UsageError | ErrorCode::NotFound));
    assert!(!journal(&pc).exists());

    // AC-6: one entry in the user's journal, none in the project.
    let made = pc.run(&set);
    assert_eq!(
        (text_at(&made, &["key"]).as_deref(), text_at(&made, &["scope"]).as_deref()),
        (Some(KEEP), Some("user"))
    );
    assert_eq!(journal_headers(&journal(&pc)).len(), 1);
    assert_eq!(journal_headers(&project).len(), before);
    let kept = values(&pc, &["--prefix", "journal.activity_log_keep"]);
    assert_eq!(kept, [(KEEP.to_string(), CValue::Num(3.0), "user".to_string(), None)]);

    // AC-3: a value by hand that is not valid is not used, and the answer says so.
    let file = pc.base.join("home/.config/fiducial/settings.json");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace(":3", ":\"three\"")).unwrap();
    let (_, value, source, ignored) = values(&pc, &["--prefix", KEEP]).remove(0);
    assert_eq!((value, source.as_str()), (CValue::Num(8.0), "default"));
    assert!(format!("{ignored:?}").contains("invalid_value"), "{ignored:?}");
    std::fs::write(&file, &text).unwrap();

    let reset = pc.done(None, &["settings", "reset-value", "--key", KEEP, "--scope", "user"]).1;
    assert_eq!(text_at(&reset, &["key"]).as_deref(), Some(KEEP));
    assert_eq!(values(&pc, &["--prefix", KEEP])[0].2, "default");
    assert_eq!(journal_headers(&journal(&pc)).len(), 2);
    // The machine's file belongs to the administrator; this test's one is writable.
    pc.done(None, &["settings", "set-value", "--key", KEEP, "--scope", "machine", "--value", "4"]);
    assert_eq!(values(&pc, &["--prefix", KEEP])[0].2, "machine");
    assert_eq!(values(&pc, &["--prefix", "bus."])[0].2, "machine", "the approved folders are still there");
}

/// CORE.STO.PRIV AC-2 and AC-4: consent is off, and neither a script nor a flag turns it on.
#[test]
fn consent_is_off_and_takes_a_person() {
    let pc = Computer::new("consent");
    let shown = || pc.done(None, &["settings", "show-privacy"]).1;
    let CValue::Obj(state) = shown() else { panic!() };
    assert_eq!(state["consent"], CValue::Bool(false));
    let consent = ["settings", "set-telemetry-consent", "--consent", "true"];
    assert_eq!(pc.refused(None, &consent).0, ErrorCode::PolicyRefused);
    let (_, message) = pc.refused(None, &[&consent[..], &["--confirm-human"]].concat());
    assert!(message.contains("nothing was run"), "{message}");
    assert!(!journal(&pc).exists());
    assert_eq!(shown(), CValue::Obj(state));
}

/// Two processes at once: both changes are kept.
#[test]
fn changes_at_the_same_time_are_all_kept() {
    let pc = Computer::new("settings-race");
    let set = |key: &str, value: &str| {
        pc.done(None, &["settings", "set-value", "--key", key, "--scope", "user", "--value", value]);
    };
    std::thread::scope(|s| {
        s.spawn(|| set(KEEP, "5"));
        s.spawn(|| set("viz.render.point_budget", "2000000"));
        s.spawn(|| set("report.grid_pitch", "50"));
    });
    for key in [KEEP, "viz.render.point_budget", "report.grid_pitch"] {
        assert_eq!(values(&pc, &["--prefix", key])[0].2, "user", "{key}");
    }
    assert_eq!(journal_headers(&journal(&pc)).len(), 3);
}

/// `CORE.JOB.CMD`: a `fid` process that has done its command has no jobs left, and says so.
#[test]
fn a_new_process_has_no_jobs() {
    let pc = Computer::with_project("jobs-program");
    for project in [None, Some("root:work/p")] {
        let listed = pc.done(project, &["job", "list-jobs"]).1;
        let CValue::Obj(listed) = listed else { panic!("{listed:?}") };
        assert_eq!(listed["jobs"], CValue::Arr(Vec::new()));
        assert!(matches!(&listed["note"], CValue::Str(why) if why.contains("keeps no jobs after it ends")));
        for command in ["show-status", "wait-job", "cancel-job"] {
            let (code, why) = pc.refused(project, &["job", command, "--job", "0190a3b2-0000-7000-8000-000000000001"]);
            assert!(code == ErrorCode::NotFound && why.contains("keeps no jobs"), "{command}: {code:?} {why}");
        }
    }
}

/// PLAT.DEPLOY.MCONF: what an administrator's policy file sets counts for everybody, also before the
/// first project, and cannot be changed.
#[test]
fn a_policy_file_locks_settings() {
    let pc = Computer::new("policy");
    let policy = pc.base.join("etc/fiducial/policy.toml");
    let roots = format!(
        "[bus]\nfs_roots = [{{ id = 'work', kind = 'export', path = '{}' }}]\n",
        pc.base.join("work").display()
    );
    pc.done(None, &["settings", "set-value", "--key", "report.grid_pitch", "--scope", "user", "--value", "50"]);
    std::fs::write(
        &policy,
        format!("{roots}[report]\ngrid_pitch = 25\n[privacy]\ntelemetry_consent = {{ consent = false }}\n"),
    )
    .unwrap();
    let row = |key: &str| {
        let CValue::Arr(rows) = pc.done(None, &["settings", "list-values"]).1 else { panic!() };
        let row = rows.into_iter().find(|r| text_at(r, &["key"]).as_deref() == Some(key)).unwrap();
        let CValue::Obj(o) = row else { panic!() };
        (o["value"].clone(), o["source_scope"].clone())
    };
    let managed = CValue::Str("managed".into());
    assert_eq!(row("report.grid_pitch"), (CValue::Num(25.0), managed.clone()));
    assert_eq!(row("bus.fs_roots").1, managed);
    // The approved folder is that of the policy.
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);

    for change in [
        &["settings", "set-value", "--key", "report.grid_pitch", "--scope", "user", "--value", "75"][..],
        &["settings", "reset-value", "--key", "report.grid_pitch", "--scope", "user"],
    ] {
        let (code, message) = pc.refused(None, change);
        assert_eq!(code, ErrorCode::PreconditionFailed, "{message}");
        assert!(message.contains("locked by the policy file"), "{message}");
    }
    let privacy = pc.done(None, &["settings", "show-privacy"]).1;
    assert_eq!(text_at(&privacy, &["reason"]).as_deref(), Some("managed"));

    // Without the policy the value of the user is back.
    std::fs::remove_file(&policy).unwrap();
    assert_eq!(row("report.grid_pitch"), (CValue::Num(50.0), CValue::Str("user".into())));
}

/// REQ-PLAT.DEPLOY.MCONF-004: with a policy file that cannot be used nothing runs.
#[test]
fn a_policy_file_that_cannot_be_used_stops_the_program() {
    let pc = Computer::with_project("policy-bad");
    let policy = pc.base.join("etc/fiducial/policy.toml");
    let entries = pc.entries();
    for (text, said) in [
        ("[report]\n\ngrid_pich = 25", "/etc/fiducial/policy.toml, line 3: there is no setting report.grid_pich"),
        ("[report]\ngrid_pitch = 'wide'", "line 2: report.grid_pitch: "),
        ("[privacy]\ntelemetry_consent = { consent = true }", "a policy can switch telemetry off and not on"),
        ("[report", "line 1: "),
        ("[bus]\nfs_roots = [{ id = 'work', kind = 'export', path = 'work' }]", "line 2: bus.fs_roots: "),
        ("[stats]\ncatalog_path = 'here.sqlite'", "line 2: stats.catalog_path: "),
    ] {
        std::fs::write(&policy, text).unwrap();
        for command in [&["project", "create-group", "--name", "g"][..], &["settings", "list-values"]] {
            let (code, message) = pc.no(command);
            assert_eq!(code, ErrorCode::PreconditionFailed, "{message}");
            assert!(message.contains(said) && message.contains("nothing was run"), "{message}");
        }
    }
    std::fs::remove_file(&policy).unwrap();
    assert_eq!(pc.entries(), entries);
}

/// The results catalog is where the setting says, or the policy, and nowhere else.
#[test]
fn the_catalog_is_where_the_setting_says() {
    let pc = Computer::new("catalog-place");
    let (own, shared) = (pc.base.join("home/own.sqlite"), pc.base.join("home/shared.sqlite"));
    let set = ["settings", "set-value", "--key", "stats.catalog_path", "--scope", "user", "--value"];
    pc.done(None, &[&set[..], &[&format!("\"{}\"", own.display())]].concat());
    pc.done(None, &["stats", "query-results"]);
    assert!(own.is_file() && !pc.base.join("home/.local/share/fiducial").exists());
    // A place that is none is refused, and one that got into the file otherwise is not passed over.
    assert_eq!(pc.refused(None, &[&set[..], &["\"cat.sqlite\""]].concat()).0, ErrorCode::ValidationError);
    let file = pc.base.join("home/.config/fiducial/settings.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, kept.replace(own.to_str().unwrap(), "cat.sqlite")).unwrap();
    let (_, why) = pc.refused(None, &["stats", "query-results"]);
    assert!(why.contains("stats.catalog_path must be an absolute path"), "{why}");
    std::fs::write(&file, kept).unwrap();
    let policy = format!("[stats]\ncatalog_path = '{}'\n", shared.display());
    std::fs::write(pc.base.join("etc/fiducial/policy.toml"), policy).unwrap();
    pc.done(None, &["stats", "query-results"]);
    assert!(shared.is_file());
}
