use super::*;

#[test]
fn fnmatch_is_case_sensitive_and_handles_stars_ranges_and_negation() {
    for (pattern, yes) in [
        ("X.A.01", true),
        ("x.A.01", false),
        ("X.*", true),
        ("X.*A.0?", true),
        ("*X*A*0*1*", true),
        ("*.*.*2", false),
        ("[V-Z].[AB].[0-2][!3-9]", true),
        ("X.[!A].*", false),
        ("X.A.0[2-9]", false),
        ("X.A.0[", false),
    ] {
        assert_eq!(tree::matches(pattern, "X.A.01"), yes, "{pattern}");
    }
}

#[test]
fn a_real_registry_name_and_major_resolve_to_the_wire_id() -> Result<(), String> {
    let split = br#"{"commands":[{"id":"a.run_one","major":1,"description":"anything"}]}"#;
    let wire = br#"{"commands":[{"id":"a.run_one@1"}]}"#;
    assert_eq!(commands(split)?, commands(wire)?);
    assert!(commands(br#"{"commands":[{"id":"a.run_one","major":1.5}]}"#).is_err());
    assert!(commands(br#"{"commands":[{"id":"a.run_one"}]}"#).is_err());
    Ok(())
}

#[test]
fn every_test_of_a_criterion_must_pass_and_unknown_outcomes_are_refused() -> Result<(), String> {
    let repeated = br#"{"results":[
        {"leaf":"L1","ac":"AC-1","outcome":"fail","test":"first"},
        {"leaf":"L1","ac":"AC-1","outcome":"pass","test":"second"},
        {"leaf":"L1","ac":"AC-2","outcome":"pass","test":"third"},
        {"leaf":"L1","ac":"AC-2","outcome":"pass","test":"fourth"}]}"#;
    let results = outcomes(repeated)?;
    let leaf = results.get("L1").ok_or("missing L1")?;
    assert_eq!(leaf.get("AC-1"), Some(&false));
    assert_eq!(leaf.get("AC-2"), Some(&true));
    assert!(outcomes(br#"{"results":[{"leaf":"L1","ac":"AC-1","outcome":"skip"}]}"#).is_err());
    Ok(())
}

#[test]
fn a_live_leaf_must_supply_its_own_evidence_and_exclusion_wins() -> Result<(), String> {
    let leaf = |id: &str, command: &str| -> Result<Leaf, String> {
        Ok(Leaf {
            id: id.into(),
            covers: vec!["X.*".into()],
            commands: BTreeSet::from([CommandId::parse(command).map_err(|e| e.to_string())?]),
            criteria: BTreeSet::from(["AC-1".into()]),
        })
    };
    let mut leaves = vec![leaf("L1", "a.absent@1")?, leaf("L2", "a.available@1")?];
    let registered = commands(br#"{"commands":[{"id":"a.available@1"}]}"#)?;
    let results = outcomes(
        br#"{"results":[{"leaf":"L1","ac":"AC-1","outcome":"pass"},
        {"leaf":"L2","ac":"AC-1","outcome":"fail"},{"leaf":"L3","ac":"AC-1","outcome":"pass"}]}"#,
    )?;
    let evaluate = |leaves: &[Leaf], state: &str| {
        let mut seed = Seed {
            id: "X.A.01".into(),
            file: "seeds/x.md".into(),
            area: "X.A".into(),
            state: state.into(),
            reason: None,
            leaves: Vec::new(),
            commands: Vec::new(),
        };
        resolve(&mut seed, leaves, &registered, &results);
        seed
    };
    let failed = evaluate(&leaves, "not-live");
    assert_eq!(failed.reason.as_deref(), Some("AC-FAIL"));
    assert_eq!(failed.commands, ["a.absent@1", "a.available@1"]);
    leaves.push(leaf("L3", "a.available@1")?);
    let passed = evaluate(&leaves, "not-live");
    assert_eq!(passed.state, "live");
    assert_eq!(passed.leaves, ["L1", "L2", "L3"]);
    // The command of the leaf that is not live is not advertised with the seed.
    assert_eq!(passed.commands, ["a.available@1"]);
    assert_eq!(evaluate(&leaves, "out-of-scope").state, "out-of-scope");
    Ok(())
}

#[test]
fn a_command_without_a_handler_is_not_evidence() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unwired = unwired::read(&root)?.ok_or("no table")?;
    let one = unwired.iter().next().ok_or("empty table")?;
    let manifest = format!(r#"{{"commands":[{{"id":"{one}"}}]}}"#);
    let trace = build(&root, manifest.as_bytes(), br#"{"results":[]}"#, Some("fixture-v1"))?;
    // It is the only registered command, so no covering leaf has a usable one.
    let reasons: BTreeSet<_> = trace.seeds.iter().filter_map(|s| s.reason.as_deref()).collect();
    assert_eq!(reasons, BTreeSet::from(["NO-COMMAND", "NO-LEAF"]));
    Ok(())
}
