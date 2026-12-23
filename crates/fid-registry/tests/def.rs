//! Acceptance criteria of spec node CORE.REG.DEF.FIELD (AC-1 .. AC-5).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_registry::{command_def_schema, CommandDef, Does, FsEffect, Network, Projection, SideEffect};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(rel: &str) -> CValue {
    parse(&std::fs::read(root().join("fixtures/core/reg/def/field").join(rel)).unwrap()).unwrap()
}

/// AC-1: every valid definition parses and round-trips equal; one per side-effect class.
#[test]
fn ac1_valid_round_trip() {
    let CValue::Arr(defs) = fixture("defs_valid.json") else { panic!("array expected") };
    let mut classes = Vec::new();
    for (i, v) in defs.into_iter().enumerate() {
        let def = CommandDef::from_value(v).unwrap_or_else(|e| panic!("definition {i}: {e}"));
        let again = CommandDef::from_value(def.to_value()).unwrap();
        assert_eq!(again, def, "definition {i} must round-trip");
        classes.push(def.side_effect);
    }
    for c in SideEffect::ALL {
        assert!(classes.contains(c), "no fixture for side effect {c}");
    }
}

/// AC-2: each invalid file fails with the code in its `expect` field.
#[test]
fn ac2_invalid_cases() {
    let dir = root().join("fixtures/core/reg/def/field/defs_invalid");
    let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    assert_eq!(names.len(), 9);
    for p in names {
        let CValue::Obj(mut o) = parse(&std::fs::read(&p).unwrap()).unwrap() else { panic!() };
        let Some(CValue::Str(expect)) = o.remove("expect") else { panic!("{p:?}: no expect") };
        let def = o.remove("def").unwrap();
        let err = CommandDef::from_value(def).unwrap_err();
        assert_eq!(err.code(), expect, "{p:?}: {err}");
    }
}

fn base() -> CommandDef {
    let CValue::Arr(defs) = fixture("defs_valid.json") else { panic!() };
    defs.into_iter().map(|v| CommandDef::from_value(v).unwrap()).find(|d| d.side_effect == SideEffect::W2).unwrap()
}

/// AC-3: human_only and request_only restrict nobody (D-072); only never hides the command.
#[test]
fn ac3_effective_projection() {
    let mut d = base();
    d.human_only = true;
    d.mcp_projection = Projection::Exposed;
    assert_eq!(d.effective_projection(), Projection::Exposed);
    d.mcp_projection = Projection::RequestOnly;
    assert_eq!(d.effective_projection(), Projection::Exposed);
    d.mcp_projection = Projection::Never;
    assert_eq!(d.effective_projection(), Projection::Never);
    d.human_only = false;
    d.mcp_projection = Projection::Exposed;
    assert_eq!(d.effective_projection(), Projection::Exposed);
}

/// AC-4: absent network, human_only and cli_bare take their defaults.
#[test]
fn ac4_defaults() {
    let CValue::Obj(mut o) = base().to_value() else { panic!() };
    o.remove("network");
    o.remove("human_only");
    o.remove("cli_bare");
    let d = CommandDef::from_value(CValue::Obj(o)).unwrap();
    assert_eq!((d.network, d.human_only, d.cli_bare), (Network::None, false, false));
}

/// AC-6, REQ-011: `does` says what the other fields cannot, never less than they do, and a definition
/// without it is written as before.
#[test]
fn ac6_what_a_command_does_is_never_less_than_its_other_fields_say() {
    let mut d = base();
    let CValue::Obj(plain) = d.to_value() else { panic!() };
    assert!(!plain.contains_key("does"));
    (d.fs_effect, d.network) = (FsEffect::ReadRoot, Network::Egress);
    assert_eq!(d.all_it_does().into_iter().collect::<Vec<_>>(), [Does::ReadFiles, Does::LeavesComputer]);
    d.does = [Does::ReadFiles, Does::WriteFiles, Does::LeavesComputer].into();
    let again = CommandDef::from_value(d.to_value()).unwrap();
    assert_eq!(again, d);
    assert_eq!(again.all_it_does(), d.does);
    for less in [vec![Does::WriteFiles], vec![Does::ReadFiles], vec![Does::LeavesComputer, Does::WriteFiles]] {
        d.does = less.into_iter().collect();
        assert_eq!(CommandDef::from_value(d.to_value()).unwrap_err().code(), "bad_type", "{:?}", d.does);
    }
    for bad in [CValue::Str("write_files".into()), CValue::Arr(vec![CValue::Str("deletes".into())])] {
        let CValue::Obj(mut o) = base().to_value() else { panic!() };
        o.insert("does".into(), bad.clone());
        assert!(CommandDef::from_value(CValue::Obj(o)).is_err(), "{bad:?}");
    }
}

/// AC-5 / REQ-010: the checked-in schema is generated from the Rust types.
#[test]
fn ac5_schema_is_generated() {
    let mut want = to_canonical_bytes(&command_def_schema()).unwrap();
    want.push(b'\n');
    let have = std::fs::read(root().join("schema/command-def.schema.json")).unwrap_or_default();
    assert!(
        have == want,
        "schema/command-def.schema.json is out of date. Replace its contents with:\n{}",
        String::from_utf8_lossy(&want)
    );
}

/// AC-1: the re-serialised value fits the schema's shape (every required field present,
/// no field outside `properties`). Full JSON Schema validation of the inputs runs in CI.
#[test]
fn ac1_serialised_value_fits_schema() {
    let CValue::Obj(schema) = command_def_schema() else { panic!() };
    let CValue::Arr(required) = &schema["required"] else { panic!() };
    let CValue::Obj(props) = &schema["properties"] else { panic!() };
    let CValue::Arr(defs) = fixture("defs_valid.json") else { panic!() };
    for v in defs {
        let CValue::Obj(out) = CommandDef::from_value(v).unwrap().to_value() else { panic!() };
        for r in required {
            let CValue::Str(r) = r else { panic!() };
            assert!(out.contains_key(r), "missing required {r}");
        }
        for k in out.keys() {
            assert!(props.contains_key(k), "{k} is not in the schema");
        }
    }
}

#[test]
fn duplicate_exposure_is_refused() {
    let CValue::Obj(mut o) = base().to_value() else { panic!() };
    o.insert("exposure".into(), CValue::Arr(vec![CValue::Str("cli".into()), CValue::Str("cli".into())]));
    assert_eq!(CommandDef::from_value(CValue::Obj(o)).unwrap_err().code(), "bad_type");
}

#[test]
fn bad_types_and_ids() {
    let mut o = match base().to_value() {
        CValue::Obj(o) => o,
        _ => panic!(),
    };
    o.insert("id".into(), CValue::Str("Align.Run".into()));
    assert_eq!(CommandDef::from_value(CValue::Obj(o.clone())).unwrap_err().code(), "bad_id");
    o.insert("id".into(), CValue::Str("align.run".into()));
    o.insert("algorithms".into(), CValue::Arr(vec![CValue::Str("fit.cylinder@1".into())]));
    assert_eq!(CommandDef::from_value(CValue::Obj(o.clone())).unwrap_err().code(), "bad_algorithm");
    o.insert("algorithms".into(), CValue::Arr(vec![]));
    o.insert("major".into(), CValue::Num(1.5));
    assert_eq!(CommandDef::from_value(CValue::Obj(o)).unwrap_err().code(), "bad_type");
}
