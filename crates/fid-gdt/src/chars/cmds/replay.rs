//! Exact replay of a characteristic journal (determinism class D0): the events of this node
//! together with those of `GDT.CHAR.SPEC` and `GDT.CHAR.DPROF`, in journal order.
//!
//! Each event is run again with its recorded identity and principal. A step is `IDENTICAL` when the
//! event it gives has the recorded bytes, `DIVERGENT` when it has others or the command now fails,
//! and `NOT_REPLAYABLE` when the event cannot be read. Replay stops at the first step that is not
//! `IDENTICAL`.
//!
//! A create holds the governing spec it handed down, so a separate inheritance event has no place in
//! this journal and is `DIVERGENT`. What no journal event records is taken from the start state: the
//! default governing specs of plans and tenant, and adopted profiles. If one of these changed
//! between two events, the replay is `DIVERGENT` at the first event that depends on it.

use super::event::CharEvent;
use super::state::GdtState;
use super::CharError;
use crate::chars::dprof::{ProfileContent, VocabularySource};
use crate::chars::model::CharacteristicInput;
use crate::chars::spec::{replay::step as spec_step, InheritedFrom, SpecEvent};
use fid_replay::ReplayOutcome;

/// The result of a replay.
#[derive(Debug, Clone, PartialEq)]
pub struct CharReplayed {
    /// The aggregate outcome.
    pub outcome: ReplayOutcome,
    /// One outcome per step run, in order.
    pub steps: Vec<ReplayOutcome>,
    /// The state after the steps run.
    pub state: GdtState,
}

fn run(state: &mut GdtState, event: &CharEvent) -> Result<Vec<u8>, CharError> {
    let done = match event {
        CharEvent::Create { principal, plan, identity, characteristic, .. } => state.add(
            *principal,
            plan.clone(),
            identity.clone(),
            CharacteristicInput::from(characteristic.parts().clone()),
            false,
        )?,
        CharEvent::Edit { principal, characteristic } => state.replace(*principal, characteristic.clone(), false)?,
    };
    done.event().map_or(Ok(Vec::new()), CharEvent::canonical_bytes)
}

/// A `gdt.set_governing_spec@1` event that only a create outside this module writes.
fn is_inheritance(recorded: &[u8]) -> bool {
    SpecEvent::from_canonical_bytes(recorded).is_ok_and(|e| e.inherited_from() != InheritedFrom::Explicit)
}

/// Replays `events` (recorded canonical bytes, in journal order). That a plan exists is the
/// project's own journal to prove and is not checked again. `content` and `vocabs` are for the
/// events of `GDT.CHAR.DPROF`.
pub fn replay(
    start: &GdtState,
    events: &[Vec<u8>],
    content: &dyn ProfileContent,
    vocabs: &dyn VocabularySource,
) -> CharReplayed {
    let mut state = start.clone();
    let mut steps = Vec::with_capacity(events.len());
    for recorded in events {
        let outcome = match CharEvent::from_canonical_bytes(recorded) {
            Ok(event) if run(&mut state, &event).is_ok_and(|b| b == *recorded) => ReplayOutcome::Identical,
            Ok(_) => ReplayOutcome::Divergent,
            Err(_) if is_inheritance(recorded) => ReplayOutcome::Divergent,
            Err(_) => spec_step(&mut state.specs, &mut state.dprof, recorded, content, vocabs),
        };
        steps.push(outcome);
        if outcome != ReplayOutcome::Identical {
            break;
        }
    }
    CharReplayed { outcome: fid_replay::aggregate(&steps), steps, state }
}
