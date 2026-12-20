//! Rust / JSON Schema goldens, drift and determinism gate.
#![allow(clippy::unwrap_used)]
use fid_canon::CValue;
use fid_qif_gen::{emit_jschema, emit_rust, flat, gate, pin::PinnedSet};
use fid_types::Digest;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/gen")
}
#[test]
fn mini() {
    let base = fixtures().join("rust");
    let ir = flat::flatten_pinned(&PinnedSet::verify(&base.join("pinned")).unwrap()).unwrap();
    let ir_bytes = ir.to_canonical_json().unwrap();
    let digest =
        Digest::from_bytes(fid_canon::digest_bytes(&fs::read(base.join("pinned/qif-xsd.manifest.toml")).unwrap()).0);
    let generated = emit_rust::emit(&ir, &digest).unwrap();
    let (schema, _) = emit_jschema::emit(&ir, emit_jschema::RULES).unwrap();
    let js = fixtures().join("jschema");
    if std::env::var_os("UPDATE_QIF_MINI").is_some() {
        fs::create_dir_all(&js).unwrap();
        fs::write(base.join("mini.ir.json"), &ir_bytes).unwrap();
        fs::write(js.join("mini.ir.json"), &ir_bytes).unwrap();
        gate::write(&base.join("mini_out"), generated.clone()).unwrap();
        fs::write(js.join("mini.schema.json"), &schema).unwrap();
    }
    assert_eq!(fs::read(base.join("mini.ir.json")).unwrap(), ir_bytes);
    assert_eq!(generated, gate::collect(&base.join("mini_out")).unwrap());
    assert_eq!(fs::read(js.join("mini.schema.json")).unwrap(), schema);
    let edited = emit_jschema::RULES.replace("attr_prefix", "other");
    assert_eq!(emit_jschema::emit(&ir, &edited).unwrap_err(), "projection_version_not_bumped");
    let bad = emit_jschema::RULES.replace("@1", "@9");
    assert_eq!(emit_jschema::emit(&ir, &bad).unwrap_err(), "projection_rules_unsupported");
    let schema = String::from_utf8(schema).unwrap();
    assert!(schema.contains("MeasureType"));
    assert!(schema.contains("pattern"));
}
/// Fault injection lives only in the test executable.
enum Fault {
    Clock,
    Path,
}
fn faulty_emit(ir: &fid_qif_ir::SchemaIr, dir: &str, fault: &Fault) -> emit_rust::Files {
    let digest = Digest::from_bytes([0; 32]);
    let mut generated = emit_rust::emit(ir, &digest).unwrap();
    let header = match fault {
        Fault::Clock => format!("// {:?}\n", std::time::SystemTime::now()),
        Fault::Path => format!("// {dir}\n"),
    };
    generated.get_mut("src/lib.rs").unwrap().splice(0..0, header.bytes());
    generated
}

#[test]
fn gate_faults() {
    let base = fixtures().join("rust");
    let ir = flat::flatten_pinned(&PinnedSet::verify(&base.join("pinned")).unwrap()).unwrap();
    let roots = [PathBuf::from("temp-A"), PathBuf::from("temp-B")];
    for flag in [Fault::Clock, Fault::Path] {
        let a = faulty_emit(&ir, "temp-A", &flag);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = faulty_emit(&ir, "temp-B", &flag);
        let fault = gate::compare(&a, &b, &roots).unwrap();
        assert_eq!(fault.as_deref(), Some("src/lib.rs"));
        let (report, ok) = gate::report(&a, &a, fault.as_deref()).unwrap();
        assert!(!ok);
        assert!(String::from_utf8(report).unwrap().contains("gen_nondeterministic"));
        if matches!(flag, Fault::Path) {
            assert!(gate::compare(&a, &a, &roots).unwrap().is_some());
        }
    }
    let mut a = emit_rust::Files::from([("src/a.rs".into(), b"header".to_vec())]);
    let mut b = emit_rust::Files::from([("src/a.rs".into(), b"hand edit".to_vec())]);
    a.insert("old".into(), vec![]);
    b.insert("new".into(), vec![]);
    let (report, ok) = gate::report(&a, &b, None).unwrap();
    assert!(!ok);
    let text = String::from_utf8(report).unwrap();
    for k in ["generated_out_of_date", "missing", "extra", "changed"] {
        assert!(text.contains(k))
    }
}
#[test]
fn clean_gate() {
    let run = Command::new(env!("CARGO_BIN_EXE_qif-gen")).arg("check").output().unwrap();
    assert!(run.status.success(), "{} {}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(
        matches!(fid_canon::parse(&run.stdout).unwrap(),CValue::Obj(d) if d.get("result")==Some(&CValue::Str("ok".into())))
    )
}
