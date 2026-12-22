//! Every new parameter of a command comes with a description, so that `--help` can explain it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::help_gaps::{counts, gaps};
use std::collections::{BTreeMap, BTreeSet};

/// `ci/help-gaps.txt` has the number of parameters without one by domain. It may only go down.
#[test]
fn no_parameter_is_added_without_a_description() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let lines = gaps(&fid_canon::parse(&manifest.bytes).unwrap()).unwrap();
    let now = counts(&lines);
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/help-gaps.txt");
    let stored: BTreeMap<String, usize> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let (domain, n) = l.split_once(' ').unwrap();
            (domain.to_string(), n.parse().unwrap())
        })
        .collect();
    let mut wrong = String::new();
    for domain in now.keys().chain(stored.keys()).collect::<BTreeSet<_>>() {
        let get = |m: &BTreeMap<String, usize>| m.get(domain).copied().unwrap_or(0);
        let (is, was) = (get(&now), get(&stored));
        if is > was {
            let of = format!("{domain}.");
            let list: Vec<&str> = lines.iter().map(String::as_str).filter(|l| l.starts_with(&of)).collect();
            wrong.push_str(&format!(
                "{domain}: {is} parameters have no description, {was} were allowed. Give the new ones a `description`:\n  {}\n",
                list.join("\n  ")
            ));
        } else if is < was {
            let line = if is == 0 { "take its line out of".to_string() } else { format!("write `{domain} {is}` in") };
            wrong.push_str(&format!("{domain}: {is} instead of {was}, well done; {line} ci/help-gaps.txt\n"));
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}
