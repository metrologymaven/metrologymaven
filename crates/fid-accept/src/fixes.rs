//! FLOW.DEADEND.CHECK. No project mutation or file reads.
use crate::values::{array, digest, fields, number, obj, s, text};
use fid_canon::CValue as V;
use fid_fixes::FixCatalogue;
use std::collections::{BTreeMap, BTreeSet};
pub const COMMAND: &str = "accept.check_fixes@1";
const MANIFEST: &str = "CHECK-MANIFEST";
const CATALOGUE: &str = "CHECK-CATALOGUE";
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub code: &'static str,
    pub reason_code: String,
    pub command: Option<String>,
    pub arg: Option<String>,
}
impl Finding {
    fn value(&self) -> V {
        let mut result = BTreeMap::from([
            ("severity".into(), s(if self.code == "FIX-ORPHAN" { "warning" } else { "error" })),
            ("code".into(), s(self.code)),
            ("reason_code".into(), s(&self.reason_code)),
        ]);
        if let Some(c) = &self.command {
            result.insert("command".into(), s(c));
        }
        if let Some(a) = &self.arg {
            result.insert("arg".into(), s(a));
        }
        V::Obj(result)
    }
}
pub struct Check {
    pub result: V,
    pub findings: Vec<Finding>,
}
impl Check {
    pub fn exit_code(&self) -> i32 {
        i32::from(self.findings.iter().any(|f| f.code != "FIX-ORPHAN"))
    }
}
fn collect(v: &V, domain: &str, reasons: &mut BTreeSet<String>, depth: u32) -> Result<(), &'static str> {
    if depth > 64 {
        return Err(MANIFEST);
    }
    match v {
        V::Obj(o) => {
            if o.get("x-reason-code") == Some(&V::Bool(true)) {
                let values = o.get("enum").and_then(array).ok_or(MANIFEST)?;
                for reason in values {
                    reasons.insert(format!("{domain}.{}", text(reason).ok_or(MANIFEST)?));
                }
            }
            for (key, child) in o {
                if !matches!(key.as_str(), "default" | "examples" | "const" | "enum") {
                    collect(child, domain, reasons, depth + 1)?;
                }
            }
        }
        V::Arr(a) => {
            for child in a {
                collect(child, domain, reasons, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// Test and offline harness. The production command accepts no overrides.
pub fn check(manifest: &V, catalogue: &FixCatalogue) -> Result<Check, &'static str> {
    let commands = fields(manifest).and_then(|m| m.get("commands")).and_then(array).ok_or(MANIFEST)?;
    let mut reasons = BTreeSet::new();
    let mut schemas = BTreeMap::new();
    for command in commands {
        let row = fields(command).ok_or(MANIFEST)?;
        let name = row.get("id").and_then(text).ok_or(MANIFEST)?;
        let (domain, _) = name.split_once('.').ok_or(MANIFEST)?;
        let major = row.get("major").and_then(number).filter(|n| *n >= 1. && n.fract() == 0.).ok_or(MANIFEST)?;
        let params = row.get("params_schema").and_then(fields).ok_or(MANIFEST)?;
        if schemas.insert(format!("{name}@{major}"), params.get("properties").and_then(fields)).is_some() {
            return Err(MANIFEST);
        }
        collect(row.get("result_schema").ok_or(MANIFEST)?, domain, &mut reasons, 0)?;
    }
    let mut findings = Vec::new();
    for reason in &reasons {
        if catalogue.get(reason).is_none() {
            findings.push(Finding { code: "FIX-MISSING", reason_code: reason.clone(), command: None, arg: None });
        }
    }
    for entry in catalogue.entries() {
        let item = |code, command, arg| Finding { code, reason_code: entry.reason_code.clone(), command, arg };
        if !reasons.contains(&entry.reason_code) {
            findings.push(item("FIX-ORPHAN", None, None));
        }
        for fix in &entry.fixes {
            let id = fix.command.to_string();
            if let Some(props) = schemas.get(&id) {
                for key in fix.args.keys() {
                    if !props.is_some_and(|p| p.contains_key(key)) {
                        findings.push(item("FIX-BAD-ARG", Some(id.clone()), Some(key.clone())));
                    }
                }
            } else {
                findings.push(item("FIX-UNKNOWN-COMMAND", Some(id), None));
            }
        }
    }
    findings.sort();
    findings.dedup();
    let result = obj([
        ("outcome", s(if findings.iter().any(|f| f.code != "FIX-ORPHAN") { "failed" } else { "computed" })),
        ("manifest_digest", s(digest(manifest).ok_or(MANIFEST)?.as_str())),
        ("catalogue_digest", s(catalogue.digest().as_str())),
        ("findings", V::Arr(findings.iter().map(Finding::value).collect())),
    ]);
    Ok(Check { result, findings })
}
pub fn check_fixes() -> Result<Check, &'static str> {
    let units = fid_registry_build::workspace_catalogue().map_err(|_| MANIFEST)?;
    let manifest = fid_registry_build::build_workspace(&units).map_err(|_| MANIFEST)?;
    let doc = fid_canon::parse_with_limits(&manifest.bytes, manifest.bytes.len(), 96).map_err(|_| MANIFEST)?;
    let catalogue = fid_fixes::shipped().map_err(|_| CATALOGUE)?;
    check(&doc, &catalogue)
}
pub fn run_cli(args: &[String]) -> (i32, String, String) {
    if args.iter().any(|a| a != "--json") {
        return (2, String::new(), "check-fixes takes no parameters\n".into());
    }
    match check_fixes().and_then(|report| {
        let bytes = fid_canon::to_canonical_bytes(&report.result).map_err(|_| MANIFEST)?;
        Ok((report.exit_code(), String::from_utf8(bytes).map_err(|_| MANIFEST)?))
    }) {
        Ok((exit, out)) => (exit, format!("{out}\n"), String::new()),
        Err(code) => (2, String::new(), format!("{code}\n")),
    }
}
