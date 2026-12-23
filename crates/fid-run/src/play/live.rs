//! What the screen beside a running program is told (spec node `AUTO.RUN.PLAY.STATE`).
//!
//! A run has the project's one port until it ends, so a screen can ask nothing meanwhile. Everything it
//! has to show comes as a [`Live`] through [`crate::RunHost::show`]. Each is a value of its own that can
//! be sent to another thread; the run does not wait for whoever receives it.
//!
//! In order: for a batch, [`Live::Batch`] at its start and whenever a row changes. For each run
//! [`Live::Run`], then [`Live::Step`] and [`Live::Done`] for each step, then [`Live::Ended`], also when an
//! error of the project ends it without an outcome. A loop starts before its steps and is done after them. A
//! step has no `Done` if the run was cancelled while it waited for a person, or if a `return` or a jump
//! left the loop: whatever is still open is over with the next `Step` outside it, or with `Ended`.
//!
//! **Pause and cancel** ([`super::control::RunControl`]) act before the next step: the one that runs is
//! finished first. A cancelled run keeps the entries of its steps in its stage. No run can be continued
//! and no step repeated; the part starts again as a new run. `program.resume_batch@1` does that for a row
//! of a batch.
//!
//! **What comes next** ([`Ahead`]) is read from the program. A step is marked if it may be left out: it is
//! inside an `if` or a loop, or after a `return` that is. After a jump, and at the end of a subroutine,
//! nothing is said: the list is shorter and [`Person`] is `Unknown`, never a guess. [`Person::OneOf`] names
//! every step that can be the next one to ask a person, so before one of them starts nobody is needed.
//!
//! Nothing here says how long a step usually takes: the journal keeps no times that a run could read.

use super::said::Said;
use super::state::{remarks, standing, INTERRUPTED};
use crate::batch::{Batch, Entry, Runs, State};
use crate::record::RunRecord;
use fid_canon::CValue;
use fid_program::edit::views::step_title;
use fid_program::refs::given_name;
use fid_program::{Arg, Program, Step, StepKind, Uuid7};
use fid_registry::{CommandRef, Manifest};
use fid_types::{Digest, SideEffect};
use std::collections::BTreeMap;
use std::sync::Arc;

/// One thing to show.
#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    Batch(BatchNow),
    /// A run is about to send its first step.
    Run(Arc<RunInfo>),
    /// A step starts.
    Step(StepNow),
    /// A step has ended, or was not let begin.
    Done(StepDone),
    /// The run has ended and its outcome is written.
    Ended(RunClosed),
}

/// Every row of a batch as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchNow {
    pub batch_id: Uuid7,
    /// The row that runs now, from 1.
    pub current: Option<usize>,
    /// The error of the project that ended the batch before its rows did. It can be resumed.
    pub broken: Option<Said>,
    pub rows: Vec<RowNow>,
}

/// One row of a batch.
#[derive(Debug, Clone, PartialEq)]
pub struct RowNow {
    /// From 1.
    pub row: usize,
    pub serial: Option<String>,
    pub state: State,
    pub run_id: Option<Uuid7>,
    /// Why it failed or was cancelled.
    pub why: Option<Said>,
    /// What a person has to know of it all the same, also if it succeeded: that the run cannot be compared,
    /// or read files that the program does not name.
    pub remarks: Vec<String>,
}

/// The sentences of [`remarks`].
fn told(steps_missing: Option<&str>, unrecorded_files: usize) -> Vec<String> {
    remarks(steps_missing, unrecorded_files).into_iter().map(|(_, text)| text).collect()
}

impl BatchNow {
    /// The batch as the journal has it, before a row of it runs in this process. A row whose run was cut
    /// off with its process has failed; it stays so until it is run again.
    pub fn new(batch: &Batch, entries: &[Entry], runs: &Runs) -> BatchNow {
        let row = |e: &Entry| {
            let run = e.run_id.and_then(|r| runs.get(&r));
            let (state, why) = match (e.state, &e.error, run) {
                (State::Running, ..) => (State::Failed, Some(super::said::said(INTERRUPTED, &CValue::Null))),
                (state, Some(error), _) => (state, Some(noted(error))),
                (state, None, Some(run)) => (state, standing(run, true).why),
                (state, None, None) => (state, None),
            };
            RowNow {
                row: e.index.saturating_add(1),
                serial: batch.bindings.get(e.index).and_then(|b| b.serial.clone()),
                state,
                run_id: e.run_id,
                why,
                remarks: run.map(|r| told(r.steps_missing(), r.unrecorded().len())).unwrap_or_default(),
            }
        };
        BatchNow { batch_id: batch.id, current: None, broken: None, rows: entries.iter().map(row).collect() }
    }

    /// The rows that an earlier call left out are to be run now.
    pub fn resumed(&mut self) {
        self.rows.iter_mut().filter(|r| r.state == State::NotRun).for_each(|r| r.state = State::Pending);
    }

    /// Notes what became of row `row`, from 1.
    pub fn set(&mut self, row: usize, state: State, run_id: Option<Uuid7>, why: Option<Said>) {
        self.current = (state == State::Running).then_some(row);
        if let Some(r) = self.rows.iter_mut().find(|r| r.row == row) {
            (r.state, r.run_id, r.why) = (state, run_id, why);
            r.remarks.clear();
        }
    }

    /// Adds what a person has to know of the run of row `row` besides its state.
    pub fn remark(&mut self, row: usize, out: &crate::RunOutcome) {
        if let Some(r) = self.rows.iter_mut().find(|r| r.row == row) {
            r.remarks = told(out.steps_missing.as_deref(), out.unrecorded_files.len());
        }
    }

    /// An error of the project ends the batch: no row runs any more.
    pub fn broke(&mut self, why: Said) {
        if let Some(row) = self.current {
            let run = self.rows.iter().find(|r| r.row == row).and_then(|r| r.run_id);
            self.set(row, State::Failed, run, Some(why.clone()));
        }
        self.broken = Some(why);
    }

    /// A failed row stopped the batch: the rows that did not begin are left out.
    pub fn leave_out(&mut self) {
        self.current = None;
        self.rows.iter_mut().filter(|r| r.state == State::Pending).for_each(|r| r.state = State::NotRun);
    }
}

/// Why a row did not start, as the batch noted it: `<code>/<reason>: <text>` or `<code>: <text>`.
pub fn noted(error: &str) -> Said {
    let message = |t: &str| CValue::Obj(BTreeMap::from([("message".to_owned(), CValue::Str(t.to_owned()))]));
    match error.split_once(": ") {
        Some((code, rest)) => super::said::said(code, &message(rest)),
        None => super::said::said(error, &CValue::Null),
    }
}

/// The place of a run in its batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchPlace {
    pub batch_id: Uuid7,
    /// From 1.
    pub row: usize,
    pub count: usize,
}

/// Which run it is.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInfo {
    pub run_id: Uuid7,
    /// The stage that holds its results.
    pub stage: String,
    pub program_id: Uuid7,
    pub program_digest: Digest,
    /// `None` for a draft.
    pub program_version: Option<u32>,
    /// The author's title, untrusted text.
    pub title: Option<String>,
    pub serial: Option<String>,
    pub variant: Option<String>,
    /// A trial: its results stand for no part.
    pub trial: bool,
    /// The files of the part: parameter and handle.
    pub files: Vec<(String, String)>,
    pub batch: Option<BatchPlace>,
    /// Every step in the order of the document, the one with [`PlanStep::index`] 1 first.
    pub steps: Vec<PlanStep>,
}

impl RunInfo {
    pub(crate) fn new(
        record: &RunRecord,
        stage: &str,
        batch: Option<BatchPlace>,
        program: &Program,
        manifest: &Manifest,
    ) -> RunInfo {
        let title = match program.meta.get("title") {
            Some(CValue::Str(t)) => Some(t.clone()),
            _ => None,
        };
        RunInfo {
            run_id: record.run_id(),
            stage: stage.to_owned(),
            program_id: record.program_id(),
            program_digest: record.program_digest(),
            program_version: record.program_version(),
            title,
            serial: record.serial().map(str::to_owned),
            variant: record.variant().map(str::to_owned),
            trial: record.trial(),
            files: record.inputs().iter().map(|(k, i)| (k.clone(), i.handle.clone())).collect(),
            batch,
            steps: plan_steps(program, manifest),
        }
    }
}

/// One step of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    /// 1-based, in the order of the document: `main`, then the subroutines.
    pub index: usize,
    pub step: Uuid7,
    /// The kind of the step, as the program writes it.
    pub kind: &'static str,
    /// `name@major` of a command.
    pub command: Option<String>,
    /// The title of the command in the registry, or a fixed name of the kind.
    pub title: String,
    /// What the author wrote for this step: the prompt, the text of a comment, or the name it gives to
    /// what it makes. Untrusted text, at most [`MAX_AUTHORED`] characters.
    pub text: Option<String>,
    /// The `##` heading it stands under. Untrusted text, cut in the same way.
    pub group: Option<Arc<str>>,
    /// It asks a person.
    pub person: bool,
    /// The author's warning of an operator step. Untrusted text, whole.
    pub warning: Option<String>,
    /// It moves a machine. The program has no words of its own for that: the author warns in the operator
    /// step before it.
    pub moves: bool,
}

/// The most characters of an author's text in a [`PlanStep`]. The step that asks has its whole prompt.
pub const MAX_AUTHORED: usize = 500;

fn cut(text: &str) -> String {
    text.chars().take(MAX_AUTHORED).collect()
}

/// The steps of `program` in document order.
pub fn plan_steps(program: &Program, manifest: &Manifest) -> Vec<PlanStep> {
    let mut out = Vec::new();
    list(&program.main, None, manifest, &mut out);
    for sub in &program.subroutines {
        list(&sub.body, None, manifest, &mut out);
    }
    out
}

fn list(steps: &[Step], group: Option<&Arc<str>>, manifest: &Manifest, out: &mut Vec<PlanStep>) {
    let mut group = group.cloned();
    for step in steps {
        let (mut command, mut text, mut warning, mut moves) = (None, None, None, false);
        match &step.kind {
            StepKind::Comment { text: t } => {
                if t.starts_with("##") {
                    group = Some(cut(t.trim_start_matches('#').trim()).into());
                }
                text = Some(cut(t));
            }
            StepKind::Operator { descriptor } => {
                text = crate::bus::text(descriptor.get("prompt")).map(cut);
                warning = crate::bus::text(descriptor.get("warning")).map(str::to_owned);
            }
            StepKind::Invoke { command: c, major, args, .. } => {
                let def = manifest.commands.get(&CommandRef { id: c.clone(), major: *major });
                moves = def.is_some_and(|d| d.side_effect == SideEffect::M1);
                command = Some(format!("{c}@{major}"));
                text = args.iter().find_map(|(k, a)| match a {
                    Arg::Literal(v) => given_name(c, k, v).map(|n| cut(&n.1)),
                    Arg::Expr(_) => None,
                });
            }
            _ => {}
        }
        out.push(PlanStep {
            index: out.len().saturating_add(1),
            step: step.step_id,
            kind: step.kind.as_str(),
            command,
            title: step_title(&step.kind, manifest),
            text,
            group: group.clone(),
            warning,
            person: matches!(step.kind, StepKind::Operator { .. }),
            moves,
        });
        match &step.kind {
            StepKind::If { branches, else_body } => {
                branches.iter().for_each(|b| list(&b.body, group.as_ref(), manifest, out));
                list(else_body, group.as_ref(), manifest, out);
            }
            StepKind::Loop { body, .. } => list(body, group.as_ref(), manifest, out),
            _ => {}
        }
    }
}

/// A step starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepNow {
    /// [`PlanStep::index`].
    pub index: usize,
    /// The passes of the loops around it, outermost first; empty outside a loop.
    pub iteration: Vec<u32>,
    pub ahead: Ahead,
}

/// What comes after a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ahead {
    /// The next commands and operator steps, at most [`SHOWN`].
    pub next: Vec<Next>,
    pub person: Person,
}

/// A step that comes, or may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    /// [`PlanStep::index`].
    pub index: usize,
    /// It may be left out.
    pub maybe: bool,
}

/// When a person is needed again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Person {
    /// The next step that asks a person is one of `steps` ([`PlanStep::index`]), in the order in which they
    /// can come. `surely`: one of them does come; else it may be that nobody is needed any more.
    OneOf { steps: Vec<usize>, surely: bool },
    /// No step until the end of the run asks a person.
    Never,
    /// The order of the steps depends on a jump or on who called the subroutine, or more than
    /// [`MOST_ASKING`] steps can be the next one.
    Unknown,
}

/// The most steps of [`Ahead::next`].
pub const SHOWN: usize = 3;
/// The most steps of [`Person::OneOf`].
pub const MOST_ASKING: usize = 8;

/// How a list of steps ends.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// It goes on with what follows the list.
    On,
    /// At a `return`.
    Out,
    /// At a jump.
    Lost,
}

/// The commands and operator steps of a list.
#[derive(Clone)]
struct Sum {
    next: Vec<Next>,
    /// The steps that can be the first to ask, at most one more than [`MOST_ASKING`].
    asking: Vec<usize>,
    /// The last of `asking` comes if the list does.
    surely: bool,
    /// A `return` may leave before the end.
    leaves: bool,
    way: Way,
}

impl Sum {
    fn end(way: Way) -> Sum {
        Sum { next: Vec::new(), asking: Vec::new(), surely: false, leaves: false, way }
    }

    /// This, then `rest`.
    fn then(mut self, rest: &Sum) -> Sum {
        if self.way != Way::On {
            return self;
        }
        let room = SHOWN.saturating_sub(self.next.len());
        let maybe = |n: &Next| Next { maybe: n.maybe || self.leaves, ..*n };
        self.next.extend(rest.next.iter().take(room).map(maybe).collect::<Vec<_>>());
        if !self.surely {
            let room = MOST_ASKING.saturating_add(1).saturating_sub(self.asking.len());
            let new: Vec<usize> = rest.asking.iter().filter(|i| !self.asking.contains(i)).take(room).copied().collect();
            self.asking.extend(new);
            self.surely = rest.surely && !self.leaves;
        }
        self.leaves |= rest.leaves;
        self.way = rest.way;
        self
    }

    /// The same where it may be left out, a `return` in it too.
    fn maybe(mut self) -> Sum {
        self.next.iter_mut().for_each(|n| n.maybe = true);
        self.surely = false;
        if self.way == Way::Out {
            self.way = Way::On;
            self.leaves = true;
        }
        self
    }

    fn ahead(&self) -> Ahead {
        let person = match self.way {
            _ if self.asking.len() > MOST_ASKING => Person::Unknown,
            _ if self.surely => Person::OneOf { steps: self.asking.clone(), surely: true },
            Way::Lost => Person::Unknown,
            _ if self.asking.is_empty() => Person::Never,
            _ => Person::OneOf { steps: self.asking.clone(), surely: false },
        };
        Ahead { next: self.next.clone(), person }
    }
}

/// What comes after each step of a program.
#[derive(Default)]
pub(crate) struct Route {
    after: BTreeMap<Uuid7, Ahead>,
}

struct Walk<'a> {
    program: &'a Program,
    index: &'a BTreeMap<Uuid7, usize>,
    /// The sum of each list of steps, by its first step.
    sums: BTreeMap<Uuid7, Sum>,
    /// The subroutines whose sum is being made.
    open: Vec<&'a str>,
    after: BTreeMap<Uuid7, Ahead>,
}

impl Route {
    pub(crate) fn new(program: &Program, index: &BTreeMap<Uuid7, usize>) -> Route {
        let mut w = Walk { program, index, sums: BTreeMap::new(), open: Vec::new(), after: BTreeMap::new() };
        w.note(&program.main, &Sum::end(Way::Out));
        for sub in &program.subroutines {
            w.note(&sub.body, &Sum::end(Way::Lost));
        }
        Route { after: w.after }
    }

    pub(crate) fn after(&self, step: &Uuid7) -> Ahead {
        self.after.get(step).cloned().unwrap_or(Ahead { next: Vec::new(), person: Person::Unknown })
    }
}

impl<'a> Walk<'a> {
    /// The sum of `steps`, made once.
    fn sum(&mut self, steps: &'a [Step]) -> Sum {
        let Some(first) = steps.first().map(|s| s.step_id) else { return Sum::end(Way::On) };
        if let Some(known) = self.sums.get(&first) {
            return known.clone();
        }
        let mut sum = Sum::end(Way::On);
        for step in steps.iter().rev() {
            sum = self.one(step).then(&sum);
        }
        self.sums.insert(first, sum.clone());
        sum
    }

    /// The sum of one step.
    fn one(&mut self, step: &'a Step) -> Sum {
        let index = self.index.get(&step.step_id).copied();
        match &step.kind {
            StepKind::Invoke { .. } | StepKind::Operator { .. } => {
                let asks = matches!(step.kind, StepKind::Operator { .. });
                Sum {
                    next: index.map(|index| Next { index, maybe: false }).into_iter().collect(),
                    asking: index.filter(|_| asks).into_iter().collect(),
                    surely: asks,
                    ..Sum::end(Way::On)
                }
            }
            StepKind::If { branches, else_body } => {
                let mut sum = Sum::end(Way::On);
                for body in branches.iter().map(|b| &b.body).chain([else_body]) {
                    sum = sum.then(&self.sum(body).maybe());
                }
                sum
            }
            StepKind::Loop { body, .. } => self.sum(body).maybe(),
            StepKind::Call { subroutine, .. } => {
                let sub = self.program.subroutines.iter().find(|s| s.name == *subroutine);
                let Some(sub) = sub.filter(|s| !self.open.contains(&s.name.as_str())) else {
                    return Sum::end(Way::Lost);
                };
                self.open.push(&sub.name);
                let mut sum = self.sum(&sub.body);
                self.open.pop();
                // A `return` in it leads back here.
                sum.leaves = false;
                if sum.way == Way::Out {
                    sum.way = Way::On;
                }
                sum
            }
            StepKind::Return { .. } => Sum::end(Way::Out),
            StepKind::Jump { .. } => Sum::end(Way::Lost),
            StepKind::Assign { .. } | StepKind::Label { .. } | StepKind::Comment { .. } => Sum::end(Way::On),
        }
    }

    /// Notes what comes after each step of `steps`, which `rest` follows.
    fn note(&mut self, steps: &'a [Step], rest: &Sum) {
        let mut after = rest.clone();
        for step in steps.iter().rev() {
            match &step.kind {
                StepKind::If { branches, else_body } => {
                    branches.iter().for_each(|b| self.note(&b.body, &after));
                    self.note(else_body, &after);
                }
                StepKind::Loop { body, .. } => {
                    let again = self.sum(body).maybe().then(&after);
                    self.note(body, &again);
                }
                _ => {}
            }
            // Of the step itself: what is in it, then what follows it.
            let inside = match &step.kind {
                StepKind::Invoke { .. } | StepKind::Operator { .. } => Sum::end(Way::On),
                _ => self.one(step),
            };
            let seen = inside.then(&after);
            self.after.insert(step.step_id, seen.ahead());
            after = self.one(step).then(&after);
        }
    }
}

/// A step has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepDone {
    /// [`PlanStep::index`].
    pub index: usize,
    /// [`StepNow::iteration`].
    pub iteration: Vec<u32>,
    /// The entry it wrote in the journal, also if it then failed.
    pub entry: Option<Digest>,
    /// Why the run stopped here.
    pub failed: Option<Said>,
}

/// The run has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunClosed {
    pub run_id: Uuid7,
    /// `Pending` if an error of the project kept the outcome from being written.
    pub outcome: crate::record::Outcome,
    pub steps_run: usize,
    /// The step it failed at.
    pub failed_index: Option<usize>,
    /// Why it did not succeed; `None` only for a run that did.
    pub why: Option<Said>,
    /// Why the run cannot be compared with another, if that is so.
    pub steps_missing: Option<String>,
    /// How many files its steps read that the program does not name.
    pub unrecorded_files: usize,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest::from_json(include_bytes!("../../../../fixtures/manifest/prog-demo.json")).unwrap()
    }

    fn id(n: usize) -> String {
        format!("0190d000-0000-7000-8000-{n:012}")
    }

    /// `main` and one subroutine `s`, in the short form of [`step`].
    fn program(main: &str, sub: &str) -> Program {
        let text = format!(
            r#"{{"format":"fid-program","format_version":1,"main":[{main}],"meta":{{"title":"T"}},"params":[],"program_id":"{}","subroutines":[{{"body":[{sub}],"name":"s","params":[]}}],"variables":[]}}"#,
            id(999)
        );
        let value = fid_canon::parse(text.as_bytes()).unwrap();
        Program::parse(&fid_canon::to_canonical_bytes(&value).unwrap()).unwrap()
    }

    fn act(n: usize) -> String {
        format!(r#"{{"kind":"invoke","step_id":"{}","command":"demo.go","major":1,"args":{{}}}}"#, id(n))
    }

    fn ask(n: usize) -> String {
        let d = r#"{"format":"operator-v1","prompt":"Turn it.","warning":"It is hot.","fields":[]}"#;
        format!(r#"{{"kind":"operator","step_id":"{}","descriptor":{d}}}"#, id(n))
    }

    fn other(n: usize, rest: &str) -> String {
        format!(r#"{{"step_id":"{}",{rest}}}"#, id(n))
    }

    /// What comes after each step, by its index: the next ones, with `?` for one that may be left out.
    fn ahead(p: &Program) -> Vec<(String, Person)> {
        let steps = plan_steps(p, &manifest());
        let route = Route::new(p, &steps.iter().map(|s| (s.step, s.index)).collect());
        let show = |n: &Next| format!("{}{}", n.index, if n.maybe { "?" } else { "" });
        let one = |s: &PlanStep| {
            let a = route.after(&s.step);
            (a.next.iter().map(show).collect::<Vec<_>>().join(" "), a.person)
        };
        steps.iter().map(one).collect()
    }

    /// The steps that can ask next, the last of which surely comes.
    fn sure(steps: &[usize]) -> Person {
        Person::OneOf { steps: steps.to_vec(), surely: true }
    }

    /// The steps that can ask next, if one does.
    fn perhaps(steps: &[usize]) -> Person {
        Person::OneOf { steps: steps.to_vec(), surely: false }
    }

    fn row(next: &str, person: Person) -> (String, Person) {
        (next.to_owned(), person)
    }

    #[test]
    fn what_comes_next_leaves_out_what_does_nothing() {
        let note = other(2, "\"kind\":\"comment\",\"text\":\"## Datum\"");
        let main = [act(1), note, act(3), act(4), act(5), ask(6)].join(",");
        let p = program(&main, "");
        let want = [
            row("3 4 5", sure(&[6])),
            row("3 4 5", sure(&[6])),
            row("4 5 6", sure(&[6])),
            row("5 6", sure(&[6])),
            row("6", sure(&[6])),
            row("", Person::Never),
        ];
        assert_eq!(ahead(&p), want);
        let steps = plan_steps(&p, &manifest());
        assert_eq!(steps[0].group, None);
        assert!(steps[1..].iter().all(|s| s.group.as_deref() == Some("Datum")));
        assert_eq!((steps[5].warning.as_deref(), steps[4].warning.as_deref()), (Some("It is hot."), None));
        assert_eq!((steps[5].text.as_deref(), steps[5].person, steps[4].person), (Some("Turn it."), true, false));
    }

    #[test]
    fn a_step_in_a_loop_may_come_again() {
        let body = [act(2), ask(3)].join(",");
        let lp = format!(r#""kind":"loop","mode":"while","cond":"true","max_iterations":5,"body":[{body}]"#);
        let p = program(&[other(1, &lp), act(4)].join(","), "");
        let want = [
            row("2? 3? 4", perhaps(&[3])),
            row("3 2? 3?", sure(&[3])),
            row("2? 3? 4", perhaps(&[3])),
            row("", Person::Never),
        ];
        assert_eq!(ahead(&p), want);
    }

    #[test]
    fn a_branch_does_not_announce_the_other_one() {
        let iff = format!(
            r#""kind":"if","branches":[{{"cond":"true","body":[{}]}}],"else_body":[{}]"#,
            act(2),
            [ask(3), other(4, r#""kind":"return""#)].join(",")
        );
        let p = program(&[other(1, &iff), act(5)].join(","), "");
        let want = [
            row("2? 3? 5?", perhaps(&[3])),
            row("5", Person::Never),
            row("", Person::Never),
            row("", Person::Never),
            row("", Person::Never),
        ];
        assert_eq!(ahead(&p), want);
    }

    #[test]
    fn a_jump_and_the_end_of_a_subroutine_say_nothing() {
        let call = other(2, r#""kind":"call","subroutine":"s","args":{}"#);
        let jump = other(4, r#""kind":"jump","label":"l""#);
        let label = other(5, r#""kind":"label","name":"l""#);
        let main = [act(1), call, act(3), jump, label, ask(6)].join(",");
        let p = program(&main, &[act(7), ask(8)].join(","));
        let want = [
            row("7 8 3", sure(&[8])),
            row("7 8 3", sure(&[8])),
            row("", Person::Unknown),
            row("", Person::Unknown),
            row("6", sure(&[6])),
            row("", Person::Never),
            row("8", sure(&[8])),
            row("", Person::Unknown),
        ];
        assert_eq!(ahead(&p), want);
    }

    /// Whoever leaves the machine must not miss a step: every step that can be the next to ask is named.
    #[test]
    fn a_step_that_asks_behind_a_condition_does_not_hide_the_next_one() {
        let call = |n: usize| other(n, r#""kind":"call","subroutine":"s","args":{}"#);
        let iff = |n: usize, a: &str, b: &str| {
            other(n, &format!(r#""kind":"if","branches":[{{"cond":"true","body":[{a}]}}],"else_body":[{b}]"#))
        };
        // The subroutine's step has a higher number than the one after the `if`.
        let p = program(&[act(1), iff(2, &call(3), ""), ask(4)].join(","), &ask(5));
        assert_eq!(ahead(&p)[0], row("5? 4", sure(&[5, 4])));
        let p = program(&[act(1), iff(2, &call(3), &ask(4))].join(","), &ask(5));
        assert_eq!(ahead(&p)[0], row("5? 4?", perhaps(&[5, 4])));
        // One step behind two conditions is one step.
        let p = program(&[act(1), iff(2, &call(3), ""), iff(4, &call(6), "")].join(","), &ask(5));
        assert_eq!(ahead(&p)[0].1, perhaps(&[6]));
        // A return in a branch makes everything after the `if` uncertain.
        let back = other(3, r#""kind":"return""#);
        let p = program(&[act(1), iff(2, &back, ""), act(4), ask(5)].join(","), "");
        assert_eq!(ahead(&p)[0], row("4? 5?", perhaps(&[5])));
        assert_eq!(ahead(&p)[3], row("5", sure(&[5])));
        // Too many to name them all.
        let many: Vec<String> = (0..9).map(|i| iff(10 + 2 * i, &ask(11 + 2 * i), "")).collect();
        let p = program(&format!("{},{}", act(1), many.join(",")), "");
        assert_eq!(ahead(&p)[0].1, Person::Unknown);
    }

    #[test]
    fn the_reason_of_a_row_is_split_from_its_code() {
        let why = noted("precondition/false: input_changed: root:in/b.3mf is not the file it was");
        assert_eq!(why.code, "precondition/false: input_changed");
        assert!(why.text.contains("root:in/b.3mf"), "{}", why.text);
        assert_eq!(noted("input_changed: x is not it").code, "input_changed");
    }
}
