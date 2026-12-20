//! Rebuild the pinned tree in isolated child processes and compare every file.
use crate::{
    emit_jschema,
    emit_rust::{self, Files},
    flat::{encode_qif_ir, flatten_pinned},
    pin::PinnedSet,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_types::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn digest(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}
pub fn generate() -> Result<Files> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("xsd/qif3");
    let pinned = PinnedSet::verify(&dir)?;
    let ir = flatten_pinned(&pinned)?;
    let (bytes, _) = encode_qif_ir(&ir)?;
    let mut files = emit_rust::emit(&ir, &digest(&fs::read(dir.join("qif-xsd.manifest.toml"))?))?;
    let (schema, docs) = emit_jschema::emit(&ir, emit_jschema::RULES)?;
    files.insert("qif-ir.json".into(), bytes);
    files.insert("qif-json.schema.json".into(), schema);
    files.insert("types.md".into(), docs.into_bytes());
    Ok(files)
}
pub fn write(root: &Path, files: Files) -> Result<()> {
    for (name, data) in files {
        let path = root.join(name);
        if let Some(p) = path.parent() {
            fs::create_dir_all(p)?
        }
        fs::write(path, data)?
    }
    Ok(())
}
pub fn collect(root: &Path) -> Result<Files> {
    let mut files = Files::new();
    let mut stack = vec![root.to_owned()];
    while let Some(p) = stack.pop() {
        for item in fs::read_dir(p)? {
            let item = item?;
            let path = item.path();
            let kind = item.file_type()?;
            if kind.is_dir() {
                stack.push(path)
            } else if kind.is_file() {
                files.insert(
                    path.strip_prefix(root)?.to_str().ok_or("non_utf8_path")?.replace('\\', "/"),
                    fs::read(path)?,
                );
            } else {
                return Err("unsupported_generated_file".into());
            }
        }
    }
    Ok(files)
}
pub fn compare(a: &Files, b: &Files, roots: &[PathBuf]) -> Result<Option<String>> {
    for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
        if a.get(key) != b.get(key) {
            return Ok(Some(key.clone()));
        }
        let value = std::str::from_utf8(a.get(key).ok_or("missing_file")?)?;
        for root in roots {
            let path = root.to_string_lossy();
            if value.contains(path.as_ref())
                || value.contains(&path.replace('\\', "/"))
                || value.contains(&path.replace('\\', "\\\\"))
            {
                return Ok(Some(key.clone()));
            }
        }
    }
    Ok(None)
}
pub fn report(expected: &Files, actual: &Files, fault: Option<&str>) -> Result<(Vec<u8>, bool)> {
    let mut ok = fault.is_none();
    let mut rows = vec![];
    for name in expected.keys().chain(actual.keys()).collect::<BTreeSet<_>>() {
        let status = match (expected.get(name), actual.get(name)) {
            (None, _) => "extra",
            (_, None) => "missing",
            (Some(a), Some(b)) if a != b => "changed",
            _ => "ok",
        };
        ok &= status == "ok";
        let sha = digest(expected.get(name).or_else(|| actual.get(name)).ok_or("missing_file")?);
        rows.push(CValue::Obj(BTreeMap::from([
            ("path".into(), CValue::Str(name.clone())),
            ("status".into(), CValue::Str(status.into())),
            ("sha256".into(), CValue::Str(sha.as_str().into())),
        ])));
    }
    let result = if ok {
        "ok"
    } else if fault.is_some() {
        "gen_nondeterministic"
    } else {
        "generated_out_of_date"
    };
    let mut doc = BTreeMap::from([("result".into(), CValue::Str(result.into())), ("files".into(), CValue::Arr(rows))]);
    if let Some(path) = fault {
        doc.insert("first".into(), CValue::Str(path.into()));
    }
    Ok((to_canonical_bytes(&CValue::Obj(doc))?, ok))
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub fn check(committed: &Path) -> Result<(Vec<u8>, bool)> {
    let base = std::env::temp_dir().join(format!(
        "qif-gen-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&base)?;
    let _temp = Temp(base.clone());
    let roots = [base.join("a"), base.join("b")];
    let run = |dir: &Path, locale: &str| -> Result<Files> {
        fs::create_dir(dir)?;
        let status = Command::new(std::env::current_exe()?)
            .current_dir(dir)
            .env("LC_ALL", locale)
            .env("LANG", locale)
            .env("QIF_GEN_TEST_ENV", dir)
            .arg("emit")
            .arg(dir)
            .status()?;
        if !status.success() {
            return Err("generation_failed".into());
        }
        collect(dir)
    };
    let a = run(&roots[0], "C")?;
    let b = run(&roots[1], "fr_FR.UTF-8")?;
    let fault = compare(&a, &b, &roots)?;
    let fresh = generate()?;
    report(&fresh, &collect(committed)?, fault.as_deref())
}
