//! Release-suite admission (PLAT.HW.SUITE.DATA).
use crate::bench_schema::{Suite, MAX_BYTES};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Catalogue {
    policy: Policy,
    dataset: Vec<Entry>,
}
#[derive(Deserialize)]
struct Policy {
    redistributable: Vec<String>,
}
#[derive(Deserialize)]
struct Entry {
    id: String,
    sha256: String,
    licence: String,
    redistribution: String,
}

pub fn check_suite(suite: &Suite, bytes: &[u8], previous: Option<&Suite>) -> Result<u64, String> {
    if bytes.len() > MAX_BYTES {
        return Err("catalogue too large".into());
    }
    let catalogue: Catalogue =
        toml::from_str(std::str::from_utf8(bytes).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut entries = BTreeMap::new();
    for d in &catalogue.dataset {
        if entries.insert(&d.id, d).is_some() {
            return Err(format!("duplicate dataset {}", d.id));
        }
    }
    let mut total_s = 0u64;
    for w in &suite.workloads {
        let error = |reason: &str| format!("{reason} {{ workload: {} }}", w.id);
        if let Some(prev) = previous {
            let increased = semver::Version::parse(&suite.suite_version)
                .ok()
                .zip(semver::Version::parse(&prev.suite_version).ok())
                .is_some_and(|(next, old)| next.cmp_precedence(&old).is_gt());
            if !increased && prev.workloads.iter().any(|p| p.id == w.id && p.dataset.sha256 != w.dataset.sha256) {
                return Err(error("DigestChangedWithoutBump"));
            }
        }
        let d = entries.get(&w.dataset.id).ok_or_else(|| error("NotInCatalogue"))?;
        if format!("sha256:{}", d.sha256) != w.dataset.sha256.as_str() {
            return Err(error("DigestMismatch"));
        }
        if d.redistribution != "mirror" || !catalogue.policy.redistributable.contains(&d.licence) {
            return Err(error("NotRedistributable"));
        }
        total_s = total_s.checked_add(u64::from(w.repetitions) * u64::from(w.timeout_s)).ok_or("budget overflow")?;
    }
    if total_s > 900 {
        return Err(format!("OverBudget {{ total_s: {total_s} }}"));
    }
    Ok(total_s)
}
