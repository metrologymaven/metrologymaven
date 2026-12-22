//! The one status of a cycle (spec node `VIZ.KIOSK.STATUS`). A display rule: the decisions about
//! the characteristics are the kernel's, and this only says which of them the big sign shows.

use fid_overlay::status::DisplayState;

/// Worst first.
pub const PRECEDENCE: [DisplayState; 6] = [
    DisplayState::Nonconforms,
    DisplayState::NotDecidable,
    DisplayState::Indeterminate,
    DisplayState::Stale,
    DisplayState::NotEvaluated,
    DisplayState::Conforms,
];

/// The worst of the characteristics' states. A cycle without any is not evaluated, so the sign says
/// `CONFORMS` only when there is a characteristic and every one conforms (REQ-003).
pub fn overall(states: &[DisplayState]) -> DisplayState {
    PRECEDENCE.into_iter().find(|s| states.contains(s)).unwrap_or(DisplayState::NotEvaluated)
}

/// How many characteristics are in each state, worst first, without the empty ones.
pub fn counts(states: &[DisplayState]) -> Vec<(DisplayState, usize)> {
    let count = |s: DisplayState| (s, states.iter().filter(|x| **x == s).count());
    PRECEDENCE.into_iter().map(count).filter(|(_, n)| *n > 0).collect()
}
