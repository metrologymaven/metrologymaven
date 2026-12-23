//! D-072: nothing in the product waits for a person. Who calls a command decides nothing but what the record says.
//!
//! Three ways to find what does not hold to it, each over everything there is, so that a new one cannot come in
//! unseen:
//!
//! 1. the definitions of all commands of the registry;
//! 2. one call of every wired command by a person, by a script and by an agent, with the same parameters: a refusal
//!    that only one of them gets is about who they are;
//! 3. every line of the shipped crates that compares the caller, or an author, with a person.
//!
//! What is left is in the lists below, each with its reason.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_registry::{is_reserved_command, CommandDef, Projection};
use fid_store::OpenMode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn name(d: &CommandDef) -> String {
    format!("{}@{}", d.id, d.major)
}

const PROGRAMS: &str = "of the programs, whose own work opens it";
const NOT_WIRED: &str = "nobody can call it yet, neither a person: whoever wires it has to open it";

/// The commands whose definition still says that they are for a person, or that an agent only asks for them.
const KEPT_BY_DEFINITION: &[(&str, &str)] = &[
    ("program.adopt_steps@1", PROGRAMS),
    ("program.answer_step@1", PROGRAMS),
    ("program.deprecate@1", PROGRAMS),
    ("program.release@1", PROGRAMS),
    ("report.enter_reading@1", NOT_WIRED),
    ("report.enter_series_reading@1", NOT_WIRED),
    ("report.void_reading@1", NOT_WIRED),
    ("script.adopt_version@1", PROGRAMS),
    ("script.deprecate@1", PROGRAMS),
    ("script.release@1", PROGRAMS),
    ("sign.set_profile@1", NOT_WIRED),
];

#[test]
fn no_other_definition_keeps_a_command_for_people() {
    let wired = Composition::workspace().unwrap().wired().unwrap();
    let mut found = Vec::new();
    for d in fid_compose::workspace_defs().unwrap() {
        let kept = d.human_only || d.mcp_projection == Projection::RequestOnly;
        // The two that stay closed (CONSTITUTION 3): the administrator's settings and a consent in one's own name.
        if is_reserved_command(&d.id, d.major) {
            assert!(d.human_only && d.mcp_projection == Projection::Never, "{}", name(&d));
        } else if kept {
            found.push(name(&d));
        }
    }
    found.sort();
    assert_eq!(found, KEPT_BY_DEFINITION.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    for (id, reason) in KEPT_BY_DEFINITION {
        assert_eq!(*reason == NOT_WIRED, !wired.contains(*id), "{id}: its reason is no longer true");
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Who {
    Person,
    Script,
    Agent,
}

fn open(base: &Path, who: Who) -> Track {
    let session = if who == Who::Person { confirming_host() } else { plain_host() };
    let mut h = match who {
        Who::Agent => {
            let program = Composition::workspace().unwrap();
            InProcessHost::with_agent(session, "Claude", roots("work", "export", base), program).unwrap()
        }
        _ => host(session, PortKind::Cli, roots("work", "export", base)),
    };
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut transport = h.into_transport();
    if who == Who::Person {
        transport.confirm_human().unwrap();
    }
    tracker(transport)
}

/// What came of a call: the outcome, and for a refusal its codes.
fn answer(t: &mut Track, command: &str, params: &CValue) -> String {
    let e = send(t, command, params.clone());
    let code = e.error.as_ref().map(|e| format!("{:?}", e.code)).unwrap_or_default();
    let of = |k| detail(&e, k).unwrap_or_default();
    format!("{:?} {code} {} {}", e.outcome, of("bus_code"), of("bus_reason"))
}

/// The commands whose handler refuses a script or an agent because they are no person.
const KEPT_BY_HANDLER: &[(&str, &str)] = &[
    ("program.adopt_steps@1", PROGRAMS),
    ("program.deprecate@1", PROGRAMS),
    ("program.open_draft@1", PROGRAMS),
    ("program.register@1", PROGRAMS),
    ("program.release@1", PROGRAMS),
    ("program.unregister@1", PROGRAMS),
    ("script.adopt_version@1", PROGRAMS),
    ("script.deprecate@1", PROGRAMS),
    ("script.open_draft@1", PROGRAMS),
    ("script.register@1", PROGRAMS),
    ("script.release@1", PROGRAMS),
    ("script.unregister@1", PROGRAMS),
];

/// The commands for which an MCP client has no tool: its session holds one project, a run writes them itself, or they
/// work on a catalogue outside of any project (`fid-registry-build/tests/surface_projection.rs` has the reasons). A
/// script has them.
const NOT_ON_MCP: &[&str] = &[
    "program.resume_batch@1",
    "program.run@1",
    "program.run_batch@1",
    "project.close_project@1",
    "project.create_project@1",
    "project.finalise_run@1",
    "project.list_projects@1",
    "project.record_batch_run@1",
    "project.save_project_as@1",
    "stats.query_results@1",
    "stats.register_catalog@1",
    "stats.reindex_catalog@1",
    "stats.save_query_catalog@1",
    "stats.unregister_catalog@1",
];

const WHO: [Who; 3] = [Who::Person, Who::Script, Who::Agent];

#[test]
fn every_command_answers_a_script_and_an_agent_as_it_answers_a_person() {
    let wired = Composition::workspace().unwrap().wired().unwrap();
    let bases = WHO.map(|_| {
        let base = temp_dir("who-may");
        new_project(&base);
        base
    });
    let mut sessions: [Track; 3] = std::array::from_fn(|i| open(&bases[i], WHO[i]));
    let mut found = BTreeMap::new();
    for d in fid_compose::workspace_defs().unwrap() {
        let id = name(&d);
        if !wired.contains(&id) {
            continue;
        }
        let params = smallest(&d.params_schema);
        let [person, script, agent] = sessions.each_mut().map(|t| answer(t, &id, &params));
        if script != person {
            found.insert((id.clone(), Who::Script), (person.clone(), script));
        }
        if agent != person {
            found.insert((id.clone(), Who::Agent), (person, agent));
        }
        // What opens or closes a project leaves the session another one.
        if d.id.starts_with("project.") {
            sessions.into_iter().for_each(drop);
            sessions = std::array::from_fn(|i| open(&bases[i], WHO[i]));
        }
    }
    let mut left: BTreeSet<&str> = BTreeSet::new();
    let mut unexpected = Vec::new();
    for ((id, who), (person, other)) in &found {
        let refused = other.contains("human_only");
        // On its own branch an agent has other work before it, and no tool for a few commands. Neither is about people.
        let absent = *who == Who::Agent && other.contains("unknown_command") && NOT_ON_MCP.contains(&id.as_str());
        let own_state = *who == Who::Agent && !other.contains("Policy") && !other.contains("unknown_command");
        if refused && KEPT_BY_HANDLER.iter().any(|(k, _)| k == id) {
            left.insert(id);
        } else if !absent && !own_state {
            unexpected.push(format!("{id} {who:?}: a person gets {person}, they get {other}"));
        }
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
    let listed: BTreeSet<&str> = KEPT_BY_HANDLER.iter().map(|(id, _)| *id).collect();
    assert_eq!(left, listed, "the list has to say what is still so");
    bases.iter().for_each(|base| std::fs::remove_dir_all(base).unwrap());
}

/// The kinds under which the code knows a person.
const PEOPLE: [&str; 6] = [
    "PrincipalKind::Human",
    "Principal::Human",
    "AuthorKind::Human",
    "Actor::Human",
    "ProvenanceState::Human",
    "Audience::Person",
];

/// Whether a line of code decides by whether somebody is a person, and does not only write the word down.
fn asks(line: &str) -> bool {
    let line = line.trim_start();
    let compares = PEOPLE.iter().any(|p| {
        ["== ", "!= ", "== fid_types::", "!= fid_types::", "Some(&"].iter().any(|op| line.contains(&format!("{op}{p}")))
            || line.contains(&format!("{p} => true"))
            || line.contains(&format!("{p} => {{}}"))
    });
    !line.starts_with("//")
        && (compares
            || ["PolicyReason::HumanOnly", "HUMAN_REQUIRED,", "is_person(", "is_human()"]
                .iter()
                .any(|w| line.contains(w)))
}

/// The crates that `fid` is made of: this one and every path dependency of it.
fn shipped() -> BTreeSet<String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let (mut all, mut next) = (BTreeSet::new(), vec!["fid-compose".to_owned(), "fid-mcp".into(), "fid-cli".into()]);
    while let Some(name) = next.pop() {
        if !all.insert(name.clone()) {
            continue;
        }
        let manifest = std::fs::read_to_string(crates.join(&name).join("Cargo.toml")).unwrap();
        let shipped = manifest.split("[dev-dependencies").next().unwrap();
        next.extend(
            shipped.split("path = \"../fid-").skip(1).map(|rest| format!("fid-{}", rest.split('"').next().unwrap())),
        );
    }
    all
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_place_that_asks_for_a_person_is_listed_with_its_reason() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let mut found = BTreeMap::new();
    for name in shipped() {
        let mut files = Vec::new();
        sources(&crates.join(&name).join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let code = text.split("#[cfg(test)]\nmod ").next().unwrap();
            let count = code.lines().filter(|l| asks(l)).count();
            if count > 0 {
                let file = file.strip_prefix(&crates).unwrap().to_str().unwrap().replace('\\', "/");
                found.insert(file, count);
            }
        }
    }
    let listed: BTreeMap<String, usize> = PLACES.iter().map(|(file, n, _)| ((*file).to_owned(), *n)).collect();
    let new: Vec<_> = found.iter().filter(|(f, n)| listed.get(*f) != Some(n)).collect();
    let gone: Vec<_> = listed.iter().filter(|(f, n)| found.get(*f) != Some(n)).collect();
    assert!(
        new.is_empty() && gone.is_empty(),
        "nothing waits for a person (D-072). Open the place, or list it with the reason.\nin the code: {new:?}\nlisted: {gone:?}"
    );
}

const STATE: &str = "what an agent or a script made is a proposal until somebody answers for it, they themselves too";
const EGRESS: &str = "sending data out of the computer: open under D-072, to be opened with that work";
const PATH: &str = "a path outside of the approved folders; anybody names a file by its folder";
const SERVICE: &str = "refuses a service, a device and the system, and nobody else";
const SCREEN: &str = "buttons of the app, whose session is that of the person in front of it; the commands are open";
const OF_PROGRAMS: &str = "programs and runs, which their own work opens";
const NOT_REACHED: &str = "no command of `fid` gets there yet: whoever wires it has to open it";

/// Every place that decides by whether somebody is a person: file, number of lines, and why that is right or still so.
#[rustfmt::skip]
const PLACES: &[(&str, usize, &str)] = &[
    ("fid-align/src/adopt.rs", 3, STATE),
    ("fid-align/src/element.rs", 1, STATE),
    ("fid-align/src/lineage.rs", 1, STATE),
    ("fid-bus/src/pipeline/egress.rs", 1, EGRESS),
    ("fid-bus/src/pipeline/jobs.rs", 1, "which jobs run first"),
    ("fid-bus/src/policy/class.rs", 3, "the two reserved commands, and what a service, a device or the system may do"),
    ("fid-bus/src/policy/egress.rs", 2, EGRESS),
    ("fid-bus/src/policy/fs.rs", 1, PATH),
    ("fid-bus/src/recorded_run.rs", 1, "to replay an entry as the one who made it"),
    ("fid-bus/src/route.rs", 1, SERVICE),
    ("fid-catalog/src/register.rs", 1, PATH),
    ("fid-cli/src/dispatch.rs", 1, "the settings of the administrator are not shown to a script"),
    ("fid-compose/src/compose/proof.rs", 1, PATH),
    ("fid-compose/src/host.rs", 2, PATH),
    ("fid-compose/src/uncertainty.rs", 1, "to pass on a refusal of the bus"),
    ("fid-dec/src/command.rs", 1, STATE),
    ("fid-dec/src/store.rs", 2, STATE),
    ("fid-gdt/src/chars/dprof/store.rs", 1, NOT_REACHED),
    ("fid-gdt/src/chars/interp.rs", 1, NOT_REACHED),
    ("fid-gdt/src/chars/spec/state.rs", 2, NOT_REACHED),
    ("fid-gdt/src/dmt_flow/state.rs", 5, NOT_REACHED),
    ("fid-gdt/src/dmt_flow/status/register.rs", 1, NOT_REACHED),
    ("fid-inbox/src/actions/chips.rs", 1, SCREEN),
    ("fid-inbox/src/actions/reject.rs", 1, SERVICE),
    ("fid-inbox/src/gates/lean.rs", 1, SCREEN),
    ("fid-inbox/src/gates/plan.rs", 1, SCREEN),
    ("fid-inbox/src/stale.rs", 1, SCREEN),
    ("fid-io-reg/src/env/export/conformance.rs", 1, "force_extension, which no command of `fid` has"),
    ("fid-io-reg/src/env/export/mod.rs", 3, "force_extension, which no command of `fid` has"),
    ("fid-io-reg/src/env/import/mod.rs", 1, PATH),
    ("fid-io-reg/src/limits.rs", 1, "a higher limit for a file, which no command of `fid` can ask for"),
    ("fid-journal-cmd/src/lib.rs", 1, SERVICE),
    ("fid-journal-cmd/src/promote.rs", 1, SERVICE),
    ("fid-mig/src/parallel/pair.rs", 1, NOT_REACHED),
    ("fid-mig/src/templ/adopt.rs", 1, "not to name the kind of an adopter who is a person, as before D-072"),
    ("fid-profile-cmd/src/lib.rs", 3, NOT_REACHED),
    ("fid-program-rec/src/adopt/command.rs", 1, OF_PROGRAMS),
    ("fid-program-rec/src/adopt/mod.rs", 4, OF_PROGRAMS),
    ("fid-program-rec/src/adopt/replay.rs", 1, OF_PROGRAMS),
    ("fid-program-rec/src/bus.rs", 7, OF_PROGRAMS),
    ("fid-program-rec/src/edit.rs", 2, OF_PROGRAMS),
    ("fid-program-rec/src/life/command.rs", 3, OF_PROGRAMS),
    ("fid-program-rec/src/life/replay.rs", 1, OF_PROGRAMS),
    ("fid-program-rec/src/state.rs", 1, OF_PROGRAMS),
    ("fid-qual/src/golden.rs", 2, NOT_REACHED),
    ("fid-registry/src/manifest.rs", 1, "which commands a list is for: a person sees also those without a tool"),
    ("fid-registry/src/query.rs", 1, "which commands a list is for: a person sees also those without a tool"),
    ("fid-report/src/balloon/auto_propose/adopt.rs", 1, NOT_REACHED),
    ("fid-report/src/balloon/entry/command.rs", 2, NOT_REACHED),
    ("fid-report/src/balloon/entry/series.rs", 1, NOT_REACHED),
    ("fid-report/src/bind/command.rs", 1, "a person does not write on the branch of an agent"),
    ("fid-run/src/exec/cmd.rs", 2, OF_PROGRAMS),
    ("fid-run/src/lib.rs", 1, OF_PROGRAMS),
    ("fid-run/src/prepare.rs", 1, OF_PROGRAMS),
    ("fid-shell/src/tree/problems.rs", 2, SCREEN),
    ("fid-store/src/privacy.rs", 2, "the two reserved commands"),
    ("fid-store/src/settings/commands.rs", 1, "the two reserved commands"),
    ("fid-surface/src/roots.rs", 2, "a path outside of the approved folders, and the two reserved commands"),
    ("fid-unc/src/model_bind/command.rs", 2, STATE),
    ("fid-unc/src/model_bind/event.rs", 4, STATE),
    ("fid-unc/src/propagate/attach.rs", 4, STATE),
    ("fid-unc/src/uec/command.rs", 1, STATE),
    ("fid-unc/src/uec/declare.rs", 2, STATE),
    ("fid-view/src/camera.rs", 2, "whose camera follows"),
];
