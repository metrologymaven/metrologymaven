//! Exact replay (determinism class D0) of a journal that mixes `report.add_char_balloon@1` with the
//! other events of the balloon register and those of `GDT.CHAR` (characteristics, governing specs,
//! defaults profiles), in journal order.
//!
//! Every event is run again with its recorded IDs and compared byte for byte. Replay stops at the
//! first step that is not `IDENTICAL`. The journal is that of one branch: what was done before it
//! was made, then what was done on it. Two registers that went different ways number their balloons
//! apart, so their events do not replay together. Events of the drawing store are not read here, except the
//! carry event that the register also has.

use super::command::CharsOn;
use super::CharBalloonEvent;
use crate::balloon::register::replay::replay_one;
use crate::balloon::register::{BalloonEvent, BalloonRegister, RegisterEnv};
use crate::balloon::sheet::SheetInfo;
use fid_gdt::chars::cmds::event::MAX_EVENT_BYTES;
use fid_gdt::chars::cmds::{step, GdtState};
use fid_gdt::chars::dprof::{Branch, ProfileContent, VocabularySource};
use fid_replay::ReplayOutcome;

/// What replay reads besides the events.
#[derive(Clone, Copy)]
pub struct ReplaySources<'a> {
    /// The sheets, as they were at the time of the events.
    pub sheets: &'a dyn SheetInfo,
    /// For the events of `GDT.CHAR.DPROF`.
    pub content: &'a dyn ProfileContent,
    pub vocabs: &'a dyn VocabularySource,
}

/// The result of [`replay`].
#[derive(Debug, Clone, PartialEq)]
pub struct CharBalloonReplay {
    /// The aggregate outcome.
    pub outcome: ReplayOutcome,
    /// One outcome per step run, in order.
    pub steps: Vec<ReplayOutcome>,
    /// The states after the last step. After a step that is not `IDENTICAL` they are of no use.
    pub gdt: GdtState,
    pub register: BalloonRegister,
}

fn both(
    gdt: &mut GdtState,
    register: &mut BalloonRegister,
    sources: ReplaySources<'_>,
    ev: &CharBalloonEvent,
    whole: &BalloonEvent,
) -> bool {
    // This also gives the governing spec again, from the plan as it is at this point.
    let same = gdt.apply(&ev.created, false).is_ok_and(|done| *done.planned() == ev.created);
    let chars = CharsOn(gdt, ev.created.branch());
    same && replay_one(register, &RegisterEnv { sheets: sources.sheets, chars: &chars }, whole)
}

/// Replays the event (canonical bytes) that follows those of `gdt` and `register`. `sources.sheets` are
/// the sheets as they were when it was made: a sheet can get another size once its balloons are gone.
/// After an outcome that is not `IDENTICAL` the states are of no use.
pub fn replay_next(
    gdt: &mut GdtState,
    register: &mut BalloonRegister,
    recorded: &[u8],
    sources: ReplaySources<'_>,
) -> ReplayOutcome {
    let value = fid_canon::parse_with_limits(recorded, MAX_EVENT_BYTES, fid_canon::MAX_DEPTH).ok();
    let Some(Ok(event)) = value.as_ref().map(BalloonEvent::from_value) else {
        return step(gdt, recorded, sources.content, sources.vocabs);
    };
    let canonical = fid_canon::to_canonical_bytes(&event.to_value()).is_ok_and(|b| b == *recorded);
    let same = match &event {
        _ if !canonical => false,
        BalloonEvent::AddChar(ev) => both(gdt, register, sources, ev, &event),
        _ => {
            // These events do not say who acted. An agent sees every characteristic.
            let chars = CharsOn(gdt, Branch::Agent);
            replay_one(register, &RegisterEnv { sheets: sources.sheets, chars: &chars }, &event)
        }
    };
    if !same {
        return ReplayOutcome::Divergent;
    }
    register.push_event(event);
    ReplayOutcome::Identical
}

/// Replays `events` (canonical bytes) from the GDT state `start` and an empty balloon register.
pub fn replay(start: &GdtState, events: &[Vec<u8>], sources: ReplaySources<'_>) -> CharBalloonReplay {
    let mut gdt = start.clone();
    let mut register = BalloonRegister::new();
    let mut steps = Vec::with_capacity(events.len());
    for recorded in events {
        let outcome = replay_next(&mut gdt, &mut register, recorded, sources);
        steps.push(outcome);
        if outcome != ReplayOutcome::Identical {
            break;
        }
    }
    CharBalloonReplay { outcome: fid_replay::aggregate(&steps), steps, gdt, register }
}
