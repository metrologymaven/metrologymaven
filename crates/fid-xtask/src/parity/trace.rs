//! ECO.PARITY.TRACE. A passing leaf must supply both the command and the AC evidence.

mod tree;
mod unwired;

use super::{digest, valid_revision, Seed, Trace};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use tree::Leaf;

type Results = BTreeMap<String, BTreeMap<String, bool>>;
type Object = BTreeMap<String, CValue>;

fn rows(bytes: &[u8], key: &str) -> Result<Vec<CValue>, String> {
    let invalid = || format!("TRACE-INPUT expected {key} array");
    let CValue::Obj(mut root) = parse(bytes).map_err(|_| invalid())? else { return Err(invalid()) };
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
    for row in rows(manifest, "commands")? {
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

fn outcomes(tests: &[u8]) -> Result<Results, String> {
    let mut results = Results::new();
    for row in rows(tests, "results")? {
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

fn resolve(seed: &mut Seed, leaves: &[Leaf], available: &BTreeSet<CommandId>, results: &Results) {
    let mut best = Evidence::NoLeaf;
    let mut commands = BTreeSet::new();
    let mut live = BTreeSet::new();
    for leaf in leaves.iter().filter(|leaf| leaf.covers.iter().any(|p| tree::matches(p, &seed.id))) {
        seed.leaves.push(leaf.id.clone());
        // STATUS also needs the unregistered command IDs, to attribute unbuilt rows.
        commands.extend(leaf.commands.iter().map(CommandId::as_str));
        let found = evidence(leaf, available, results);
        if found == Evidence::Live {
            live.extend(leaf.commands.intersection(available).map(CommandId::as_str));
        }
        best = best.max(found);
    }
    // Consumers print the commands of a live seed as usable. A seed is live when one of its
    // leaves is, so the commands of its other leaves, and any without a handler, are left out.
    let listed = if best == Evidence::Live && seed.state != "out-of-scope" { live } else { commands };
    seed.commands = listed.into_iter().map(str::to_owned).collect();
    if seed.state == "out-of-scope" {
        return;
    }
    let reason = match best {
        Evidence::NoLeaf => "NO-LEAF",
        Evidence::NoCommand => "NO-COMMAND",
        Evidence::Missing => "AC-MISSING",
        Evidence::Failed => "AC-FAIL",
        Evidence::Live => {
            seed.state = "live".into();
            return;
        }
    };
    seed.reason = Some(reason.into());
}

pub(super) fn build(root: &Path, manifest: &[u8], tests: &[u8], given: Option<&str>) -> Result<Trace, String> {
    let mut available = commands(manifest)?;
    // A registered command without a handler fails when it is called: it is not evidence.
    match unwired::read(root)? {
        Some(ids) => {
            for id in ids {
                available.remove(&id);
            }
        }
        None => eprintln!("TRACE-TREE no crates folder: commands without a handler count as usable"),
    }
    let results = outcomes(tests)?;
    let revision = revision(root, given)?;
    let mut seeds = tree::seeds(root)?;
    let leaves = tree::leaves(root)?;
    for seed in &mut seeds {
        resolve(seed, &leaves, &available, &results);
    }
    Ok(Trace { revision, manifest_sha256: digest(manifest), tests_sha256: digest(tests), seeds })
}

#[cfg(test)]
mod tests;
