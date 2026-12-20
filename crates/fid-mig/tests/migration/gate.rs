use super::*;
use fid_io_reg::{
    env::import::{import_file_id, ImportEnv, ImportParams, Reader, StageSink},
    prov::{PrincipalCommit, PrincipalKind},
    IoError, Principal, ReaderId, ReaderInfo, ReportBuilder, RootAccess, RootId, RootSet, VersionToken,
};
use fid_io_reg::{
    Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, Registry, Signature, VersionRange, DETECT_PREFIX_LEN,
};
use fid_mig::src::{gate::*, reg::ArtefactKind};
use std::cell::Cell;
use std::io::{Cursor, Read};

fn formats() -> Test<Registry> {
    let mut registry = probe_formats()?;
    // DemoCMM is fictional. Only the test catalogue contains this signature.
    registry.register(FormatDescriptor::new(
        FormatId::new("democmm-program")?,
        VersionRange::new("1", "1")?,
        vec![Signature::new(0, Matcher::Bytes(b"DEMO-CMM".to_vec()), 10)?],
        vec!["bin".to_string()],
        fid_canon::parse(b"{}")?,
        Phase::new(1).ok_or("phase")?,
        Origin::FirstParty,
        Direction::Import,
    )?)?;
    Ok(registry)
}

#[test]
fn probe_catalogue_requires_a_signature_and_respects_the_extension() -> Test {
    let formats = probe_formats()?;
    let reg = register()?;
    for (name, input, expected) in [
        ("document.qif", "<?xml version=\"1.0\"?>\n<QIFDocument/>", "qif-project"),
        ("points.csv", "\u{feff}X,Y,Z\n1,2,3\n", "csv-points"),
        (
            "results.dmo",
            "DMISMN/'measure',05.3\nFILNAM/'results',05.3\nTA(D1)=TOL/DIAM,0.012,INTOL\nENDFIL\n",
            "dmis-output",
        ),
    ] {
        assert_eq!(detect(&reg, &formats, input.as_bytes(), input.len() as u64, Some(name))?, expected);
    }
    for unknown in ["not points", "DEMO-CMM", "DMISMN/'program',05.3\nFILNAM/'features',05.3\nF(PT1)=FEAT/POINT"] {
        assert_eq!(
            detect(&reg, &formats, unknown.as_bytes(), unknown.len() as u64, Some("points.csv")),
            Err("format_unknown")
        );
    }
    Ok(())
}

#[test]
fn check_source_uses_only_handles_or_a_format() -> Test {
    command_def()?;
    let reg = register()?;
    let formats = formats()?;
    let csv = fixture("src/gate/points.csv")?;
    let value = check_source(&reg, &formats, &fid_canon::parse(br#"{"file":"root://qa/points.csv"}"#)?, |h| {
        assert_eq!(h.to_string(), "root://qa/points.csv");
        Ok((csv.as_slice(), csv.len() as u64))
    })?;
    assert_eq!(get(&value, "admitted")?, &CValue::Bool(true));
    assert_eq!(string(&value, "status")?, "OPEN_EXPORT_ONLY");
    assert_eq!(string(&value, "register_version")?, "1.2.0");
    let mismatch = check_source(&reg, &formats, &fid_canon::parse(br#"{"file":"root://qa/sub/points.bin"}"#)?, |_| {
        Ok((csv.as_slice(), csv.len() as u64))
    });
    assert_eq!(mismatch, Err("format_mismatch"));
    let direct = |v: &CValue| check_source::<std::io::Empty>(&reg, &formats, v, |_| Err("unexpected read"));
    assert_eq!(value, direct(&fid_canon::parse(br#"{"format":"csv-points"}"#)?)?);
    for input in [r#"{}"#, r#"{"file":"points.csv"}"#, r#"{"file":"root://qa/file","format":"qif"}"#] {
        assert_eq!(direct(&fid_canon::parse(input.as_bytes())?), Err(BAD_PARAMS));
    }
    let denied = direct(&fid_canon::parse(br#"{"format":"native:democmm-program"}"#)?)?;
    assert_eq!(get(&denied, "admitted")?, &CValue::Bool(false));
    assert_eq!(string(&denied, "export_route")?, "dmis");
    assert!(source_gate(&reg, "unregistered", None).is_err());
    assert!(source_gate(&reg, "csv-points", Some("src.qif")).is_err());
    Ok(())
}

#[test]
fn refusal_never_reads_beyond_detection() -> Test {
    let mut bytes = fixture("src/gate/native.bin")?;
    bytes.resize(DETECT_PREFIX_LEN + 1024, 0);
    let size = bytes.len() as u64;
    let mut input = Cursor::new(bytes);
    let reg = register()?;
    let detected = detect(&reg, &formats()?, &mut input, size, Some("native.bin"))?;
    assert_eq!(detected, "native:democmm-program");
    let result = after_detection(&reg, &detected, None, |_| input.read_to_end(&mut Vec::new()));
    let refusal = result.err().ok_or("admitted")?;
    assert_eq!(refusal.code(), "source_not_admitted");
    assert_eq!(refusal.entry_id.as_deref(), Some("src.native"));
    assert_eq!(refusal.export_route.as_deref(), Some("dmis"));
    assert_eq!(input.position(), DETECT_PREFIX_LEN as u64);
    Ok(())
}

#[test]
fn envelope_refusal_preserves_route_and_skips_the_inner_reader() -> Test {
    struct Probe {
        format: FormatId,
        info: ReaderInfo,
        called: Cell<bool>,
    }
    impl Reader for Probe {
        fn format(&self) -> &FormatId {
            &self.format
        }
        fn info(&self) -> &ReaderInfo {
            &self.info
        }
        fn read(&self, _: &CValue, _: &mut StageSink<'_, '_>, _: &mut ReportBuilder) -> Result<(), IoError> {
            self.called.set(true);
            Ok(())
        }
    }
    let probe = Probe {
        format: FormatId::new("democmm-program")?,
        info: ReaderInfo { id: ReaderId::new("mig.probe")?, version: VersionToken::new("1.0.0")? },
        called: Cell::new(false),
    };
    let reg = register()?;
    let wrapper = GatedReader { reader: probe, register: &reg, entry: None };
    let ns = xid::namespace();
    let tree = fid_project::Tree::new(ns, std::sync::Arc::new(fid_project::ElementTypeRegistry::new()))?;
    let mut roots = RootSet::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mig/src/gate").canonicalize()?;
    roots.insert(RootId::new("in").ok_or("root")?, RootAccess::Import, dir);
    let formats = formats()?;
    let commit =
        PrincipalCommit { kind: PrincipalKind::Agent, commit: fid_canon::Digest([1; 32]), on_behalf_of_commit: None };
    let env = ImportEnv::new(&formats, &roots, Principal::Agent, commit, &tree, ns);
    let result = wrapper.prepare(&env, &import_file_id()?, &ImportParams::new("root://in/native.bin"), None);
    let err = result.err().ok_or("unexpected admission")?;
    assert_eq!(err.code(), REFUSED, "{err:?}");
    assert!(matches!(err,MigrationImportError::Refused(e) if e.export_route.as_deref()==Some("dmis")));
    assert!(!wrapper.reader.called.get());
    Ok(())
}

#[test]
fn command_manifest_and_inputs_are_checked_both_ways() -> Test {
    let reg = register()?;
    let manifest = fixture("src/gate/manifest.json")?;
    assert!(check(&reg, &manifest, MIG_COMMAND_INPUTS)?.is_empty());
    let bad: &[CommandInputs<'_>] = include!("../../../../fixtures/mig/src/gate/inputs-bad.rs");
    assert!(check(&reg, &manifest, bad)?.iter().any(|s| s == "GATE-UNREGISTERED migrate.check_source@1 qif-results-x"));
    assert_eq!(
        check(&reg, &fixture("src/gate/manifest-undeclared.json")?, MIG_COMMAND_INPUTS)?,
        ["GATE-UNDECLARED migrate.import_form@1"]
    );
    Ok(())
}
