//! The register's side of `report.carry_drawing_balloon@1` (`RPT.BALLOON.SHEET.CARRY`).

use super::error::RegisterError;
use super::event::BalloonEvent;
use super::model::{Balloon, CharacteristicIndex};
use super::store::{BalloonRegister, RegisterEnv};
use crate::balloon::sheet::carry::{balloons_digest, plan_balloons, SheetsAtCarry};
use crate::balloon::sheet::{BalloonSink, BalloonView, CarryEvent, DrawingRevId, SheetInfo, SinkError};
use std::collections::{BTreeMap, BTreeSet};

/// The balloon register as the [`BalloonSink`] that carry writes to.
pub struct RegisterSink<'a> {
    pub register: &'a mut BalloonRegister,
    /// The characteristics a balloon may link to (`GDT.CHAR`).
    pub chars: &'a dyn CharacteristicIndex,
}

impl BalloonSink for RegisterSink<'_> {
    fn list(&self, rev: DrawingRevId) -> Vec<BalloonView> {
        views(self.register, rev)
    }

    fn check_add(&self, sheets: &dyn SheetInfo, rev: DrawingRevId, balloons: &[BalloonView]) -> Result<(), SinkError> {
        check_carried(self.register, &RegisterEnv { sheets, chars: self.chars }, rev, balloons)
            .map_err(|e| SinkError { code: e.code(), message: e.to_string() })
    }

    fn commit_add(&mut self, balloons: Vec<BalloonView>, event: &CarryEvent) {
        commit(self.register, balloons, event.to);
        self.register.push_event(BalloonEvent::Carry(Box::new(event.clone())));
    }
}

/// Re-derives the carried balloons from the source revision and compares them with the event,
/// with the sheet sizes that the event states (the drawing store's replay checks those). False is
/// a divergence.
pub(super) fn replay_carry(reg: &mut BalloonRegister, env: &RegisterEnv<'_>, ev: &CarryEvent) -> bool {
    if ev.from == ev.to || reg.max_number(ev.to) != 0 {
        return false;
    }
    let then = SheetsAtCarry::new(env.sheets, ev);
    let env = &RegisterEnv { sheets: &then, chars: env.chars };
    let sheet_map: BTreeMap<_, _> = ev.sheet_map.iter().copied().collect();
    let Some(plan) = plan_balloons(views(reg, ev.from), &sheet_map, env.sheets) else { return false };
    let mut balloons = plan.balloons;
    if plan.not_carried != ev.not_carried || balloons.len() != ev.carried.len() {
        return false;
    }
    for (b, &(old, new)) in balloons.iter_mut().zip(&ev.carried) {
        if b.id != old {
            return false;
        }
        b.id = new;
    }
    if check_carried(reg, env, ev.to, &balloons).is_err()
        || !balloons_digest(&balloons).is_ok_and(|d| d == ev.balloons_digest)
    {
        return false;
    }
    commit(reg, balloons, ev.to);
    true
}

fn views(reg: &BalloonRegister, rev: DrawingRevId) -> Vec<BalloonView> {
    reg.list(rev)
        .into_iter()
        .map(|b| BalloonView {
            id: b.id,
            number: b.number,
            sheet: b.sheet,
            characteristic: b.characteristic,
            anchor: b.anchor,
            label: b.label,
            zone: b.zone,
        })
        .collect()
}

/// The rules of an explicit-number add, for every balloon against the register and against the
/// ones before it.
fn check_carried(
    reg: &BalloonRegister,
    env: &RegisterEnv<'_>,
    rev: DrawingRevId,
    balloons: &[BalloonView],
) -> Result<(), RegisterError> {
    let (mut ids, mut numbers, mut chars) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for b in balloons {
        if reg.is_used_or_retired(b.id) || !ids.insert(b.id) {
            return Err(RegisterError::Store("id generator returned a used balloon ID".into()));
        }
        reg.check_add(env, rev, b.sheet, &b.characteristic, b.anchor, b.label, Some(b.number), false)?;
        if !numbers.insert(b.number) {
            return Err(RegisterError::BalloonNumberTaken { number: b.number });
        }
        if !chars.insert(&b.characteristic) {
            return Err(RegisterError::CharAlreadyBallooned { characteristic: b.characteristic.as_str().to_string() });
        }
    }
    Ok(())
}

fn commit(reg: &mut BalloonRegister, balloons: Vec<BalloonView>, rev: DrawingRevId) {
    for b in balloons {
        let balloon = Balloon {
            id: b.id,
            number: b.number,
            drawing_rev: rev,
            sheet: b.sheet,
            characteristic: b.characteristic,
            anchor: b.anchor,
            label: b.label,
            zone: b.zone,
        };
        reg.commit_add(balloon, false);
    }
}
