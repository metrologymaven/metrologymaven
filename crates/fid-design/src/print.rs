//! Shared input and output of the two report design checks.
//!
//! A design working tree can be checked before its names index and release
//! manifest exist. The package reader still supplies the normal file, depth,
//! and byte bounds and the same DTCG tokens as a release build.

use crate::finding::{findings_text, findings_value, Finding};
use fid_canon::CValue;
use fid_design_pkg::{tokens::parse_alias, Code, Package, MAX_ALIAS_DEPTH};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(crate) struct Tokens {
    package: Package,
    ambiguous: BTreeSet<String>,
}

impl Tokens {
    pub(crate) fn load(root: &Path) -> Result<Self, String> {
        let metadata =
            std::fs::symlink_metadata(root).map_err(|e| format!("cannot read --root {}: {e}", root.display()))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(format!("--root {} must be a plain directory", root.display()));
        }
        let package = Package::load(root).map_err(|e| e.to_string())?;
        Ok(Self::from_package(package))
    }

    pub(crate) fn from_package(package: Package) -> Self {
        let ambiguous = package
            .findings
            .iter()
            .filter(|f| {
                matches!(f.code, Code::NameDuplicate | Code::NameSyntax | Code::AliasUnresolved)
                    // A token's own diagnostics are qualified by its source
                    // file. Do not require the release-only names.json index.
                    || (f.code == Code::Schema && package.tokens.get(&f.subject)
                        .is_some_and(|t| f.detail.starts_with(&t.file)))
            })
            .map(|f| f.subject.clone())
            .collect();
        Self { package, ambiguous }
    }

    /// Follow whole aliases, returning a borrowed literal or composite object.
    /// Composite fields keep their names so validators can enforce the allowed
    /// tiers. Reject unresolved references even in a nested, unused field.
    pub(crate) fn resolve(&self, reference: &str) -> Option<&CValue> {
        let name = parse_alias(reference)?;
        let mut checked = BTreeMap::new();
        let literal = self.visit(name, 0, &mut checked)?;
        Some(&self.package.tokens.get(literal)?.value)
    }

    /// A typed use must also agree with every explicitly typed alias.
    pub(crate) fn resolve_typed(&self, reference: &str, ty: &str) -> Option<&CValue> {
        let value = self.resolve(reference)?;
        let mut name = parse_alias(reference)?;
        let mut declared = false;
        for _ in 0..=MAX_ALIAS_DEPTH {
            if let Some(d) = self.package.deprecations.get(name) {
                name = d.replacement.as_deref()?;
                continue;
            }
            let token = self.package.tokens.get(name)?;
            if let Some(actual) = token.ty.as_deref() {
                if actual != ty {
                    return None;
                }
                declared = true;
            }
            let Some(next) = token.alias() else { return declared.then_some(value) };
            name = next;
        }
        None
    }

    // Memoize by path length so a short path cannot exempt a later, longer
    // alias chain from the depth bound. A cycle necessarily hits the bound.
    fn visit<'a>(
        &'a self,
        name: &str,
        depth: usize,
        checked: &mut BTreeMap<(&'a str, usize), &'a str>,
    ) -> Option<&'a str> {
        if depth > MAX_ALIAS_DEPTH {
            return None;
        }
        // As in Package::resolve, a replacement supersedes the old token's
        // value and type. Each redirect consumes one hop, including in a cycle.
        if let Some(d) = self.package.deprecations.get(name) {
            return self.visit(d.replacement.as_deref()?, depth + 1, checked);
        }
        if self.ambiguous.contains(name) {
            return None;
        }
        let token = self.package.tokens.get(name)?;
        let key = (token.name.as_str(), depth);
        if let Some(target) = checked.get(&key) {
            return Some(*target);
        }
        let literal = if let Some(target) = token.alias() {
            self.visit(target, depth + 1, checked)?
        } else {
            for target in &token.nested_refs {
                self.visit(target, depth + 1, checked)?;
            }
            token.name.as_str()
        };
        checked.insert(key, literal);
        Some(literal)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub format: &'static str,
    pub findings: Vec<Finding>,
}

impl CheckReport {
    pub fn new(format: &'static str, mut findings: Vec<Finding>) -> Self {
        findings.sort();
        findings.dedup();
        Self { format, findings }
    }

    pub fn exit_code(&self) -> u8 {
        u8::from(!self.findings.is_empty())
    }

    pub fn to_cvalue(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("format".into(), CValue::Str(self.format.into())),
            ("ok".into(), CValue::Bool(self.findings.is_empty())),
            ("findings".into(), findings_value(&self.findings)),
        ]))
    }

    pub fn to_json(&self) -> Result<Vec<u8>, fid_canon::CanonError> {
        fid_canon::to_canonical_bytes(&self.to_cvalue())
    }

    pub fn to_text(&self) -> String {
        let mut text = format!("{}\n", self.format);
        findings_text(&mut text, &self.findings);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_design_pkg::tokens::collect;
    use fid_design_pkg::{Deprecation, Version};

    #[test]
    fn replacements_override_stale_values_and_types_and_share_the_depth_bound() -> Result<(), Box<dyn std::error::Error>>
    {
        let value = fid_canon::parse(
            br#"{"print":{"$type":"dimension",
            "body":{"$value":"10pt"},"small":{"$value":"6pt"},
            "copy":{"$value":"{print.body}"},
            "bad":{"$type":"typography","$value":{"fontFamily":"{print.body} extra"}}}}"#,
        )?;
        let mut tokens = Vec::new();
        let mut pkg = Package::default();
        collect("print.tokens.json", &value, &mut tokens, &mut pkg.findings);
        pkg.tokens = tokens.into_iter().map(|t| (t.name.clone(), t)).collect();
        let redirect = |name: &str, target: &str| Deprecation {
            name: name.into(),
            replacement: Some(target.into()),
            since: Version::new(1, 0, 0),
            remove_after: Version::new(1, 1, 0),
        };
        pkg.deprecations.insert("print.body".into(), redirect("print.body", "print.small"));
        let mut input = Tokens::from_package(pkg);
        assert_eq!(input.resolve_typed("{print.copy}", "dimension"), Some(&CValue::Str("6pt".into())));
        assert!(input.resolve("{print.bad}").is_none());
        input.package.deprecations.insert("print.small".into(), redirect("print.small", "print.copy"));
        assert!(input.resolve_typed("{print.body}", "dimension").is_none());
        Ok(())
    }

    #[test]
    fn aliases_and_composites_reject_missing_targets_and_cycles() -> Result<(), Box<dyn std::error::Error>> {
        let json = br#"{"print":{"$type":"string","a":{"$value":"label"},"b":{"$value":"{print.a}"},
        "c":{"$value":{"label":"{print.b}"}},"d":{"$value":{"label":"{print.e}"}},
        "e":{"$value":"{print.d}"},"f":{"$value":{"label":"{print.missing}"}}}}"#;
        let value = fid_canon::parse(json)?;
        let mut tokens = Vec::new();
        let mut pkg = Package::default();
        collect("print.tokens.json", &value, &mut tokens, &mut pkg.findings);
        pkg.tokens = tokens.into_iter().map(|t| (t.name.clone(), t)).collect();
        let input = Tokens::from_package(pkg);
        assert_eq!(input.resolve("{print.b}"), Some(&CValue::Str("label".into())));
        assert_eq!(input.resolve_typed("{print.b}", "string"), input.resolve("{print.a}"));
        assert_eq!(input.resolve_typed("{print.b}", "dimension"), None);
        assert!(matches!(input.resolve("{print.c}"), Some(CValue::Obj(_))));
        for value in ["print.a", "{print.d}", "{print.e}", "{print.f}", "{print.a}pt"] {
            assert!(input.resolve(value).is_none());
        }
        Ok(())
    }
}
