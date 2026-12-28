use super::{applications, check_work, number, parse, render, text, CValue, Seed, Trace};

const APPS: &[u8] = include_bytes!("../../../../../fixtures/status/apps-status.json");
const MAP: &[u8] = include_bytes!("../../../../../fixtures/status/status-scope.toml");

fn seed(id: &str, state: &str, commands: &[&str]) -> Seed {
    Seed {
        id: id.into(),
        file: "seeds/x.md".into(),
        area: id.rsplit_once('.').map_or(id, |(area, _)| area).into(),
        state: state.into(),
        reason: (state == "not-live").then(|| if commands.is_empty() { "NO-LEAF" } else { "AC-FAIL" }.into()),
        leaves: Vec::new(),
        commands: commands.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn trace(seeds: Vec<Seed>) -> Trace {
    Trace { revision: "test".into(), manifest_sha256: String::new(), tests_sha256: String::new(), seeds }
}

#[test]
fn limit_cross_product_and_command_lookups_before_rendering() -> Result<(), String> {
    let root = parse(
        br#"{"apps":[
        {"id":"aa","manifest":true,"status":"stable","namespaces":[],"known_gaps":[]},
        {"id":"bb","manifest":true,"status":"stable","namespaces":[],"known_gaps":[]},
        {"id":"cc","manifest":false}]}"#,
    )
    .map_err(|e| e.to_string())?;
    let apps = applications(&root)?;
    let input = trace(vec![seed("X.A.01", "not-live", &["a.run@1", "b.run@1"]), seed("X.A.02", "not-live", &[])]);
    // Three app rows plus four pairs. Each active app checks two commands
    // and up to three dotted prefixes, even if its scope is empty.
    check_work(&input, &apps, 7, 10)?;
    assert!(check_work(&input, &apps, 6, 10).is_err());
    assert!(check_work(&input, &apps, 7, 9).is_err());
    Ok(())
}

#[test]
fn ac1_groups_by_namespace_then_prefix_and_keeps_planned_apps() -> Result<(), String> {
    let input = trace(vec![
        seed("X.B.02", "out-of-scope", &[]),
        seed("X.B.01", "not-live", &[]),
        seed("X.A.02", "not-live", &["a.run_two@1"]),
        seed("X.A.01", "live", &["a.run_one@1"]),
    ]);
    let (rows, md, strict) = render(&input, APPS, MAP)?;
    assert!(strict);
    let CValue::Arr(rows) = rows else { return Err("apps array missing".into()) };
    let [CValue::Obj(alpha), CValue::Obj(beta)] = rows.as_slice() else { return Err("missing app".into()) };
    assert_eq!(alpha.get("id"), Some(&text("alpha")));
    assert_eq!(alpha.get("status_scope"), Some(&text("subset")));
    assert_eq!(alpha.get("live"), Some(&number(1)));
    assert_eq!(alpha.get("in_scope"), Some(&number(3)));
    assert_eq!(alpha.get("pct"), Some(&number(33)));
    assert!(md.contains("- X.A.02 (AC-FAIL)\n- X.B.01 (NO-LEAF)\n"));
    assert!(md.ends_with("### Findings\n\n- GAP-UNDECLARED X.B.01\n"));
    assert!(!md.contains("X.B.02"));
    assert_eq!(beta.get("status"), Some(&text("planned")));
    Ok(())
}

#[test]
fn command_namespaces_override_fallback_and_prefix_boundaries_are_dotted() -> Result<(), String> {
    let input = trace(vec![
        seed("X.A.03", "not-live", &[]),
        seed("X.AB.01", "live", &[]),
        seed("X.Z.04", "not-live", &["aa.other@1"]),
        seed("X.A.02", "not-live", &["b.not_here@1", "a.run_two@1", "a.run_two@2"]),
    ]);
    let map = b"[prefix_map]\nX = [\"alpha\"]\n\"X.A\" = [\"beta\"]\n";
    let (_, md, strict) = render(&input, APPS, map)?;
    assert!(!strict);
    assert!(md.contains("| alpha | beta | subset | 1 | 2 | 50% |"));
    assert!(!md.contains("X.Z.04") && !md.contains("X.A.03"));
    Ok(())
}

#[test]
fn ac3_all_consistency_codes_are_distinct_and_sorted() -> Result<(), String> {
    let apps = br#"{"apps":[{"id":"alpha","manifest":true,"status":"stable","status_scope":null,
        "namespaces":["a"],"known_gaps":[{"seed":"X.B.02"},{"seed":"X.A.01"}]}]}"#;
    let input = trace(vec![
        seed("X.A.01", "live", &["a.run_one@1"]),
        seed("X.B.01", "not-live", &[]),
        seed("X.B.02", "out-of-scope", &["a.run_two@1"]),
    ]);
    let (_, md, strict) = render(&input, apps, MAP)?;
    assert!(strict);
    assert!(md.ends_with(
        "- GAP-LIVE X.A.01\n- GAP-OUT-OF-SCOPE X.B.02\n- GAP-UNDECLARED X.B.01\n- STABLE-WITH-GAPS alpha\n"
    ));
    Ok(())
}

#[test]
fn export_generator_version_and_free_text_gaps_are_supported() -> Result<(), String> {
    let exported = include_bytes!("../../../../../fixtures/manifest/export/apps-status.json");
    let input = trace(vec![seed("PW.RPT.01", "not-live", &["report.show_report@2"])]);
    let (apps, md, strict) = render(&input, exported, b"[prefix_map]\n")?;
    assert!(!strict);
    assert!(md.contains("RPT.MODEL") && md.contains("SPC"));
    assert!(md.contains("| network | planned |") && md.contains("| probe | planned |"));
    let CValue::Arr(rows) = apps else { return Err("expected apps".into()) };
    assert_eq!(rows.len(), 4);
    Ok(())
}

#[test]
fn ac5_unknown_versions_bad_map_and_ambiguous_apps_are_rejected() {
    let input = trace(Vec::new());
    for bad in [
        r#"{"schema_version":2,"apps":[]}"#,
        r#"{"header":{"generator":"fid-app-manifest export-status","schema":9},"apps":[]}"#,
        r#"{"apps":[{"id":"alpha","manifest":false},{"id":"alpha","manifest":false}]}"#,
        r#"{"apps":[{"id":"alpha","manifest":true,"status":"stable","namespaces":[],"known_gaps":[{}]}]}"#,
    ] {
        assert!(render(&input, bad.as_bytes(), b"[prefix_map]\n").is_err());
    }
    for bad in ["[unknown]", "[prefix_map]\nX = \"alpha\"", "[prefix_map]\nX = [\"absent\"]"] {
        assert!(render(&input, APPS, bad.as_bytes()).is_err());
    }
}
