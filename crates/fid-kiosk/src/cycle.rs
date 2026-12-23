//! Where the operator is in a cycle, and what happened at its end (spec node
//! `VIZ.KIOSK.CYCLE.SUMMARY`). Loops are the program's own: this only reads the iteration path.

use fid_program::interp::engine::RunEventKind;
use fid_program::interp::{RunEvent, StepKey};
use fid_program::{LoopMode, Program, Step, StepKind, Uuid7};
use std::collections::BTreeMap;

/// Commands whose outcome the summary lists.
pub const END_ACTIONS: [&str; 3] = ["export.", "print.", "report."];

/// "Part `done` of `total`".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Round {
    /// The iteration that runs, from 1.
    pub done: u32,
    /// How many there are, when the program declares it in plain numbers.
    pub total: Option<u32>,
}

/// The rounds of a counted loop whose bounds are written as integers.
fn total(mode: &LoopMode, max: u32) -> Option<u32> {
    let LoopMode::Counted { from, to, step, .. } = mode else { return None };
    let number = |s: &str| s.trim().parse::<i64>().ok();
    let (from, to, step) = (number(from)?, number(to)?, number(step)?);
    let distance = if step > 0 { to.checked_sub(from)? } else { from.checked_sub(to)? };
    let rounds = if distance < 0 { 0 } else { distance.checked_div(step.checked_abs()?)?.checked_add(1)? };
    // A loop that runs more often than its limit is stopped, so the plan is not what will happen.
    u32::try_from(rounds).ok().filter(|n| *n <= max)
}

/// The loops around `id` in `steps`, outermost first.
fn loops_around(steps: &[Step], id: Uuid7) -> Option<Vec<Option<u32>>> {
    steps.iter().find_map(|s| match &s.kind {
        _ if s.step_id == id => Some(Vec::new()),
        StepKind::Loop { mode, max_iterations, body } => {
            let mut inner = loops_around(body, id)?;
            inner.insert(0, total(mode, *max_iterations));
            Some(inner)
        }
        StepKind::If { branches, else_body } => {
            branches.iter().find_map(|b| loops_around(&b.body, id)).or_else(|| loops_around(else_body, id))
        }
        _ => None,
    })
}

/// The rounds of the loops around a step of `main`, outermost first. Empty for a step outside any
/// loop, and for a step of a subroutine, whose path does not say where its caller is.
pub fn rounds(program: &Program, key: &StepKey) -> Vec<Round> {
    let totals = loops_around(&program.main, key.step_id).unwrap_or_default();
    if totals.len() != key.iteration_path.len() {
        return Vec::new();
    }
    key.iteration_path.iter().zip(totals).map(|(done, total)| Round { done: *done, total }).collect()
}

/// One report, export or print of the cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndAction {
    pub step: StepKey,
    /// `name@major`.
    pub command: String,
    pub succeeded: bool,
    /// The entry that journaled it; `None` until the run has ended, and for a step that wrote none.
    pub entry: Option<String>,
}

/// What a finished cycle shows, folded from the run's events.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    commands: BTreeMap<Uuid7, String>,
    pub actions: Vec<EndAction>,
    /// What the operator has to know of a run that ended all the same, such as that it cannot be compared:
    /// the `warnings` of its answer, or `steps_missing` of `Live::Ended`. The host fills it in. Shown beside the actions, also when every one of them succeeded.
    pub remarks: Vec<String>,
}

impl Summary {
    /// An empty summary of a run of `program`.
    pub fn new(program: &Program) -> Summary {
        fn walk(steps: &[Step], out: &mut BTreeMap<Uuid7, String>) {
            for s in steps {
                match &s.kind {
                    StepKind::Invoke { command, major, .. } if END_ACTIONS.iter().any(|p| command.starts_with(p)) => {
                        out.insert(s.step_id, format!("{command}@{major}"));
                    }
                    StepKind::If { branches, else_body } => {
                        branches.iter().for_each(|b| walk(&b.body, out));
                        walk(else_body, out);
                    }
                    StepKind::Loop { body, .. } => walk(body, out),
                    _ => {}
                }
            }
        }
        let mut commands = BTreeMap::new();
        walk(&program.main, &mut commands);
        program.subroutines.iter().for_each(|s| walk(&s.body, &mut commands));
        Summary { commands, actions: Vec::new(), remarks: Vec::new() }
    }

    /// Takes in one event of the run.
    pub fn event(&mut self, e: &RunEvent) {
        let succeeded = match e.kind {
            RunEventKind::Finished => true,
            RunEventKind::Stopped { .. } => false,
            _ => return,
        };
        let Some(step) = &e.step else { return };
        if let Some(command) = self.commands.get(&step.step_id) {
            self.actions.push(EndAction { step: step.clone(), command: command.clone(), succeeded, entry: None });
        }
    }

    /// Once the run has ended: `entry` says which entry a step wrote, as the host hears it from the run.
    pub fn sent(&mut self, entry: impl Fn(&StepKey) -> Option<String>) {
        self.actions.iter_mut().for_each(|a| a.entry = entry(&a.step));
    }
}
