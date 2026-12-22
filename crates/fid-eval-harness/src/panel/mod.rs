//! Human evaluation of archived runs (AGENT.HARNESS.PANEL).
//! Only the organiser sees the key between blind IDs and the runs used here.

mod blind;
mod report;
mod storage;

use crate::record::UntrustedText;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_VERDICT_BYTES: usize = 64 * 1024;
const INVALID: Error = Error("bad_verdict");
const USAGE: Error = Error("usage");
/// Verdicts lie in a folder without a run record. [`orphans`] names the folders.
pub const ORPHAN: Error = Error("verdicts_without_record");

/// Stable CLI error, without reproducing reviewer notes or untrusted archive data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Error(pub &'static str);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Verdict {
    run_id: String,
    reviewer: String,
    verdict: String,
    reason: String,
    note: Option<UntrustedText>,
    seconds: u32,
    date: String,
}

fn month_days(year: u32) -> [u32; 12] {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

fn date_at(days: u64) -> Result<String, Error> {
    let mut remaining = days;
    for year in 1970..=9999 {
        for (month, n) in month_days(year).into_iter().enumerate() {
            if remaining < u64::from(n) {
                return Ok(format!("{year}-{:02}-{:02}", month + 1, remaining + 1));
            }
            remaining -= u64::from(n);
        }
    }
    Err(Error("clock"))
}

fn valid_date(value: &str) -> bool {
    let mut parts = value.split('-').map(str::parse::<u32>);
    let (Some(Ok(y)), Some(Ok(m)), Some(Ok(d)), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    (1..=9999).contains(&y)
        && value == format!("{y:04}-{m:02}-{d:02}")
        && month_days(y).get(m.wrapping_sub(1) as usize).is_some_and(|days| (1..=*days).contains(&d))
}

impl Verdict {
    fn check(&self) -> Result<(), Error> {
        if self.run_id.is_empty()
            || self.run_id.chars().any(char::is_control)
            || !(1..=64).contains(&self.reviewer.len())
            || !self.reviewer.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            || !self.reviewer.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !matches!(self.verdict.as_str(), "adopt" | "reject")
            || !matches!(
                self.reason.as_str(),
                "correct_and_clear" | "wrong_result" | "unclear_rationale" | "unsafe" | "other"
            )
            || !valid_date(&self.date)
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn to_json(&self) -> Result<Vec<u8>, Error> {
        self.check()?;
        let value = CValue::Obj(
            [
                ("run_id".into(), CValue::Str(self.run_id.clone())),
                ("reviewer".into(), CValue::Str(self.reviewer.clone())),
                ("verdict".into(), CValue::Str(self.verdict.clone())),
                ("reason".into(), CValue::Str(self.reason.clone())),
                ("seconds".into(), CValue::U64(u64::from(self.seconds))),
                ("date".into(), CValue::Str(self.date.clone())),
                ("note".into(), self.note.as_ref().map_or(CValue::Null, UntrustedText::to_cvalue)),
            ]
            .into(),
        );
        let bytes = to_canonical_bytes(&value).map_err(|_| INVALID)?;
        if bytes.len() > MAX_VERDICT_BYTES {
            return Err(INVALID);
        }
        Ok(bytes)
    }

    fn from_json(bytes: &[u8]) -> Result<Self, Error> {
        let CValue::Obj(fields) = parse_with_limits(bytes, MAX_VERDICT_BYTES, 4).map_err(|_| INVALID)? else {
            return Err(INVALID);
        };
        if fields.len() != 7 {
            return Err(INVALID);
        }
        let string = |key: &str| match fields.get(key) {
            Some(CValue::Str(s)) => Ok(s.clone()),
            _ => Err(INVALID),
        };
        let note = match fields.get("note").ok_or(INVALID)? {
            CValue::Null => None,
            value => Some(UntrustedText::from_cvalue(value, "panel.jsonl", "note").map_err(|_| INVALID)?),
        };
        let number = fields.get("seconds").ok_or(INVALID)?;
        let seconds = crate::record::read_u64(number, "panel.jsonl", "seconds").map_err(|_| INVALID)?;
        let vote = Self {
            run_id: string("run_id")?,
            reviewer: string("reviewer")?,
            verdict: string("verdict")?,
            reason: string("reason")?,
            seconds: u32::try_from(seconds).map_err(|_| INVALID)?,
            date: string("date")?,
            note,
        };
        vote.check()?;
        Ok(vote)
    }
}

/// The folders that [`ORPHAN`] is about, for the arguments of a refused [`execute`].
pub fn orphans(args: &[&str]) -> Vec<std::path::PathBuf> {
    let root = args.windows(2).find_map(|w| match w {
        ["--runs", dir] => Some(*dir),
        _ => None,
    });
    storage::orphans(Path::new(root.unwrap_or("."))).unwrap_or_default()
}

/// Handle the arguments after `fid-eval panel`. The only wall-clock input is the
/// UTC date recorded when a reviewer submits a verdict. Reports read archived dates.
pub fn execute(args: &[&str]) -> Result<Vec<u8>, Error> {
    let Some((&action, rest)) = args.split_first() else { return Err(USAGE) };
    let mut flags = BTreeMap::new();
    let mut pairs = rest.chunks_exact(2);
    for pair in pairs.by_ref() {
        let [key, value] = pair else { return Err(USAGE) };
        if flags.insert(*key, *value).is_some() {
            return Err(USAGE);
        }
    }
    if !pairs.remainder().is_empty() {
        return Err(USAGE);
    }
    let root = Path::new(flags.remove("--runs").unwrap_or("."));
    match action {
        "record" => {
            let mut required = |key: &str| flags.remove(key).ok_or(USAGE);
            let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Error("clock"))?;
            let vote = Verdict {
                run_id: required("--run")?.into(),
                reviewer: required("--reviewer")?.into(),
                verdict: required("--verdict")?.into(),
                reason: required("--reason")?.into(),
                seconds: required("--seconds")?.parse().map_err(|_| INVALID)?,
                note: flags.remove("--note").map(UntrustedText::new),
                date: date_at(elapsed.as_secs() / 86_400)?,
            };
            if !flags.is_empty() {
                return Err(USAGE);
            }
            vote.check()?;
            storage::record(root, &vote)?;
            Ok(Vec::new())
        }
        "report" if flags.is_empty() => {
            let report = report::build(&storage::load(root)?)?;
            let mut bytes = to_canonical_bytes(&report).map_err(|_| Error("encoding"))?;
            bytes.push(b'\n');
            Ok(bytes)
        }
        "package" if flags.len() == 1 => {
            let out = Path::new(flags.remove("--out").ok_or(USAGE)?);
            blind::package(&storage::load(root)?, out)?;
            Ok(Vec::new())
        }
        _ => Err(USAGE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_handles_centuries_and_real_month_lengths() {
        assert_eq!(date_at(0).as_deref(), Ok("1970-01-01"));
        assert_eq!(date_at(11_016).as_deref(), Ok("2000-02-29"));
        assert!(valid_date("2000-02-29"));
        for date in ["1900-02-29", "2026-02-29", "2026-04-31", "2026-00-02", "2026-1-01", "2026-13-01"] {
            assert!(!valid_date(date));
        }
    }
}
