//! `CORE.STO.SET` and `CORE.STO.PRIV` with the real `fid` program: every call is a process of its
//! own, with a home and a machine settings file of its own.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::{journal_headers, text_at};
use computer::{mode, Computer};
use fid_canon::CValue;
use fid_surface::ErrorCode;
use std::path::PathBuf;

const KEEP: &str = "journal.activity_log_keep";
const CREATE: [&str; 6] = ["project", "create-project", "--target", "root:work/p", "--label", "P"];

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
    assert!(
        code == ErrorCode::PolicyRefused && message.contains("admin_setting") && message.contains("by hand"),
        "{message}"
    );
    let admin = ["settings", "set-admin-value", "--key", "bus.fs_roots", "--scope", "machine", "--value", "[]"];
    for args in [&admin[..], &[&admin[..], &["--confirm-human"]].concat()] {
        let (code, message) = pc.refused(None, args);
        assert!(code == ErrorCode::PolicyRefused && message.contains("by hand"), "{message}");
        assert!(message.contains("/etc/fiducial/settings.json: the line \"bus.fs_roots\": <value>"), "{message}");
    }
    assert!(pc.shown(&["settings", "set-admin-value", "--help"]).contains("no command changes the machine settings"));
    // A setting of each user has no default of the computer, so only a lock has an effect.
    let only_user = pc.refused(None, &["settings", "set-admin-value", "--key", "report.grid_pitch"]).1;
    assert!(only_user.contains("goes into \"locked\"") && !only_user.contains("\"values\""), "{only_user}");
    let typo = pc.refused(None, &["settings", "set-admin-value", "--key", "report.grid_pich"]).1;
    assert_eq!(typo, "there is no setting report.grid_pich; see fid settings list-values");
    let none = pc.refused(None, &["settings", "set-admin-value", "--key", "Foo Bar"]).1;
    assert_eq!(none, "there is no setting Foo Bar; see fid settings list-values");
    let short = pc.refused(None, &["settings", "set-admin-value@1", "--key=bus.fs_roots"]).1;
    assert!(short.contains("the line \"bus.fs_roots\": <value>"), "{short}");
    // A value that would stop every command is not one to write.
    for bad in ["5", r#"[{"id":"work","kind":"export","path":"work"}]"#] {
        let (code, message) = no(&["set-value", "--key", "bus.fs_roots", "--scope", "machine", "--value", bad]);
        assert!(matches!(code, ErrorCode::ValidationError | ErrorCode::PolicyRefused), "{message}");
        assert!(!message.contains("goes into") && message.contains("bus.fs_roots"), "{message}");
    }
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
    // The machine's file belongs to the administrator, who changes it by hand (D-101).
    let (code, message) = no(&["set-value", "--key", KEEP, "--scope", "machine", "--value", "4"]);
    assert!(
        code == ErrorCode::PreconditionFailed
            && message.contains("An administrator does it by hand")
            && message
                .contains(&format!("in /etc/fiducial/settings.json: the line \"{KEEP}\": 4 goes into \"values\"")),
        "{message}"
    );
    assert_eq!(journal_headers(&journal(&pc)).len(), 2);
    let settings = pc.base.join("etc/fiducial/settings.json");
    let text = std::fs::read_to_string(&settings).unwrap();
    pc.administer("settings.json", &text.replace(r#""values":{"#, &format!(r#""values":{{"{KEEP}":4,"#)));
    assert_eq!(values(&pc, &["--prefix", KEEP])[0].2, "machine");
    assert_eq!(values(&pc, &["--prefix", "bus.fs_roots"])[0].2, "machine", "the approved folders are still there");
}

/// CORE.STO.PRIV AC-2 and AC-4: consent is off, and neither a script nor a flag turns it on.
#[test]
fn consent_is_off_and_takes_a_person() {
    let pc = Computer::administered("consent");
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
    let pc = Computer::administered("settings-race");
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

/// A machine file with these members of `values` and of `locked`.
fn rules(values: &str, locked: &str) -> String {
    format!(r#"{{"format":"fid-settings/2","values":{{{values}}},"locked":{{{locked}}}}}"#)
}

/// The approved folder `id`, as a member of one of the tables.
fn folder(pc: &Computer, id: &str, folder: &str) -> String {
    format!(r#""bus.fs_roots":[{{"id":"{id}","kind":"export","path":"{}"}}]"#, pc.base.join(folder).display())
}

/// PLAT.DEPLOY.MCONF, D-112: what an administrator locks counts for everybody, also before the first
/// project, and cannot be changed.
#[test]
fn an_administrator_locks_settings() {
    let pc = Computer::administered("locked");
    pc.done(None, &["settings", "set-value", "--key", "report.grid_pitch", "--scope", "user", "--value", "50"]);
    let locked = r#""report.grid_pitch":25,"privacy.telemetry_consent":{"consent":false}"#;
    let text = rules("", &format!("{},{locked}", folder(&pc, "work", "work")));
    pc.administer("settings.json", &text);
    let row = |key: &str| {
        let CValue::Arr(rows) = pc.done(None, &["settings", "list-values"]).1 else { panic!() };
        let row = rows.into_iter().find(|r| text_at(r, &["key"]).as_deref() == Some(key)).unwrap();
        let CValue::Obj(o) = &row else { panic!() };
        (o["value"].clone(), o["source_scope"].clone(), text_at(&row, &["locked_by", "sha256"]))
    };
    let managed = CValue::Str("managed".into());
    // Rule 8: the answer names the file and its digest.
    let digest = Some(fid_types::Digest::from_bytes(fid_canon::digest_bytes(text.as_bytes()).0).to_string());
    assert_eq!(row("report.grid_pitch"), (CValue::Num(25.0), managed.clone(), digest));
    assert_eq!(row("bus.fs_roots").1, managed);
    assert_eq!(row(KEEP).2, None);
    let shown = format!("{:?}", pc.done(None, &["settings", "list-values"]).1);
    assert!(shown.contains(r#""file": Str("/etc/fiducial/settings.json")"#), "{shown}");
    // The approved folder is the locked one.
    pc.done(None, &CREATE);

    for change in [
        &["settings", "set-value", "--key", "report.grid_pitch", "--scope", "user", "--value", "75"][..],
        &["settings", "reset-value", "--key", "report.grid_pitch", "--scope", "user"],
    ] {
        let (code, message) = pc.refused(None, change);
        assert_eq!(code, ErrorCode::PreconditionFailed, "{message}");
        assert!(message.contains("locked by the administrator"), "{message}");
    }
    let privacy = pc.done(None, &["settings", "show-privacy"]).1;
    assert_eq!(text_at(&privacy, &["reason"]).as_deref(), Some("managed"));

    // As a default of the computer the user's value stands before it; without a file it is alone.
    pc.administer("settings.json", &rules(r#""report.grid_pitch":25"#, ""));
    assert_eq!(row("report.grid_pitch").0, CValue::Num(50.0));
    std::fs::remove_file(pc.base.join("etc/fiducial/settings.json")).unwrap();
    assert_eq!(row("report.grid_pitch"), (CValue::Num(50.0), CValue::Str("user".into()), None));
}

/// A command is refused because the machine file is not used, and `said` is why.
fn refuses(pc: &Computer, project: Option<&str>, command: &[&str], said: &str) {
    let (code, message) = pc.refused(project, command);
    assert_eq!(code, ErrorCode::PreconditionFailed, "{said}: {message}");
    assert!(message.contains("/etc/fiducial") || message.contains("/etc is not used"), "{message}");
    assert!(message.contains(said) && message.contains("nothing was run"), "{said}: {message}");
    assert!(!message.contains('\u{1b}'), "{message:?}");
}

/// Without a file that can be used only the commands that show what is wrong run, and `said` is why.
fn stopped(pc: &Computer, said: &str) {
    let files = || (names(&pc.base.join("home")), names(&pc.base.join("work")));
    let before = files();
    let reset = ["settings", "reset-value", "--key", KEEP, "--scope", "user"];
    for (project, command) in [
        (None, &CREATE[..]),
        (None, &["registry", "list-commands"]),
        (None, &reset),
        (Some("root:work/p"), &["project", "create-group", "--name", "g"]),
    ] {
        refuses(pc, project, command, said);
    }
    // Nobody is asked to confirm it either.
    let (_, message) = pc.refused(Some("root:work/p"), &["project", "create-group", "--name", "g", "--confirm-human"]);
    assert!(message.contains(said), "{said}: {message}");
    // The settings can be read, also when a project is named, and every row says that it may be locked.
    for project in [None, Some("root:work/p")] {
        let CValue::Arr(rows) = pc.done(project, &["settings", "list-values"]).1 else { panic!() };
        assert!(rows.len() >= 10);
        for row in &rows {
            let CValue::Obj(row) = row else { panic!() };
            let ignored = format!("{:?}", row.get("ignored"));
            assert!(ignored.contains("unreadable") && ignored.contains("is not used"), "{row:?}");
        }
        let privacy = pc.done(project, &["settings", "show-privacy"]).1;
        assert_eq!(text_at(&privacy, &["reason"]).as_deref(), Some("machine_settings_not_used"));
    }
    assert_eq!(files(), before, "nothing was made");
}

/// The names of everything in a folder and below it.
fn names(folder: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(names(&path));
        }
        out.push(path);
    }
    out.sort();
    out
}

/// REQ-PLAT.DEPLOY.MCONF-004, D-112 rules 2 to 5: a mistake in the rules is said and not passed over.
#[test]
fn a_mistake_in_the_rules_stops_the_program() {
    let pc = Computer::with_project("rules-bad");
    let settings = pc.base.join("etc/fiducial/settings.json");
    let good = std::fs::read_to_string(&settings).unwrap();
    let entries = pc.entries();
    let relative = r#""bus.fs_roots":[{"id":"work","kind":"export","path":"work"}]"#;
    for (text, said) in [
        (rules("", r#""report.grid_pich":25"#), "there is no setting report.grid_pich, which is in"),
        (rules("", r#""report.grid_pitch":"wide""#), "the value of report.grid_pitch in \"locked\" is not valid"),
        (rules("", r#""privacy.telemetry_consent":{"consent":true}"#), "telemetry off and not on"),
        (rules("", relative), "the value of bus.fs_roots in"),
        (rules(relative, ""), "the value of bus.fs_roots in"),
        (rules("", r#""stats.catalog_path":"here.sqlite""#), "the value of stats.catalog_path in"),
        (rules(r#""report.grid_pitch":25"#, r#""report.grid_pitch":25"#), "it can be in one of them only"),
        ("{\n\"format\": \"fid-settings/2\",\n}".to_string(), "it is not a settings file: line 3 is not JSON"),
        (rules("", r#""report.grid_pitch":25,"report.grid_pitch":50"#), "is there twice"),
        (rules("", &format!(r#""report.grid_pitch":{}1{}"#, "[".repeat(9999), "]".repeat(9999))), "nested too deep"),
        // Rule 3: of another version.
        (r#"{"format":"fid-settings/3","values":{}}"#.to_string(), "fid-settings/3"),
        (r#"{"format":"fid-\u001b[2Jsettings/9","values":{}}"#.to_string(), "does not know"),
        (r#"{"format":"fid-settings/1","values":{},"locked":{}}"#.to_string(), "needs \"format\": \"fid-settings/2\""),
        (r#"{"format":"fid-settings/2","loked":{}}"#.to_string(), "the member \"loked\""),
    ] {
        pc.administer("settings.json", &text);
        refuses(&pc, None, &CREATE, said);
    }
    // The last one again, with every command that may and may not run.
    stopped(&pc, "loked");
    // What is no rule is ignored and said: a name that is no setting, and a wrong value of a default.
    let approved = good.trim_end_matches('}').trim_start_matches(r#"{"format":"fid-settings/1","values":{"#);
    pc.administer("settings.json", &rules(&format!(r#"{approved},"{KEEP}":"many","bus.fs_rots":[],"Bad Key":1"#), ""));
    let said = pc.warned(&["settings", "list-values"]);
    assert!(said.contains("settings.json: there is no setting bus.fs_rots") && said.contains("1 names in"), "{said}");
    assert!(format!("{:?}", values(&pc, &["--prefix", KEEP])[0].3).contains("invalid_value"));
    assert_eq!(pc.entries(), entries);
}

/// The results catalog is where the setting says, or the policy, and nowhere else.
#[test]
fn the_catalog_is_where_the_setting_says() {
    let pc = Computer::administered("catalog-place");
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
    // Neither is a value of another type, or a file that cannot be read: nobody knows where the catalog is.
    let text = format!("\"{}\"", own.display());
    for (broken, said) in [(kept.replace(&text, "5"), "invalid_value"), ("{".to_string(), "unreadable")] {
        std::fs::write(&file, broken).unwrap();
        let (_, why) = pc.refused(None, &["stats", "query-results"]);
        assert!(why.contains("stats.catalog_path") && why.contains(said), "{why}");
        assert!(!pc.base.join("home/.local/share/fiducial").exists());
        pc.done(None, &["settings", "list-values"]);
    }
    std::fs::write(&file, kept).unwrap();
    pc.administer("settings.json", &rules("", &format!(r#""stats.catalog_path":"{}""#, shared.display())));
    pc.done(None, &["stats", "query-results"]);
    assert!(shared.is_file());
}

/// D-112 rule 6: a machine file that others can change is not used, and nobody can tell what was locked.
#[test]
fn a_machine_file_that_others_can_change_stops_the_program() {
    let pc = Computer::administered("machine-others");
    let settings = pc.base.join("etc/fiducial/settings.json");
    let text = rules("", &folder(&pc, "work", "work"));
    pc.administer("settings.json", &text);
    let others = "is not used: users who are not administrators can change it.";
    for (path, bad, good) in
        [("etc/fiducial/settings.json", 0o664, 0o644), ("etc/fiducial", 0o757, 0o755), ("etc", 0o775, 0o755)]
    {
        mode(&pc.base.join(path), bad);
        refuses(&pc, None, &CREATE, &format!("/{path} {others}"));
        mode(&pc.base.join(path), good);
    }
    mode(&settings, 0o664);
    // The report is about the computer and can be passed on; what is wrong here is said beside it.
    let (doctor, said) = pc.said(&["doctor", "--json"]);
    assert!(doctor.starts_with('{') && !doctor.contains("not used"), "{doctor}");
    let why = format!("/etc/fiducial/settings.json {others}");
    assert!(said.contains("the machine settings are refused") && said.contains(&why), "{said}");
    for quiet in [&["doctor", "--help"][..], &["doctor", "show-report", "/no/such/file"]] {
        assert!(!pc.said(quiet).1.contains("refused"), "{quiet:?}");
    }
    assert!(pc.shown(&["--help"]).contains("settings") && pc.shown(&["--version"]).contains(env!("CARGO_PKG_VERSION")));
    mode(&settings, 0o644);
    // A link, to a file that is in order and to none; a folder; too large.
    std::fs::rename(&settings, pc.base.join("etc/real.json")).unwrap();
    for target in ["../real.json", "../none.json"] {
        std::os::unix::fs::symlink(target, &settings).unwrap();
        refuses(&pc, None, &CREATE, &format!("/etc/fiducial/settings.json is not used: it is a link to {target}."));
        std::fs::remove_file(&settings).unwrap();
    }
    std::fs::create_dir(&settings).unwrap();
    mode(&settings, 0o755);
    refuses(&pc, None, &CREATE, "/etc/fiducial/settings.json is not used: it cannot be read");
    std::fs::remove_dir(&settings).unwrap();
    pc.administer("settings.json", &" ".repeat(1024 * 1024 + 1));
    refuses(&pc, None, &CREATE, "/etc/fiducial/settings.json is not used: it cannot be read");
    std::fs::remove_file(&settings).unwrap();

    // Others can change the folder, and there is no file in it: somebody could have removed one.
    let folder = pc.base.join("etc/fiducial");
    pc.done(None, &["registry", "list-commands"]);
    mode(&folder, 0o757);
    stopped(&pc, &format!("/etc/fiducial {others}"));
    mode(&folder, 0o755);
    // A folder that is a link leading nowhere, such as a share that is not there: nobody knows what it holds.
    std::fs::rename(&folder, pc.base.join("etc/kept")).unwrap();
    std::os::unix::fs::symlink("/no/such/share", &folder).unwrap();
    refuses(&pc, None, &CREATE, "/etc/fiducial is not used: it is a link to /no/such/share.");
    std::fs::remove_file(&folder).unwrap();
    // No folder at all is the normal case, but not where others can have moved it away.
    pc.done(None, &["registry", "list-commands"]);
    mode(&pc.base.join("etc"), 0o777);
    refuses(&pc, None, &["registry", "list-commands"], &format!("/etc {others}"));
    mode(&pc.base.join("etc"), 0o755);
    std::fs::rename(pc.base.join("etc/kept"), &folder).unwrap();

    // The rules file of an earlier design is not read, and not passed over either.
    pc.administer("policy.toml", "[locked]\n\"report.grid_pitch\" = 25\n");
    let old = "/etc/fiducial/policy.toml is not used: fid does not read such a file, and what is locked for everybody \
               belongs in /etc/fiducial/settings.json.";
    stopped(&pc, old);
    pc.administer("settings.json", &text);
    stopped(&pc, old);
    std::fs::remove_file(folder.join("policy.toml")).unwrap();
    assert!(!pc.said(&["doctor"]).1.contains("machine settings"));
    pc.done(None, &CREATE);
}

/// Without a folder of the user the administrator still says where the catalog is.
#[test]
fn locks_count_without_a_home() {
    let pc = Computer::administered("locked-no-home");
    let shared = pc.base.join("home/shared.sqlite");
    pc.administer("settings.json", &rules("", &format!(r#""stats.catalog_path":"{}""#, shared.display())));
    let CValue::Arr(rows) = pc.homeless(&["settings", "list-values"]) else { panic!() };
    let row = rows.iter().find(|r| text_at(r, &["key"]).as_deref() == Some("stats.catalog_path")).unwrap();
    assert_eq!(text_at(row, &["value"]), shared.to_str().map(str::to_owned));
}
