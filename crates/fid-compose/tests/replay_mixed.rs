//! CORE.RPL.EXEC.REPORT and CORE.JRN.UNDO.MOVE over projects that people, scripts and agents worked in, in any
//! order: each opens the project for one step, with promotions, undo and redo between them. A small model says
//! what `main` must hold after every step, and every branch of every such project must replay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest, CValue};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Who {
    Person,
    Script,
    Agent,
}

/// The program, which is put together once.
fn program() -> Composition {
    static PROGRAM: OnceLock<Composition> = OnceLock::new();
    PROGRAM.get_or_init(|| Composition::workspace().unwrap()).clone()
}

fn open(base: &Path, who: Who, mode: OpenMode) -> Track {
    let roots = roots("work", "export", base);
    let mut h = match who {
        Who::Agent => InProcessHost::with_agent(plain_host(), "Claude", roots, program()),
        Who::Script => InProcessHost::with_host(plain_host(), PortKind::Cli, roots, program()),
        Who::Person => InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, program()),
    }
    .unwrap();
    if who == Who::Person {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

/// A project that the program made, whose first entry says so.
fn project(base: &Path) {
    let h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    let params = obj(&[("target", s("root:work/p")), ("label", s("Housing"))]);
    let made = send(&mut tracker(h.into_transport()), "project.create_project@1", params);
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
}

fn reason(e: &Envelope) -> String {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    detail(e, "bus_reason").unwrap()
}

fn create(t: &mut Track, name: &str) {
    let at = |i: u32| CValue::Arr(vec![CValue::Num(0.01 * f64::from(i)), CValue::Num(0.0), CValue::Num(0.0)]);
    let points = CValue::Arr((0..3).map(at).collect());
    let made = send(t, "geo.create_point_set@1", obj(&[("name", s(name)), ("points", points)]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
}

/// Promotes `source` into main as the caller of `t`, bound to what is there now.
fn promote(t: &mut Track, source: &str) -> Envelope {
    let diff = send(t, "journal.diff_branch@1", obj(&[("source", s(source)), ("target", s("main"))]));
    let diff = diff.result.unwrap_or_else(|| panic!("{:?}", diff.error));
    let head = |side: &str| text_at(&diff, &[side, "head"]).map_or(CValue::Null, |h| s(&h));
    let params = [
        ("source", s(source)),
        ("target", s("main")),
        ("source_head", head("source")),
        ("target_head", head("target")),
        ("diff", s(&digest(&diff).unwrap().to_string())),
    ];
    send(t, "journal.promote_branch@1", obj(&params))
}

/// The names of the elements on main, as a reader of the project sees them.
fn names(base: &Path) -> BTreeSet<String> {
    let mut t = open(base, Who::Script, OpenMode::Read);
    let listed = send(&mut t, "project.list_elements@1", obj(&[]));
    let found = format!("{:?}", listed.result.unwrap_or_else(|| panic!("{:?}", listed.error)));
    found.split('"').filter(|w| w.starts_with("own-")).map(str::to_owned).collect()
}

/// A state of main in the model.
struct State {
    names: BTreeSet<String>,
    before: Option<usize>,
    /// The step at which main came here last.
    seen: usize,
}

/// What main must hold, by the words of the spec alone.
struct Main {
    states: Vec<State>,
    head: usize,
    step: usize,
}

impl Main {
    fn go(&mut self, to: usize) {
        self.head = to;
        self.step += 1;
        self.states[to].seen = self.step;
    }

    fn add(&mut self, new: &BTreeSet<String>) {
        let names = self.states[self.head].names.union(new).cloned().collect();
        self.states.push(State { names, before: Some(self.head), seen: 0 });
        self.go(self.states.len() - 1);
    }

    /// Whether `state` is the head of main or one that follows from it.
    fn is_before(&self, state: usize) -> bool {
        let mut at = Some(state);
        while let Some(state) = at {
            if state == self.head {
                return true;
            }
            at = self.states[state].before;
        }
        false
    }

    fn after(&self) -> Option<usize> {
        let follows = (0..self.states.len()).filter(|i| self.states[*i].before == Some(self.head));
        follows.max_by_key(|i| self.states[*i].seen)
    }
}

/// A branch of an agent: what it made, and the state of main that it began at.
struct Proposal {
    branch: String,
    names: BTreeSet<String>,
    at: usize,
}

/// Any number below `n`, the same ones in every run (xorshift64).
struct Any(u64);

impl Any {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Checks that each branch gives a report in which nothing differs, and that only promotions, whose inputs
/// nobody has checked yet (`replay_record.rs`), are not replayed.
fn replays(base: &Path, proposals: &[Proposal], done: &[String]) {
    let mut t = open(base, Who::Script, OpenMode::Read);
    let checked = send(&mut t, "journal.verify_chain@1", obj(&[])).result.unwrap();
    assert!(format!("{checked:?}").contains("\"ok\": Bool(true)"), "{checked:?}");
    for branch in proposals.iter().map(|p| p.branch.as_str()).chain(["main"]) {
        let e = send(&mut t, "journal.replay_exact@1", obj(&[("branch", s(branch))]));
        assert_eq!(e.outcome, Outcome::Computed, "{branch}: {:?}\n{done:#?}", e.error);
        let report = e.result.unwrap();
        let CValue::Obj(o) = &report else { panic!() };
        let CValue::Arr(entries) = &o["entries"] else { panic!() };
        assert!(!entries.is_empty(), "{branch}");
        for entry in entries {
            let said = text_at(entry, &["outcome"]).unwrap();
            let promotion = text_at(entry, &["command"]).as_deref() == Some("journal.promote_branch@1");
            let fine = if promotion { said == "NOT_REPLAYABLE" } else { said == "IDENTICAL" };
            assert!(fine, "{branch}: {entry:?}\n{done:#?}");
        }
    }
}

fn work(seed: u64, steps: usize) {
    let base = temp_dir(&format!("replay-mixed-{seed}"));
    project(&base);
    let mut any = Any(0x9e37_79b9_7f4a_7c15 ^ (seed << 32 | seed));
    let first = State { names: BTreeSet::new(), before: None, seen: 0 };
    let mut main = Main { states: vec![first], head: 0, step: 0 };
    let mut proposals: Vec<Proposal> = Vec::new();
    let mut done: Vec<String> = vec![format!("seed {seed}")];
    for step in 0..steps {
        let who = [Who::Person, Who::Script, Who::Agent][any.below(3)];
        let name = format!("own-{step}");
        let mut t = open(&base, who, OpenMode::Write);
        match (any.below(8), who) {
            // Somebody only looks. A person has confirmed that they are there, which is an entry.
            (0, _) => {
                let listed = send(&mut t, "project.list_elements@1", obj(&[]));
                assert_eq!(listed.outcome, Outcome::Computed, "{done:?}");
                done.push(format!("{who:?} looks"));
            }
            (1 | 2, Who::Person | Who::Script) => {
                let e = send(&mut t, "journal.undo@1", obj(&[]));
                done.push(format!("{who:?} undoes: {:?}", e.outcome));
                match main.states[main.head].before {
                    Some(before) => {
                        assert_eq!(e.outcome, Outcome::Committed, "{e:?}\n{done:#?}");
                        main.go(before);
                    }
                    // The entry that made the project is no work.
                    None => assert_eq!(e.outcome, Outcome::Failed, "{done:#?}"),
                }
            }
            (3, Who::Person | Who::Script) => {
                let e = send(&mut t, "journal.redo@1", obj(&[]));
                done.push(format!("{who:?} redoes: {:?}", e.outcome));
                match main.after() {
                    Some(after) => {
                        assert_eq!(e.outcome, Outcome::Committed, "{e:?}\n{done:#?}");
                        main.go(after);
                    }
                    None => assert_eq!(reason(&e), "nothing_to_redo", "{done:#?}"),
                }
            }
            (4 | 5, _) if !proposals.is_empty() => {
                let p = &proposals[proposals.len() - 1];
                let e = promote(&mut t, &p.branch);
                done.push(format!("{who:?} promotes {}: {:?}", p.branch, e.outcome));
                // Where main is on the way to what the branch began at, the promotion brings all from there on:
                // that is what the diff shows, also if somebody has undone it on main since.
                if e.outcome == Outcome::Committed {
                    assert!(main.is_before(p.at), "main has something that the branch lacks\n{done:#?}");
                    let brought = main.states[p.at].names.union(&p.names).cloned().collect();
                    main.add(&brought);
                } else {
                    assert!(!main.is_before(p.at), "{:?}\n{done:#?}", e.error);
                }
            }
            (_, Who::Agent) => {
                let mut made = BTreeSet::new();
                for part in 0..=any.below(2) {
                    let name = format!("{name}-{part}");
                    create(&mut t, &name);
                    made.insert(name);
                }
                if any.below(3) == 0 {
                    // Of its own work, the last one.
                    let e = send(&mut t, "journal.undo@1", obj(&[]));
                    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
                    if made.len() > 1 {
                        made.pop_last();
                    } else {
                        create(&mut t, &format!("{name}-again"));
                        made = BTreeSet::from([format!("{name}-again")]);
                    }
                }
                let headers = journal_headers(&base.join("p"));
                let branch = headers.iter().rev().find_map(|h| text_at(h, &["branch"]).filter(|b| b != "main"));
                let branch = branch.unwrap();
                done.push(format!("an agent makes {made:?} on {branch}"));
                proposals.push(Proposal { branch, names: made, at: main.head });
            }
            _ => {
                create(&mut t, &name);
                main.add(&BTreeSet::from([name]));
                done.push(format!("{who:?} makes an element"));
            }
        }
        drop(t);
        assert_eq!(names(&base), main.states[main.head].names, "{done:#?}");
    }
    replays(&base, &proposals, &done);
    std::fs::remove_dir_all(&base).unwrap();
}

/// The review of 422bbaa1a: the header of an agent's session is on main and its work is not, so the next entry
/// of main follows neither the last work nor the entry directly before it.
#[test]
fn main_replays_whoever_worked_between() {
    use Who::{Agent, Person, Script};
    let orders: [&[(Who, bool)]; 5] = [
        &[(Script, true), (Agent, true), (Script, true)],
        &[(Agent, true), (Script, true)],
        &[(Script, true), (Person, false), (Script, true)],
        &[(Script, true), (Agent, true), (Person, false), (Agent, false), (Script, true), (Script, true)],
        &[(Person, true), (Agent, true), (Agent, true), (Person, true), (Script, true)],
    ];
    for (i, order) in orders.iter().enumerate() {
        let base = temp_dir(&format!("replay-mixed-order-{i}"));
        project(&base);
        for (step, (who, works)) in order.iter().enumerate() {
            let mut t = open(&base, *who, OpenMode::Write);
            if *works {
                create(&mut t, &format!("own-{step}"));
            }
        }
        replays(&base, &[], &[format!("{order:?}")]);
        std::fs::remove_dir_all(&base).unwrap();
    }
}

#[test]
fn any_order_of_work_replays() {
    for seed in 1..=8 {
        work(seed, 14);
    }
}
