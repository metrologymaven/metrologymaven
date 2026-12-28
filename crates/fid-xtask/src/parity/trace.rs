//! ECO.PARITY.TRACE. A passing leaf must supply both the command and the AC evidence.

mod tree;

use super::{digest, parse, valid_revision, Seed, Trace};
use fid_canon::{to_canonical_bytes, CValue};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use tree::Leaf;

type Results = BTreeMap<String, BTreeMap<String, bool>>;
type Object = BTreeMap<String, CValue>;

// One budget covers both trees, all seed matches (including exclusions) and
// the repeated evidence carried from a covering leaf into multiple rows.
pub(super) struct Budget {
    entries: usize,
    markdown: usize,
    items: usize,
    match_work: usize,
    references: usize,
    reference_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            entries: 100_000,
            markdown: fid_canon::MAX_INPUT_BYTES,
            items: 500_000,
            match_work: 256 * 1024 * 1024,
            references: 1_000_000,
            reference_bytes: fid_canon::MAX_INPUT_BYTES,
        }
    }
}

impl Budget {
    fn reference(&mut self, id: &str) -> Result<(), String> {
        self.references = self.references.checked_sub(1).ok_or("TRACE-TREE too many references")?;
        self.reference_bytes = self.reference_bytes.checked_sub(id.len()).ok_or("TRACE-TREE references too large")?;
        Ok(())
    }
}

fn rows(bytes: &[u8], key: &str, revision: Option<&str>) -> Result<Vec<CValue>, String> {
    let invalid = || format!("TRACE-INPUT expected {key} array");
    let CValue::Obj(mut root) = parse(bytes).map_err(|_| invalid())? else { return Err(invalid()) };
    // Minimal reports contain only results. When TESTRPT supplies a revision,
    // it must identify the same tree as --revision or the resolved git HEAD.
    if let (Some(expected), Some(actual)) = (revision, root.get("revision")) {
        if !matches!(actual, CValue::Str(s) if s == expected) {
            return Err("TRACE-INPUT test report revision does not match tree revision".into());
        }
    }
    let Some(CValue::Arr(items)) = root.remove(key) else { return Err(invalid()) };
    Ok(items)
}

fn field<'a>(row: &'a Object, key: &str) -> Result<&'a str, String> {
    match row.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() && s.len() <= 256 => Ok(s),
        _ => Err(format!("TRACE-INPUT invalid {key}")),
    }
}

fn commands(manifest: &[u8]) -> Result<BTreeSet<CommandId>, String> {
    let mut ids = BTreeSet::new();
    for row in rows(manifest, "commands", None)? {
        let CValue::Obj(command) = row else { return Err("TRACE-INPUT expected command object".into()) };
        let id = field(&command, "id")?;
        // Minimal traces use a wire ID. CORE.REG.MAN stores its name and major separately.
        let wire = if id.contains('@') {
            id.to_owned()
        } else {
            let Some(number @ CValue::Num(_)) = command.get("major") else {
                return Err("TRACE-INPUT missing command major".into());
            };
            let bytes = to_canonical_bytes(number).map_err(|_| "TRACE-INPUT bad command major")?;
            let major = std::str::from_utf8(&bytes).map_err(|_| "TRACE-INPUT bad command major")?;
            format!("{id}@{major}")
        };
        let id = CommandId::parse(&wire).map_err(|_| "TRACE-INPUT bad command ID")?;
        if !ids.insert(id) {
            return Err("TRACE-INPUT duplicate command".into());
        }
    }
    Ok(ids)
}

fn outcomes(tests: &[u8], revision: &str) -> Result<Results, String> {
    let mut results = Results::new();
    for row in rows(tests, "results", Some(revision))? {
        let CValue::Obj(result) = row else { return Err("TRACE-INPUT expected result object".into()) };
        let leaf = field(&result, "leaf")?;
        let ac = field(&result, "ac")?;
        if !tree::criterion(ac) {
            return Err("TRACE-INPUT invalid criterion".into());
        }
        let passed = match field(&result, "outcome")? {
            "pass" => true,
            "fail" => false,
            _ => return Err("TRACE-INPUT expected pass or fail".into()),
        };
        // ECO.CI.WF.TESTRPT-003 emits one row per test, even when multiple
        // tests exercise one criterion. Every one of those tests must pass.
        let leaf_results = results.entry(leaf.to_owned()).or_default();
        *leaf_results.entry(ac.to_owned()).or_insert(true) &= passed;
    }
    Ok(results)
}

fn revision(root: &Path, given: Option<&str>) -> Result<String, String> {
    let revision = match given {
        Some(s) => s.to_owned(),
        None => {
            let output = Command::new("git")
                .current_dir(root)
                .args(["rev-parse", "HEAD"])
                .output()
                .map_err(|_| "TRACE-TREE cannot run git rev-parse HEAD")?;
            if !output.status.success() {
                return Err("TRACE-TREE no git HEAD, supply --revision".into());
            }
            String::from_utf8(output.stdout).map_err(|_| "TRACE-TREE invalid git revision")?.trim().to_owned()
        }
    };
    if !valid_revision(&revision) {
        return Err("TRACE-INPUT invalid revision".into());
    }
    Ok(revision)
}

// Order is significant. Missing evidence never hides an observed failure, and only
// a fully evidenced command can override one. An empty AC section proves nothing.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Evidence {
    NoLeaf,
    NoCommand,
    Missing,
    Failed,
    Live,
}

fn evidence(leaf: &Leaf, available: &BTreeSet<CommandId>, results: &Results) -> Evidence {
    if leaf.commands.is_disjoint(available) {
        return Evidence::NoCommand;
    }
    let Some(outcomes) = results.get(&leaf.id) else { return Evidence::Missing };
    let mut complete = !leaf.criteria.is_empty();
    for ac in &leaf.criteria {
        match outcomes.get(ac) {
            Some(true) => {}
            Some(false) => return Evidence::Failed,
            None => complete = false,
        }
    }
    if complete {
        Evidence::Live
    } else {
        Evidence::Missing
    }
}

fn resolve(seed: &mut Seed, evaluated: &[(&Leaf, Evidence)], budget: &mut Budget) -> Result<(), String> {
    let mut best = Evidence::NoLeaf;
    let mut commands = BTreeSet::new();
    for &(leaf, evidence) in evaluated {
        if !tree::covered(&leaf.covers, &seed.id, budget)? {
            continue;
        }
        budget.reference(&leaf.id)?;
        seed.leaves.push(leaf.id.clone());
        // Charge even duplicates before insertion. STATUS needs unregistered
        // command IDs too, to attribute unbuilt rows.
        for id in &leaf.commands {
            budget.reference(id.as_str())?;
            commands.insert(id.as_str());
        }
        best = best.max(evidence);
    }
    seed.commands = commands.into_iter().map(str::to_owned).collect();
    if seed.state == "out-of-scope" {
        return Ok(());
    }
    let reason = match best {
        Evidence::NoLeaf => "NO-LEAF",
        Evidence::NoCommand => "NO-COMMAND",
        Evidence::Missing => "AC-MISSING",
        Evidence::Failed => "AC-FAIL",
        Evidence::Live => {
            seed.state = "live".into();
            return Ok(());
        }
    };
    seed.reason = Some(reason.into());
    Ok(())
}

pub(super) fn build(
    root: &Path,
    manifest: &[u8],
    tests: &[u8],
    given: Option<&str>,
    mut budget: Budget,
) -> Result<Trace, String> {
    let available = commands(manifest)?;
    let revision = revision(root, given)?;
    let results = outcomes(tests, &revision)?;
    let mut seeds = tree::seeds(root, &mut budget)?;
    let leaves = tree::leaves(root, &mut budget)?;
    // Evidence depends on the leaf alone, even for a wildcard covering every seed.
    let evaluated: Vec<_> = leaves.iter().map(|l| (l, evidence(l, &available, &results))).collect();
    for seed in &mut seeds {
        resolve(seed, &evaluated, &mut budget)?;
    }
    Ok(Trace { revision, manifest_sha256: digest(manifest), tests_sha256: digest(tests), seeds })
}

#[cfg(test)]
mod tests;
