//! D-072: nothing in the product waits for a person. Who calls a command decides nothing but what the record says.
//!
//! Three ways to find what does not hold to it, each over everything there is, so that a new one cannot come in
//! unseen:
//!
//! 1. the definitions of all commands of the registry;
//! 2. one call of every wired command by a person, by a script and by an agent, with the same parameters: a refusal
//!    that only one of them gets is about who they are. The parameters are the smallest that are valid, so a check of
//!    the caller that comes after another refusal is not seen here;
//! 3. every line of the shipped crates that compares the caller, or an author, with a person or an agent, as far as
//!    a search for the usual forms finds it.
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
const PROFILE: &str =
    "decided on 2026-12-23 and not built: it opens to everybody when the entry and every later release say \
                       that a weaker profile came after a stronger one (TRUST.PROFILE.SELECT, Open questions)";
const RECORDING: &str = "it records the session of the person at the computer; its handler refuses everybody else";
const RELEASE: &str = "its definition still says so, and it keeps nobody out (REQ-UNC.RDL.FREEZE-004)";

/// The commands whose definition still says that they are for a person, or that an agent only asks for them.
const KEPT_BY_DEFINITION: &[(&str, &str)] = &[
    ("capture.start_recording@1", RECORDING),
    ("capture.stop_recording@1", RECORDING),
    ("program.adopt_steps@1", PROGRAMS),
    ("program.answer_step@1", PROGRAMS),
    ("program.deprecate@1", PROGRAMS),
    ("program.release@1", PROGRAMS),
    ("rdl.freeze_release@1", RELEASE),
    ("script.adopt_version@1", PROGRAMS),
    ("script.deprecate@1", PROGRAMS),
    ("script.release@1", PROGRAMS),
    ("sign.set_profile@1", PROFILE),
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
        assert!(wired.contains(*id), "{id}: nobody can call it, so {reason:?} is not true");
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Who {
    Person,
    Script,
    Agent,
    /// Somebody at the window of the app, who is a person by the word of the program.
    Window,
}

fn open(base: &Path, who: Who) -> Track {
    let session = if who == Who::Person { confirming_host() } else { plain_host() };
    let mut h = match who {
        Who::Agent => {
            let program = Composition::workspace().unwrap();
            InProcessHost::with_agent(session, "Claude", roots("work", "export", base), program).unwrap()
        }
        Who::Window => host(session, PortKind::Gui, roots("work", "export", base)),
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
    if of("bus_reason") == "invariant_violated" {
        println!("{command}: {e:?}");
    }
    format!("{:?} {code} {} {}", e.outcome, of("bus_code"), of("bus_reason"))
}

/// The commands whose handler refuses a script or an agent because they are no person.
const KEPT_BY_HANDLER: &[(&str, &str)] = &[
    ("capture.start_recording@1", RECORDING),
    ("capture.stop_recording@1", RECORDING),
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
    ("sign.set_profile@1", PROFILE),
];

/// The commands for which an MCP client has no tool: its session holds one project, a run writes them itself, or they
/// work on a catalogue outside of any project (`fid-registry-build/tests/surface_projection.rs` has the reasons). A
/// script has them.
const NOT_ON_MCP: &[&str] = &[
    "capture.attach_segment@1",
    "capture.attach_track_segment@1",
    "program.resume_batch@1",
    "program.run@1",
    "program.run_batch@1",
    "project.close_project@1",
    "project.create_project@1",
    "project.finalise_run@1",
    "project.list_projects@1",
    "project.record_batch_run@1",
    "project.save_project_as@1",
    "sign.set_profile@1",
    "stats.query_results@1",
    "stats.register_catalog@1",
    "stats.reindex_catalog@1",
    "stats.save_query_catalog@1",
    "stats.unregister_catalog@1",
];

/// The commands on branches, which find another state here: what the agent did is on a branch of its own, and `main`
/// of its project is empty. Each does what it does for a person in such a project.
const OWN_BRANCH: &[&str] = &[
    "journal.create_branch@1",
    "journal.diff_branch@1",
    "journal.promote_branch@1",
    "journal.promote_protected_branch@1",
    "journal.protect_branch@1",
    "journal.request_promote_branch@1",
    "journal.set_branch_coediting@1",
];

const WHO: [Who; 4] = [Who::Person, Who::Script, Who::Agent, Who::Window];

#[test]
fn every_command_answers_a_script_and_an_agent_as_it_answers_a_person() {
    let wired = Composition::workspace().unwrap().wired().unwrap();
    let bases = WHO.map(|_| {
        let base = temp_dir("who-may");
        new_project(&base);
        base
    });
    let mut sessions: [Track; 4] = std::array::from_fn(|i| open(&bases[i], WHO[i]));
    let mut found = BTreeMap::new();
    for d in fid_compose::workspace_defs().unwrap() {
        let id = name(&d);
        if !wired.contains(&id) {
            continue;
        }
        let params = smallest(&d.params_schema);
        let [person, script, agent, window] = sessions.each_mut().map(|t| answer(t, &id, &params));
        // It opens nothing that is closed to a script.
        if window != script {
            found.insert((id.clone(), Who::Window), (script.clone(), window));
        }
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
        let absent = *who == Who::Agent && other.contains("unknown_command") && NOT_ON_MCP.contains(&id.as_str());
        // The administrator's settings and a consent in one's own name stay closed to whoever is no confirmed person.
        let reserved = ["class_forbidden", "unknown_command"].iter().any(|why| other.contains(why))
            && id.split_once('@').is_some_and(|(name, _)| is_reserved_command(name, 1));
        let own_state = *who == Who::Agent && OWN_BRANCH.contains(&id.as_str());
        if refused && KEPT_BY_HANDLER.iter().any(|(k, _)| k == id) {
            left.insert(id);
        } else if !absent && !own_state && !reserved {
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

/// The kinds under which it knows an agent. What an agent alone is refused is as much about the caller.
const AGENTS: [&str; 4] = ["PrincipalKind::Agent", "Principal::Agent", "AuthorKind::Agent", "Actor::Agent"];

/// Whether a line of code decides by whether somebody is a person or an agent, and does not only write the word
/// down. By words, so a form that is not here gets past it: the second test looks at what the commands do.
fn asks(line: &str) -> bool {
    let line = line.trim_start();
    let decides = |kind: &str| {
        let forms = ["==", "!=", "matches!(", "let Actor::", "=> true", "=> {}", "=> return"];
        line.contains(kind) && forms.iter().any(|f| line.contains(f))
    };
    let refuses = ["PolicyReason::HumanOnly", "HUMAN_REQUIRED,", "is_person(", "is_human()", "\"human_only\").into()"];
    !line.starts_with("//")
        && (PEOPLE.iter().chain(&AGENTS).any(|k| decides(k)) || refuses.iter().any(|w| line.contains(w)))
}

/// The code of a file without its modules of tests, which may stand anywhere in it.
fn without_tests(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line == "#[cfg(test)]" && lines.peek().is_some_and(|l| l.starts_with("mod ") && l.ends_with('{')) {
            inside = true;
        }
        if !inside {
            out.push_str(line);
            out.push('\n');
        }
        inside &= line != "}";
    }
    out
}

/// The search finds the forms that there were before D-072.
#[test]
fn the_search_knows_the_forms_of_a_refusal() {
    for line in [
        "if AuthorKind::of(ctx.principal.kind()) != Some(AuthorKind::Human) {",
        "let Actor::Human { user } = actor else { return Err(\"adopter_not_human\".into()) };",
        "if !matches!(principal, FramePrincipal::Human { .. }) {",
        "if actor.kind != PrincipalKind::Human {",
        "return Err(bad(\"human_only\").into());",
        "match (kind == AuthorKind::Agent, is_agent_branch(branch)) {",
    ] {
        assert!(asks(line), "{line}");
    }
    assert!(!asks("fid_types::PrincipalKind::Human => PrincipalKind::Human,"));
    assert!(!asks("// if actor.kind != PrincipalKind::Human"));
    let code = without_tests("a\n#[cfg(test)]\nmod tests {\n    b\n}\nc\n");
    assert_eq!(code, "a\nc\n");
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
            let count = without_tests(&text).lines().filter(|l| asks(l)).count();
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
const BRANCH: &str = "an agent works on a branch of its own, and nobody else on it";
const NAMES: &str = "to name who it was";
const NAMED: &str = "the record names the kind of an author who is no person; nothing waits for anybody";
const SCREEN: &str = "buttons of the app, whose session is that of the person in front of it; the commands are open";
const OF_PROGRAMS: &str = "programs and runs, which their own work opens";
const NOT_REACHED: &str = "no command of `fid` gets there yet: whoever wires it has to open it";

/// Every place that decides by whether somebody is a person: file, number of lines, and why that is right or still so.
#[rustfmt::skip]
const PLACES: &[(&str, usize, &str)] = &[
    ("fid-accept/src/journey.rs", 1, "checks a map of steps that people wrote"),
    ("fid-align/src/adopt.rs", 3, STATE),
    ("fid-align/src/element.rs", 1, STATE),
    ("fid-align/src/lineage.rs", 1, STATE),
    ("fid-bus/src/pipeline/egress.rs", 1, EGRESS),
    ("fid-bus/src/pipeline/jobs.rs", 1, "which jobs run first"),
    ("fid-bus/src/pipeline/mod.rs", 7, BRANCH),
    ("fid-bus/src/policy/class.rs", 4, "the two reserved commands, and what a service, a device or the system may do"),
    ("fid-bus/src/policy/egress.rs", 2, EGRESS),
    ("fid-bus/src/policy/fs.rs", 3, "a path outside of the approved folders, and what an agent is told of a folder"),
    ("fid-bus/src/policy/projection.rs", 2, "an MCP client gets the commands that have a tool; motion, signing and the reserved ones have none"),
    ("fid-bus/src/principal.rs", 1, "the person at the window of the app is one by the word of the program: the rights of a script"),
    ("fid-bus/src/recorded_run.rs", 1, "to replay an entry as the one who made it"),
    ("fid-bus/src/route.rs", 6, BRANCH),
    ("fid-bus/src/validate/mod.rs", 1, "what an agent is told of a parameter that is wrong"),
    ("fid-catalog/src/register.rs", 1, PATH),
    ("fid-cli/src/dispatch.rs", 1, "the settings of the administrator are not shown to a script"),
    ("fid-compose/src/capture/session.rs", 3, RECORDING),
    ("fid-compose/src/compose.rs", 1, NAMES),
    ("fid-compose/src/compose/proof.rs", 1, PATH),
    ("fid-compose/src/compose/replay.rs", 1, "older versions named a script as an agent; this one does not"),
    ("fid-compose/src/host.rs", 2, PATH),
    ("fid-compose/src/inspection/align.rs", 1, NAMES),
    ("fid-compose/src/inspection/mod.rs", 1, "the catalogue of all projects of the user: a session of an agent has one project; a script has it"),
    ("fid-compose/src/lifecycle.rs", 1, "an agent does not take the write lock of a project on `main`; a script does, and an agent writes over `fid mcp`"),
    ("fid-compose/src/reads.rs", 1, "which commands a list is for: an agent sees those with a tool"),
    ("fid-compose/src/settings.rs", 3, "the two reserved commands; an agent changes the settings of its project only, and is not told where folders are"),
    ("fid-compose/src/uncertainty.rs", 2, "to pass on a refusal of the bus, and the branch of an agent"),
    ("fid-ctrl/src/exec.rs", 1, "the port of the control channel has to be that of an agent"),
    ("fid-dec/src/command.rs", 1, BRANCH),
    ("fid-dec/src/store.rs", 4, NAMED),
    ("fid-gdt/src/chars/dprof/store.rs", 1, NOT_REACHED),
    ("fid-gdt/src/chars/interp.rs", 1, NOT_REACHED),
    ("fid-gdt/src/chars/spec/state.rs", 2, NOT_REACHED),
    ("fid-gdt/src/dmt_flow/state.rs", 5, NOT_REACHED),
    ("fid-gdt/src/dmt_flow/status/register.rs", 1, NOT_REACHED),
    ("fid-geo-cmd/src/geometry.rs", 1, PATH),
    ("fid-geo-cmd/src/geometry/bus.rs", 1, BRANCH),
    ("fid-inbox/src/actions/chips.rs", 1, SCREEN),
    ("fid-inbox/src/actions/reject.rs", 2, SERVICE),
    ("fid-inbox/src/gates/lean.rs", 1, SCREEN),
    ("fid-inbox/src/gates/plan.rs", 1, SCREEN),
    ("fid-inbox/src/list.rs", 1, SERVICE),
    ("fid-inbox/src/stale.rs", 1, SCREEN),
    ("fid-io-reg/src/env/export/conformance.rs", 1, "force_extension, which no command of `fid` has"),
    ("fid-io-reg/src/env/export/mod.rs", 4, "force_extension, which no command of `fid` has"),
    ("fid-io-reg/src/env/import/mod.rs", 2, PATH),
    ("fid-io-reg/src/limits.rs", 1, "a higher limit for a file, which no command of `fid` can ask for"),
    ("fid-journal-cmd/src/lib.rs", 1, SERVICE),
    ("fid-journal-cmd/src/promote.rs", 1, SERVICE),
    ("fid-kunc/src/statement/mod.rs", 1, NAMED),
    ("fid-mcp/src/session/mod.rs", 1, "a session of MCP has to be that of an agent"),
    ("fid-mig/src/explain/cat.rs", 1, NAMES),
    ("fid-mig/src/parallel/pair.rs", 1, NOT_REACHED),
    ("fid-mig/src/templ/adopt.rs", 1, "not to name the kind of an adopter who is a person, as before D-072"),
    ("fid-profile-cmd/src/lib.rs", 3, PROFILE),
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
    ("fid-report/src/bind/command.rs", 2, "a person does not write on the branch of an agent"),
    ("fid-run/src/exec/cmd.rs", 2, OF_PROGRAMS),
    ("fid-run/src/lib.rs", 1, OF_PROGRAMS),
    ("fid-run/src/prepare.rs", 1, OF_PROGRAMS),
    ("fid-scan-cpt/src/lib.rs", 1, "which branch holds a result; on the bus everybody has the one of the call"),
    ("fid-shell/src/tree/problems.rs", 2, SCREEN),
    ("fid-store/src/privacy.rs", 2, "the two reserved commands"),
    ("fid-store/src/settings/commands.rs", 3, "the two reserved commands, and that an agent changes the settings of its project and not those of the user"),
    ("fid-surface/src/roots.rs", 2, "a path outside of the approved folders, and the two reserved commands"),
    ("fid-unc-inst/src/command.rs", 1, BRANCH),
    ("fid-unc/src/model_bind/event.rs", 2, NAMED),
    ("fid-unc/src/model_store/command.rs", 1, BRANCH),
    ("fid-unc/src/model_store/mod.rs", 1, NAMES),
    ("fid-unc/src/propagate/attach.rs", 1, NAMED),
    ("fid-unc/src/uec/declare.rs", 1, NAMED),
    ("fid-view/src/camera.rs", 3, "whose camera follows"),
    ("fid-view/src/hilite.rs", 1, NAMES),
];
