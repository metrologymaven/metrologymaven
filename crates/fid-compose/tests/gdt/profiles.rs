//! A shop's own defaults: a profile from a file, the characteristics that take it, and the file that says which
//! rules a project uses.

use super::one_state::array;
use super::*;

const PUBLISH: &str = "gdt.publish_defaults_profile@1";
const REPOINT: &str = "gdt.repoint_defaults_profile@1";
const EXPORT: &str = "gdt.export_rule_status@1";
const OWN: &str = "dp:asme-y14.5-2018@1.0.0";

/// Writes a profile where flatness is by least squares, and gives its handle.
fn file(base: &Path, name: &str, version: &str, keys: &str) -> CValue {
    let profile = format!(
        r#"{{"schema":"fid.defaults-profile/1","dialect":"asme","edition":"y14.5-2018","version":"{version}",
        "keys":{{"gdt.datum.label_pattern":"[A-Z]{{1,3}}",{keys}}}}}"#
    );
    std::fs::write(base.join("in").join(name), profile).unwrap();
    s(&format!("root:in/{name}"))
}

const LEAST_SQUARES: &str = r#""dmt:asme/flatness/none@1":"least_squares""#;

/// A session with one folder to read from and one to write to.
fn open(base: &Path, person: bool) -> Track {
    for folder in ["in", "out"] {
        std::fs::create_dir_all(base.join(folder)).unwrap();
    }
    let root = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(&path.to_string_lossy()))])
    };
    let all = CValue::Arr(vec![
        root("work", "export", base),
        root("in", "import", &base.join("in")),
        root("out", "export", &base.join("out")),
    ]);
    let roots = fid_bus::policy::fs::Roots::from_value(&all).unwrap();
    let mut h = host(if person { confirming_host() } else { plain_host() }, PortKind::Cli, roots);
    if person {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// The last entry of the journal.
fn head(t: &mut Track) -> String {
    let made = send(t, "project.create_group@1", obj(&[("name", s("here"))]));
    made.journal_entry_hash.unwrap().to_string()
}

/// A call that only says what it would do.
fn tried(t: &mut Track, command: &str, params: &[(&str, CValue)]) {
    let call = t.submit_dry_run(CommandId::parse(command).unwrap(), obj(params), Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    let dry = t.take(call).unwrap().envelope;
    assert_eq!(dry.outcome, Outcome::DryRun, "{dry:?}");
}

/// The profile decides how flatness is calculated, for the characteristics that have it and for nobody else.
#[test]
fn a_profile_of_ones_own_decides_the_method() {
    let base = temp_dir("gdt-profile");
    new_project(&base);
    // A script publishes, so that nothing here needs a person.
    let mut t = open(&base, false);
    let Part { plan, run, .. } = part(&mut t);
    let own = file(&base, "own.json", "1.0.0", LEAST_SQUARES);
    refused(&mut t, PUBLISH, &[("file", own.clone())], "accept_rules");
    adopt(&mut t, &plan);

    // One corner of nine points is 18 um high. Between the closest planes that is 3/4 of it, and between
    // those along the plane of least squares 5/6.
    let bump = |u: f64, v: f64| if u + v > 3.5 { 0.018 } else { 0.0 };
    let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + bump(u, v)]));
    let char = characteristic(&mut t, &plan, "flat", FLATNESS);
    let other = characteristic(&mut t, &plan, "other", FLATNESS);
    let value = |t: &mut Track, char: &str, mm: f64| {
        let of = [("char", s(char)), ("run", s(&run)), ("points", s(&top))];
        measured(&ok(t, "check.eval_flatness@1", &of), mm, "mm");
    };
    value(&mut t, &char, 0.0135);

    let made = ok(&mut t, PUBLISH, &[("file", own.clone())]);
    assert_eq!((id(&made, "status"), id(&made, "published_by")), ("created".into(), "a script".into()));
    assert_eq!(id(&made, "interpretation"), "provisional");
    let full = id(&made, "defaults_profile");
    assert!(full.starts_with(&format!("{OWN}#sha256:")), "{full}");
    // Publishing changes no characteristic, and the same file again makes no other profile.
    value(&mut t, &char, 0.0135);
    let again = ok(&mut t, PUBLISH, &[("file", own)]);
    assert_eq!((id(&again, "status"), id(&again, "published_by")), ("existing".into(), "a script".into()));
    assert_eq!(id(&again, "defaults_profile"), full);
    // Another content under the same version, and what is no variant of a rule, are refused by name.
    let mean = file(&base, "mean.json", "1.0.0", r#""dmt:asme/circularity/none@1":"least_squares""#);
    refused(&mut t, PUBLISH, &[("file", mean)], "profile_immutable");
    let wrong = file(&base, "wrong.json", "1.1.0", r#""dmt:asme/flatness/none@1":"best""#);
    refused(&mut t, PUBLISH, &[("file", wrong)], "value_not_allowed");
    let unknown = file(&base, "unknown.json", "1.1.0", r#""dmt:asme/softness/none@1":"best""#);
    refused(&mut t, PUBLISH, &[("file", unknown)], "unknown_key");

    let to = [("chars", CValue::Arr(vec![s(&format!("{plan}/{char}"))])), ("to", s(OWN))];
    tried(&mut t, REPOINT, &to);
    value(&mut t, &char, 0.0135);
    let moved = ok(&mut t, REPOINT, &to);
    let [change] = &array(&moved, "changes")[..] else { panic!("{moved:?}") };
    assert_eq!((id(change, "char"), id(change, "new")), (char.clone(), full.clone()));
    assert!(id(change, "old").starts_with("dp:asme-y14.5-2018@0.1.0#"));
    refused(&mut t, REPOINT, &[to[0].clone(), ("to", s("dp:asme-y14.5-2018@9.9.9"))], "bad_profile_ref");
    drop(t);

    // The file is not needed any more, and a person sees who changed the rules of the characteristic.
    std::fs::remove_file(base.join("in/own.json")).unwrap();
    let mut t = open(&base, true);
    value(&mut t, &char, 0.015);
    value(&mut t, &other, 0.0135);
    let listed = ok(&mut t, "gdt.list_characteristics@1", &[("char", s(&char))]);
    let changes = array(&array(&listed, "characteristics")[0], "changes");
    let rules = changes.iter().find(|c| id(c, "what") == "rules").unwrap_or_else(|| panic!("{changes:?}"));
    assert_eq!((id(rules, "new"), id(rules, "who")), (full.clone(), "a script".into()));

    // New characteristics of the plan take the profile of the plan.
    ok(&mut t, "gdt.set_plan_spec@1", &[("plan", s(&plan)), ("defaults_profile", s(OWN))]);
    let new = characteristic(&mut t, &plan, "new", FLATNESS);
    value(&mut t, &new, 0.015);
}

/// The file has every rule that the project evaluates with, and says of none that anybody reviewed it.
#[test]
fn the_rules_of_a_project_go_into_a_file() {
    let base = temp_dir("gdt-rule-status");
    new_project(&base);
    let mut t = open(&base, false);
    let Part { plan, .. } = part(&mut t);
    let out = |name: &str| ("out", s(&format!("root:out/{name}")));
    refused(&mut t, EXPORT, &[out("rules.json")], "accept_rules");
    adopt(&mut t, &plan);
    let adopted = head(&mut t);
    let own = file(&base, "own.json", "1.0.0", LEAST_SQUARES);
    ok(&mut t, PUBLISH, &[("file", own)]);

    let at = |name: &str| base.join("out").join(name);
    tried(&mut t, EXPORT, &[out("rules.json")]);
    assert!(!at("rules.json").exists() && !at("rules.json.sha256").exists());

    let made = ok(&mut t, EXPORT, &[out("rules.json")]);
    let bytes = std::fs::read(at("rules.json")).unwrap();
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).to_string();
    assert_eq!(id(&made, "register_digest"), digest);
    assert_eq!(std::fs::read_to_string(at("rules.json.sha256")).unwrap(), format!("{digest}\n"));
    let shown = ok(&mut t, "gdt.show_rules@1", &[]);
    let register = fid_canon::parse(&bytes).unwrap();
    let mut rules = array(&shown, "rows").iter().map(|r| id(r, "key")).collect::<Vec<_>>();
    rules.extend([id(&shown, "defaults_profile").split('#').next().unwrap().to_owned(), OWN.to_owned()]);
    rules.sort();
    let listed = array(&register, "entries");
    assert_eq!(listed.iter().map(|e| id(e, "rule")).collect::<Vec<_>>(), rules);
    assert_eq!(number(&made, &["entries"]), rules.len() as f64);
    for e in &listed {
        assert_eq!(id(e, "status"), "provisional");
        assert!(array(e, "approvals").is_empty());
        let author = if id(e, "rule") == OWN { "script" } else { "agent" };
        assert_eq!(id(e, "author_kind"), author, "{e:?}");
    }

    // A file that is there stays, and the project as it was before the profile has one rule fewer.
    refused(&mut t, EXPORT, &[out("rules.json")], "exist");
    let earlier = ok(&mut t, EXPORT, &[out("earlier.json"), ("at", s(&adopted))]);
    assert_eq!(number(&earlier, &["entries"]), rules.len() as f64 - 1.0);
    let nowhere = s(&format!("sha256:{}", "0".repeat(64)));
    refused(&mut t, EXPORT, &[out("none.json"), ("at", nowhere)], "no journal entry");
}
