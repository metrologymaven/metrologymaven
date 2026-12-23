//! Whether a program calculates otherwise than in its last run (decision D-125, 13).
//!
//! A new version of `fid` can bring a new version of a calculation. The next part of a recorded program would then
//! get, for example, another origin than the parts before it, and nothing would say so. So the record of a run
//! holds the calculations that its commands have in this version of `fid` ([`RunRecord::algorithms`]), and those
//! that had another version in the last run ([`RunRecord::recalculated`]).
//!
//! A command names its calculations in the registry, `<module>.<feature>.<method>@<version>`. A run of an older
//! build has no such list: what the events of its steps name is taken, which may be less. A calculation that no
//! command names is not seen.

use crate::play::live::PlanStep;
use crate::record::RunRecord;
use fid_canon::CValue;
use fid_registry::{CommandRef, Manifest};
use std::collections::{BTreeMap, BTreeSet};

/// The code of the note.
pub const ALGORITHM_CHANGED: &str = "algorithm_changed";
/// Most calculations in a record.
const MAX_ALGORITHMS: usize = 200;

/// A calculation that has another version than in the last run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalculated {
    /// Without its version.
    pub algorithm: String,
    pub now: String,
    pub was: String,
    /// The steps whose command has it, from 1, in the order of the program.
    pub steps: Vec<usize>,
}

/// `(name, version)` of an algorithm ID.
fn parts(id: &str) -> Option<(&str, &str)> {
    let (name, version) = id.split_once('@')?;
    let numbers = version.split('.').filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).count();
    let plain = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
    (numbers == 3 && version.matches('.').count() == 2 && plain && name.matches('.').count() >= 2)
        .then_some((name, version))
}

/// The calculations of each step of a program.
pub(crate) fn of_steps(steps: &[PlanStep], manifest: &Manifest) -> BTreeMap<String, Vec<usize>> {
    let mut out: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for step in steps {
        let Some((id, major)) = step.command.as_deref().and_then(|c| c.split_once('@')) else { continue };
        let Ok(major) = major.parse() else { continue };
        let Some(def) = manifest.commands.get(&CommandRef { id: id.to_owned(), major }) else { continue };
        for algorithm in &def.algorithms {
            out.entry(algorithm.to_string()).or_default().push(step.index);
        }
    }
    out
}

/// The calculations that the events of a run of an older build name.
pub(crate) fn named_in(v: &CValue, out: &mut BTreeSet<String>) {
    match v {
        CValue::Str(s) if parts(s).is_some() => {
            out.insert(s.clone());
        }
        CValue::Arr(all) => all.iter().for_each(|v| named_in(v, out)),
        CValue::Obj(o) => o.values().for_each(|v| named_in(v, out)),
        _ => {}
    }
}

/// Notes in `record` what its steps calculate with, and what of it differs from `before`.
pub(crate) fn note(record: &mut RunRecord, now: &BTreeMap<String, Vec<usize>>, before: &BTreeSet<String>) {
    let mut changed = Vec::new();
    for (id, steps) in now {
        let Some((name, version)) = parts(id) else { continue };
        let was: Vec<&str> = before.iter().filter_map(|b| parts(b)).filter(|(n, _)| *n == name).map(|b| b.1).collect();
        if !was.is_empty() && !was.contains(&version) {
            let (algorithm, now) = (name.to_owned(), version.to_owned());
            changed.push(Recalculated { algorithm, now, was: was.join(" and "), steps: steps.clone() });
        }
    }
    record.algorithms = now.keys().take(MAX_ALGORITHMS).cloned().collect();
    record.recalculated = changed;
}

impl Recalculated {
    pub(crate) fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let steps = self.steps.iter().map(|n| CValue::Num(*n as f64)).collect();
        let members = [
            ("algorithm", text(&self.algorithm)),
            ("now", text(&self.now)),
            ("steps", CValue::Arr(steps)),
            ("was", text(&self.was)),
        ];
        CValue::Obj(members.map(|(k, v)| (k.to_owned(), v)).into())
    }

    pub(crate) fn read(v: &CValue) -> Option<Recalculated> {
        let CValue::Obj(o) = v else { return None };
        let text = |k: &str| if let Some(CValue::Str(s)) = o.get(k) { Some(s.clone()) } else { None };
        let Some(CValue::Arr(steps)) = o.get("steps") else { return None };
        let step = |v: &CValue| match v {
            CValue::Num(n) if *n >= 1.0 && n.fract() == 0.0 => Some(*n as usize),
            _ => None,
        };
        let steps = steps.iter().map(step).collect::<Option<_>>()?;
        (o.len() == 4).then_some(Recalculated {
            algorithm: text("algorithm")?,
            now: text("now")?,
            was: text("was")?,
            steps,
        })
    }
}

/// The sentence for a person.
pub fn told(changed: &[Recalculated]) -> Option<String> {
    const SHOWN: usize = 3;
    let one = |c: &Recalculated| {
        let steps: Vec<String> = c.steps.iter().take(SHOWN).map(usize::to_string).collect();
        let what = if c.steps.len() == 1 { "step" } else { "steps" };
        let more = if c.steps.len() > SHOWN { " and others" } else { "" };
        format!("{what} {}{more} with {} {} instead of {}", steps.join(", "), c.algorithm, c.now, c.was)
    };
    let all: Vec<String> = changed.iter().take(SHOWN).map(one).collect();
    let more = changed.len().saturating_sub(SHOWN);
    let more = if more > 0 { format!("; {more} more calculations have changed") } else { String::new() };
    let ask = "Values can differ from those of the runs before, so compare one part again.";
    (!all.is_empty())
        .then(|| format!("This version of fid calculates otherwise than the last run: {}{more}. {ask}", all.join("; ")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_algorithm_is_known_by_its_form() {
        assert_eq!(parts("align.rps.classic@1.1.0"), Some(("align.rps.classic", "1.1.0")));
        for other in ["program.run@1", "a@1.2.3", "align.rps.classic@1.1", "x.y.z@1.2.3.4", "A.b.c@1.2.3", "a.b.c@1..3"]
        {
            assert_eq!(parts(other), None, "{other}");
        }
        let mut out = BTreeSet::new();
        named_in(&fid_canon::parse(br#"[{"a":["align.rps.classic@1.0.0"],"b":"x@y"}]"#).unwrap(), &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn the_sentence_names_steps_and_versions() {
        let one = |algorithm: &str, steps: &[usize]| Recalculated {
            algorithm: algorithm.to_owned(),
            now: "1.2.0".to_owned(),
            was: "1.1.0".to_owned(),
            steps: steps.to_vec(),
        };
        assert_eq!(told(&[]), None);
        let said = told(&[one("align.rps.classic", &[3]), one("fit.a.b", &[1, 2, 4, 5])]).unwrap();
        assert!(
            said.contains("step 3 with align.rps.classic 1.2.0 instead of 1.1.0; steps 1, 2, 4 and others"),
            "{said}"
        );
        let value = one("a.b.c", &[7]);
        assert_eq!(Recalculated::read(&value.to_value()), Some(value));
    }
}
