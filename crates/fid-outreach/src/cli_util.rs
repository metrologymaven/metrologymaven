//! Shared argument and prose adapters for the public tooling.
use std::collections::BTreeMap;
use std::path::Path;

pub struct Args(BTreeMap<String, Vec<String>>);
impl Args {
    pub fn parse(args: &[String], values: &[&str], flags: &[&str], repeat: &[&str]) -> Result<Self, String> {
        let mut result = Self(BTreeMap::new());
        let mut iter = args.iter();
        while let Some(key) = iter.next() {
            let name = key.as_str();
            if result.0.contains_key(name) && !repeat.contains(&name) {
                return Err(format!("duplicate option {name}"));
            }
            let entry = result.0.entry(key.clone()).or_default();
            if flags.contains(&name) {
                continue;
            }
            if !values.contains(&name) && !repeat.contains(&name) {
                return Err(format!("unknown option {name}"));
            }
            let value = iter
                .next()
                .filter(|v| !v.is_empty() && !v.starts_with("--"))
                .ok_or_else(|| format!("missing value for {name}"))?;
            entry.push(value.clone());
        }
        Ok(result)
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key)?.first().map(String::as_str)
    }
    pub fn required(&self, key: &str) -> Result<&str, String> {
        self.get(key).ok_or_else(|| format!("missing {key}"))
    }
    pub fn flag(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }
    pub fn all(&self, key: &str) -> Vec<&str> {
        self.0.get(key).into_iter().flatten().map(String::as_str).collect()
    }
}

/// Apply the repository's sentence extraction and rule engine to in-memory Markdown.
pub fn lint(file: &str, text: &str, rules: &Path, bench: &[String]) -> Result<fid_vocab::Report, String> {
    let rules = fid_vocab::claims::load_rules(rules, bench).map_err(|e| e.to_string())?;
    lint_with(file, text, &rules)
}

pub(crate) fn lint_with(file: &str, text: &str, rules: &fid_vocab::RuleSet) -> Result<fid_vocab::Report, String> {
    let ids = rules.rules.iter().map(|r| r.id.clone()).collect();
    let units = fid_vocab::claims::units_for_text(file, text, fid_vocab::claims::format_of(Path::new(file)), &ids)
        .map_err(|e| e.to_string())?;
    Ok(fid_vocab::lint(rules, &units))
}
