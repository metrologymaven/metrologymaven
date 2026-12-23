//! Every new parameter of a command comes with a description, and every new command with an example, so that `--help` can explain it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::help_gaps::{counts, gaps};
use std::collections::{BTreeMap, BTreeSet};

/// `ci/help-gaps.txt` has the number of parameters without one by domain, and of commands without an example.
/// They may only go down.
#[test]
fn no_parameter_is_added_without_a_description() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let lines = gaps(&fid_canon::parse(&manifest.bytes).unwrap()).unwrap();
    let now = counts(&lines);
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/help-gaps.txt");
    let stored: BTreeMap<String, [usize; 2]> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let [domain, a, b] = l.split(' ').collect::<Vec<_>>()[..] else { panic!("{l}") };
            (domain.to_string(), [a.parse().unwrap(), b.parse().unwrap()])
        })
        .collect();
    let mut wrong = String::new();
    for domain in now.keys().chain(stored.keys()).collect::<BTreeSet<_>>() {
        let get = |m: &BTreeMap<String, [usize; 2]>| m.get(domain).copied().unwrap_or_default();
        let (is, was) = (get(&now), get(&stored));
        let more: Vec<String> = [(0, "parameters have no `description`"), (1, "commands have no entry in `examples`")]
            .into_iter()
            .filter(|(i, _)| is[*i] > was[*i])
            .map(|(i, what)| format!("{domain}: {} {what}, {} were allowed", is[i], was[i]))
            .collect();
        if !more.is_empty() {
            let of = format!("{domain}.");
            let list: Vec<&str> = lines.iter().map(String::as_str).filter(|l| l.starts_with(&of)).collect();
            let more = more.join("\n");
            wrong.push_str(&format!("{more}. Give the new ones theirs:\n  {}\n", list.join("\n  ")));
        } else if is != was {
            let line = format!("{domain} {} {}", is[0], is[1]);
            let line = if is == [0, 0] { "take its line out of".into() } else { format!("write `{line}` in") };
            wrong.push_str(&format!("{domain}: fewer gaps than before, well done; {line} ci/help-gaps.txt\n"));
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}
