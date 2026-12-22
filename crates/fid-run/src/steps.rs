//! The list of the steps a run sent, in the event of `project.finalise_run@1` (decision D-109).
//!
//! An entry of a run does not say which step wrote it. The runner knows, and says it once, with the
//! outcome: one row for each step it handed to its bus, in that order:
//!
//! ```text
//! {"entry": "sha256:.." | null, "iteration_path": [2], "result": "sha256:.." | null, "step": "<step_id>"}
//! ```
//!
//! `entry` is the entry the step wrote. A step that writes none has the digest of its canonical result
//! instead. The last step of a run that did not succeed may have neither.
//!
//! The handler does not take the list on trust: [`check`] compares it with the entries of the branch and
//! the steps of the program. So every entry of the run is in the list, once, and beside a step that can have
//! written it. The rest is the runner's word: which of two steps with one command wrote an entry, the turn,
//! and the rows of steps that wrote none.

use fid_canon::CValue;
use fid_program::interp::engine::StepKey;
use fid_program::{Program, StepKind};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The most rows of a list. An entry holds the list twice, as the parameter and in the event: 20,000 rows with
/// a turn of one number take 6.5 of the 8 MiB that a payload may have. Long turns take more, so the journal
/// may refuse a shorter list. Such a run has none, and says so.
pub const MAX_STEPS: usize = 20_000;

/// A step that the runner sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentStep {
    pub key: StepKey,
    pub entry: Option<Digest>,
    pub result: Option<Digest>,
}

impl SentStep {
    /// The row (module docs).
    pub fn to_value(&self) -> CValue {
        let digest = |d: &Option<Digest>| d.map_or(CValue::Null, |d| CValue::Str(d.as_str().to_owned()));
        let path = self.key.iteration_path.iter().map(|n| CValue::Num(f64::from(*n))).collect();
        CValue::Obj(BTreeMap::from([
            ("entry".to_owned(), digest(&self.entry)),
            ("iteration_path".to_owned(), CValue::Arr(path)),
            ("result".to_owned(), digest(&self.result)),
            ("step".to_owned(), CValue::Str(self.key.step_id.to_string())),
        ]))
    }
}

/// `steps`, if they are not too many for a list; else why there is none.
pub(crate) fn listable(steps: &[SentStep]) -> Result<&[SentStep], String> {
    if steps.len() <= MAX_STEPS {
        return Ok(steps);
    }
    Err(format!("the run sent {} steps, and a list has at most {MAX_STEPS}", steps.len()))
}

/// The command (`name@major`) of every step of `program` that sends one, by step ID.
pub(crate) fn commands(program: &Program) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    fid_program::check::each_step(program, &mut |s| {
        if let StepKind::Invoke { command, major, .. } = &s.kind {
            out.insert(s.step_id.to_string(), format!("{command}@{major}"));
        }
    });
    out
}

/// Whether `rows` is the list of a run whose steps wrote `entries`, each with its command, in the order of
/// the branch. `steps` are the [`commands`] of its program. `Err` says in words what does not fit.
pub(crate) fn check(
    rows: &[CValue],
    entries: &[(Digest, &str)],
    steps: &BTreeMap<String, String>,
    succeeded: bool,
) -> Result<(), String> {
    let place: BTreeMap<&str, usize> = entries.iter().enumerate().map(|(i, (hash, _))| (hash.as_str(), i)).collect();
    let mut next = 0usize;
    let mut turns = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let (at, last) = (i.saturating_add(1), i.saturating_add(1) == rows.len());
        let CValue::Obj(o) = row else { return Err(format!("row {at} is no object")) };
        let text = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Some(s.as_str()),
            _ => None,
        };
        let step = text("step").unwrap_or_default();
        let command =
            steps.get(step).ok_or_else(|| format!("row {at}: step {step} of the program sends no command"))?;
        let turn = o.get("iteration_path").and_then(|p| fid_canon::to_canonical_bytes(p).ok());
        if !turns.insert((step, turn)) {
            return Err(format!("row {at}: step {step} is there twice with one turn"));
        }
        match (text("entry"), text("result")) {
            (Some(_), Some(_)) => return Err(format!("row {at} has an entry and a result")),
            (None, None) if !last || succeeded => {
                return Err(format!("row {at} has neither an entry nor a result, and the run went on after it"));
            }
            (None, _) => {}
            (Some(entry), None) => {
                let found = *place.get(entry).ok_or_else(|| format!("row {at}: {entry} is no entry of this run"))?;
                if found < next {
                    return Err(format!("row {at}: entry {entry} is in an earlier row, or out of order"));
                }
                if let Some((missing, _)) = entries.get(next).filter(|_| found > next) {
                    return Err(format!("entry {} of the run is in no row before row {at}", missing.as_str()));
                }
                if entries.get(found).is_some_and(|(_, wrote)| wrote != command) {
                    return Err(format!("row {at}: another command than {command} wrote entry {entry}"));
                }
                next = found.saturating_add(1);
            }
        }
    }
    entries.get(next).map_or(Ok(()), |(hash, _)| Err(format!("entry {} of the run is in no row", hash.as_str())))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use fid_program::Uuid7;

    fn hash(n: u8) -> Digest {
        Digest::from_bytes([n; 32])
    }

    /// The turn is that of the entry, so that no two rows here are the same turn.
    fn row(step: u8, entry: Option<u8>, result: Option<u8>) -> CValue {
        let id = Uuid7::parse(&format!("0190d000-0000-7000-8000-0000000000{step:02}")).unwrap();
        let key = StepKey { step_id: id, iteration_path: vec![entry.unwrap_or_default().into()] };
        SentStep { key, entry: entry.map(hash), result: result.map(hash) }.to_value()
    }

    /// The longest list there may be passes the check, and one step more gives no list but the reason.
    #[test]
    fn a_list_has_a_limit_and_says_so() {
        let id = Uuid7::parse("0190d000-0000-7000-8000-000000000001").unwrap();
        let digest = |i: u32| Digest::from_bytes(fid_canon::digest_bytes(&i.to_be_bytes()).0);
        let sent = |i: u32| {
            let key = StepKey { step_id: id, iteration_path: vec![i] };
            SentStep { key, entry: Some(digest(i)), result: None }
        };
        let most = u32::try_from(MAX_STEPS).unwrap();
        let mut steps: Vec<SentStep> = (0..most).map(sent).collect();
        let rows: Vec<CValue> = listable(&steps).unwrap().iter().map(SentStep::to_value).collect();
        let entries: Vec<_> = (0..most).map(|i| (digest(i), "a.make@1")).collect();
        let program = BTreeMap::from([(id.to_string(), "a.make@1".to_owned())]);
        check(&rows, &entries, &program, true).unwrap();
        // The entry has the list twice, and a payload has 8 MiB.
        let bytes = fid_canon::to_canonical_bytes(&CValue::Arr(rows)).unwrap().len();
        assert!(2 * bytes < 8 * 1024 * 1024, "{bytes}");

        steps.push(sent(most));
        let why = listable(&steps).unwrap_err();
        assert_eq!(why, "the run sent 20001 steps, and a list has at most 20000");
    }

    /// D-109, 5: nothing that the journal does not bear out.
    #[test]
    fn a_list_is_refused_that_the_branch_does_not_bear_out() {
        let step = |n: u8| format!("0190d000-0000-7000-8000-0000000000{n:02}");
        let steps = BTreeMap::from([(step(1), "a.make@1".to_owned()), (step(2), "a.read@1".to_owned())]);
        let entries = [(hash(1), "a.make@1"), (hash(2), "a.make@1")];
        let says = |rows: &[CValue], succeeded| check(rows, &entries, &steps, succeeded).unwrap_err();
        let (one, two, read) = (row(1, Some(1), None), row(1, Some(2), None), row(2, None, Some(9)));

        check(&[one.clone(), read.clone(), two.clone()], &entries, &steps, true).unwrap();
        check(&[one.clone(), two.clone(), row(2, None, None)], &entries, &steps, false).unwrap();
        check(&[], &[], &steps, true).unwrap();

        // A step is missing: at the end, in between, and all of them.
        assert!(says(&[one.clone(), read.clone()], true).ends_with("is in no row"));
        assert!(says(std::slice::from_ref(&two), true).contains("is in no row before row 1"));
        assert!(says(&[], true).ends_with("is in no row"));
        // One is there twice, or the order is another one.
        assert!(says(&[one.clone(), one.clone(), two.clone()], true).contains("twice with one turn"));
        assert!(says(&[one.clone(), read.clone(), read.clone(), two.clone()], true).contains("twice with one turn"));
        let CValue::Obj(mut again) = one.clone() else { panic!() };
        again.insert("iteration_path".into(), CValue::Arr(vec![CValue::Num(5.0)]));
        assert!(says(&[one.clone(), CValue::Obj(again), two.clone()], true).contains("in an earlier row"));
        // An entry of another run, which is also what a wrong digest is.
        assert!(says(&[one.clone(), row(1, Some(7), None)], true).contains("is no entry of this run"));
        // Another step than the one that wrote it, and one that the program does not have.
        assert!(says(&[row(2, Some(1), None), two.clone()], true).contains("another command than a.read@1"));
        assert!(says(&[row(3, Some(1), None), two.clone()], true).contains("sends no command"));
        // Only the last step of a run that did not succeed has nothing to show.
        assert!(says(&[one.clone(), two.clone(), row(2, None, None)], true).contains("neither"));
        assert!(says(&[row(2, None, None), one.clone(), two.clone()], false).contains("neither"));
        assert!(says(&[row(1, Some(1), Some(9)), two], true).contains("an entry and a result"));
    }
}
