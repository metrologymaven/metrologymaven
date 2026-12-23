//! Panel denominators are verdicts. Computed adoptability counts runs, including
//! runs no reviewer has seen. Do not silently substitute one for the other.

use super::{storage::Run, Error};
use crate::record::{Fraction, UntrustedText, CANNOT_BE_CHECKED};
use fid_canon::CValue;
use std::collections::BTreeMap;

#[derive(Default)]
struct Group {
    runs: u64,
    adoptable: u64,
    reviewed: u64,
    adopts: u64,
    seconds: Vec<u32>,
}

fn ratio(n: u64, d: u64) -> Result<CValue, Error> {
    Fraction::reduced(n, d).map(|f| f.to_cvalue()).map_err(|_| Error("bad_record"))
}

/// The two middle observations coincide for odd samples. Use u64 for the sum of
/// two u32 values so a half second is retained even at the upper bound.
fn median(times: &mut [u32]) -> Result<CValue, Error> {
    times.sort_unstable();
    let last = times.len().checked_sub(1).ok_or(Error("bad_verdict"))?;
    let a = times.get(last / 2).ok_or(Error("bad_verdict"))?;
    let b = times.get(times.len() / 2).ok_or(Error("bad_verdict"))?;
    ratio(u64::from(*a) + u64::from(*b), 2)
}

pub(super) fn build(runs: &[Run]) -> Result<CValue, Error> {
    let first = &runs.first().ok_or(Error("bad_record"))?.record;
    if runs.iter().any(|r| r.record.suite_version != first.suite_version) {
        return Err(Error("mixed_suite_versions"));
    }
    if runs.iter().any(|r| r.record.harness_version != first.harness_version) {
        return Err(Error("mixed_harness_versions"));
    }
    let mut groups: BTreeMap<(&str, &UntrustedText), Group> = BTreeMap::new();
    for run in runs {
        let r = &run.record;
        let group = groups.entry((&r.task_id, &r.declared_model)).or_default();
        group.runs += 1;
        group.adoptable += u64::from(r.adoptable);
        group.reviewed += u64::from(!run.votes.is_empty());
        for vote in &run.votes {
            group.adopts += u64::from(vote.verdict == "adopt");
            group.seconds.push(vote.seconds);
        }
    }
    let mut human = Vec::new();
    let mut computed = Vec::new();
    for ((task, model), mut g) in groups {
        let base = || {
            BTreeMap::from([
                ("task_id".to_owned(), CValue::Str(task.to_owned())),
                ("declared_model".to_owned(), model.to_cvalue()),
            ])
        };
        let mut row = base();
        row.insert("runs".into(), CValue::U64(g.runs));
        row.insert("adoptable".into(), CValue::U64(g.adoptable));
        row.insert("adoptable_rate".into(), ratio(g.adoptable, g.runs)?);
        computed.push(CValue::Obj(row));

        if !g.seconds.is_empty() {
            let votes = g.seconds.len() as u64;
            let mut row = base();
            row.insert("reviewed_runs".into(), CValue::U64(g.reviewed));
            row.insert("verdicts".into(), CValue::U64(votes));
            row.insert("adopts".into(), CValue::U64(g.adopts));
            row.insert("adoption_rate".into(), ratio(g.adopts, votes)?);
            row.insert("median_seconds".into(), median(&mut g.seconds)?);
            human.push(CValue::Obj(row));
        }
    }
    let unchecked = runs.iter().filter(|r| r.record.score_cannot_be_checked()).count() as u64;
    let mut report = BTreeMap::from([
        ("human_adoption".to_owned(), CValue::Arr(human)),
        ("computed_adoptability".to_owned(), CValue::Arr(computed)),
        ("not_recomputable".to_owned(), CValue::U64(unchecked)),
    ]);
    if unchecked > 0 {
        report.insert("statement".to_owned(), CValue::Str(CANNOT_BE_CHECKED.to_owned()));
    }
    Ok(CValue::Obj(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians_are_exact() {
        assert_eq!(median(&mut [u32::MAX, u32::MAX - 1]), ratio(8_589_934_589, 2));
        assert_eq!(median(&mut [10, 3, 5]), ratio(5, 1));
    }
}
