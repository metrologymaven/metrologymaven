//! Whether a program calculates otherwise than in its last run (decision D-125, 13).
//!
//! A new version of `fid` can bring a new version of a calculation. The next part of a recorded program would then
//! get, for example, another origin than the parts before it, and nothing would say so. So a run notes what its
//! steps calculated with ([`Calculated`]), the next run takes that over from the last one when it starts, and what
//! differs is told.
//!
//! **What a step calculated with** is what its result names, `<module>.<feature>.<method>@<version>`. The registry
//! lists for a command every calculation that it has, of which one call may use one; that list counts only if it has
//! a single entry.
//!
//! **What cannot be judged is told too.** Many commands have no calculation in the registry. Their results name none,
//! or perhaps not all. Whether such a step gives other values now, nobody can tell; that the program is another one is seen by
//! the digest of its sources. So the first run with another `fid` says which of its steps are of that kind.
//! [`NO_CALCULATION`] has the commands that do not calculate. A command that nobody has thought of counts as one
//! that does.

use crate::record::RunRecord;
use fid_canon::CValue;
use fid_registry::CommandDef;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The code of the note.
pub const ALGORITHM_CHANGED: &str = "algorithm_changed";
/// Most calculations in a record.
const MAX_ALGORITHMS: usize = 200;

/// The commands of programs whose registry row lists no calculation because they have none: they read, write, name,
/// order or show things. What they hand on has the values that it had.
pub const NO_CALCULATION: &[&str] = &[
    "accept.import_timing",
    "align.create_group",
    "align.delete_alignment",
    "align.edit_group",
    "align.get_alignment",
    "align.get_diagnostics",
    "align.get_residuals",
    "align.set_active",
    "cloud.group_clouds",
    "decide.list_rule",
    "export.cad_step",
    "export.mesh_3mf",
    "export.qif_json",
    "export.results_aqdef",
    "export.results_piweb",
    "geo.assign_group",
    "geo.assign_layer",
    "geo.create_group",
    "geo.create_layer",
    "geo.create_point_set",
    "geo.delete_group",
    "geo.delete_layer",
    "geo.hide_layer",
    "geo.rename_group",
    "geo.rename_layer",
    "geo.show_layer",
    "geo.verify_chunks",
    "import.mesh_3mf",
    "import.qif_json",
    "import.results_aqdef",
    "import.results_csv",
    "migrate.adopt_form_map",
    "migrate.check_form_map",
    "migrate.check_source",
    "migrate.fill_form",
    "migrate.import_form",
    "migrate.list_sources",
    "project.create_group",
    "project.create_part",
    "project.create_plan",
    "project.create_revision",
    "project.list_elements",
    "project.move_element",
    "project.rename_element",
    "project.set_visibility",
    "project.show_value",
    "rdl.list_dataset",
    "rdl.list_suite",
    "rdl.show_dataset",
    "rdl.show_release",
    "registry.describe_command",
    "registry.list_commands",
    "registry.show_manifest",
    "report.add_block",
    "report.add_page",
    "report.apply_style",
    "report.apply_template",
    "report.create_ppap",
    "report.create_report",
    "report.export_csv",
    "report.export_html",
    "report.export_pdf",
    "report.export_spreadsheet",
    "report.generate_report",
    "report.list_template",
    "report.remove_block",
    "report.remove_page",
    "report.save_style",
    "report.save_template",
    "report.set_block_style",
    "report.set_header_ppap",
    "report.set_style",
    "report.show_report",
    "report.show_style",
    "report.show_template",
    "unc.explain_result",
    "unc.list_contributor",
    "unc.show_contributor",
    "unc.show_instrument_model",
    "unc.show_model",
    "view.delete_view",
    "view.rename_view",
    "view.restore_view",
    "view.save_view",
    "view.set_colormap",
    "view.set_viewports",
];

/// What the steps of a run calculated with. Steps count from 1, in the order of the program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Calculated {
    /// The digest of the sources of the `fid` that ran it; `None` if that is not known.
    pub fid: Option<Digest>,
    /// Each calculation with its version, and the steps that used it.
    pub algorithms: BTreeMap<String, BTreeSet<usize>>,
    /// The steps that calculated and did not say with what.
    pub unnamed: BTreeSet<usize>,
}

/// A calculation that has another version than in the last run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalculated {
    /// Without its version.
    pub algorithm: String,
    pub now: String,
    pub was: String,
    pub steps: Vec<usize>,
}

/// What of a run is not as in the last run of its program, or may not be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub recalculated: Vec<Recalculated>,
    /// The steps of which nobody can tell.
    pub unjudged: BTreeSet<usize>,
}

/// `(name, version)` of an algorithm ID.
fn parts(id: &str) -> Option<(&str, &str)> {
    let (name, version) = id.split_once('@')?;
    let numbers = version.split('.').filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).count();
    let plain = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
    (numbers == 3 && version.matches('.').count() == 2 && plain && name.matches('.').count() >= 2)
        .then_some((name, version))
}

/// The calculations that `v` names, at any depth.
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

fn numbers(steps: &BTreeSet<usize>) -> CValue {
    CValue::Arr(steps.iter().map(|n| CValue::Num(*n as f64)).collect())
}

fn read_numbers(v: &CValue) -> Option<BTreeSet<usize>> {
    let CValue::Arr(steps) = v else { return None };
    let step = |v: &CValue| match v {
        CValue::Num(n) if *n >= 1.0 && n.fract() == 0.0 => Some(*n as usize),
        _ => None,
    };
    steps.iter().map(step).collect()
}

/// The JSON Schema of [`Calculated`].
pub(crate) const SCHEMA: &str = r#"{"type":"object","additionalProperties":false,"required":["algorithms","unnamed"],"description":"What the steps calculated with, for the next run of the program to compare: each calculation with its version and its steps, the steps that do not say it, and the digest of the sources of fid.","properties":{"algorithms":{"type":"object","maxProperties":200,"additionalProperties":{"type":"array","items":{"type":"integer","minimum":1}}},"fid":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$"},"unnamed":{"type":"array","items":{"type":"integer","minimum":1}}}}"#;

impl Calculated {
    /// Notes the step `index`, whose command is `def` and gave `result` and `events`.
    pub(crate) fn step(&mut self, index: usize, def: &CommandDef, result: &CValue, events: &[CValue]) {
        let mut named = BTreeSet::new();
        events.iter().chain([result]).for_each(|v| named_in(v, &mut named));
        if let ([one], true) = (def.algorithms.as_slice(), named.is_empty()) {
            named.insert(one.to_string());
        }
        // A command without a list can name one of its calculations and pass over the others.
        let silent =
            if def.algorithms.is_empty() { !NO_CALCULATION.contains(&def.id.as_str()) } else { named.is_empty() };
        if silent {
            self.unnamed.insert(index);
        }
        for algorithm in named {
            // What there is no room for is told as a step of which nobody can tell.
            if self.algorithms.len() < MAX_ALGORITHMS || self.algorithms.contains_key(&algorithm) {
                self.algorithms.entry(algorithm).or_default().insert(index);
            } else {
                self.unnamed.insert(index);
            }
        }
    }

    pub(crate) fn to_value(&self) -> CValue {
        let algorithms = self.algorithms.iter().map(|(id, steps)| (id.clone(), numbers(steps))).collect();
        let fid = self.fid.map(|d| ("fid", CValue::Str(d.as_str().to_owned())));
        let members = [("algorithms", CValue::Obj(algorithms)), ("unnamed", numbers(&self.unnamed))];
        CValue::Obj(members.into_iter().chain(fid).map(|(k, v)| (k.to_owned(), v)).collect())
    }

    pub(crate) fn read(v: &CValue) -> Option<Calculated> {
        let CValue::Obj(o) = v else { return None };
        let CValue::Obj(algorithms) = o.get("algorithms")? else { return None };
        let one = |(id, steps): (&String, &CValue)| Some((parts(id).map(|_| id.clone())?, read_numbers(steps)?));
        let fid = match o.get("fid") {
            None => None,
            Some(CValue::Str(d)) => Some(Digest::parse(d).ok()?),
            Some(_) => return None,
        };
        let unnamed = read_numbers(o.get("unnamed")?)?;
        (o.len() == 2 + usize::from(fid.is_some())).then_some(())?;
        Some(Calculated { fid, algorithms: algorithms.iter().map(one).collect::<Option<_>>()?, unnamed })
    }
}

/// What of `now` is not as in the last run, which calculated with `last`.
pub(crate) fn compare(last: &Calculated, now: &Calculated) -> Changed {
    let same_program = last.fid.is_some() && last.fid == now.fid;
    let mut out = Changed::default();
    if !same_program {
        out.unjudged.clone_from(&now.unnamed);
    }
    for (id, steps) in &now.algorithms {
        let Some((name, version)) = parts(id) else { continue };
        let was: Vec<&str> =
            last.algorithms.keys().filter_map(|b| parts(b)).filter(|(n, _)| *n == name).map(|b| b.1).collect();
        if was.is_empty() && !same_program {
            // The step may have calculated in another way before.
            out.unjudged.extend(steps);
        } else if !was.is_empty() && !was.contains(&version) {
            out.recalculated.push(Recalculated {
                algorithm: name.to_owned(),
                now: version.to_owned(),
                was: was.join(" and "),
                steps: steps.iter().copied().collect(),
            });
        }
    }
    for step in out.recalculated.iter().flat_map(|r| &r.steps) {
        out.unjudged.remove(step);
    }
    out
}

impl RunRecord {
    /// What of the run is not as in the last run of the program, as far as the run has come.
    pub fn changed(&self) -> Changed {
        match (&self.last_calculated, &self.calculated) {
            (Some(last), Some(now)) => compare(last, now),
            _ => Changed::default(),
        }
    }
}

/// The sentences for a person.
pub fn told(changed: &Changed) -> Option<String> {
    /// Of steps and of calculations, so that the whole fits into a note.
    const SHOWN: (usize, usize) = (3, 2);
    let which = |steps: &[usize]| {
        let shown: Vec<String> = steps.iter().take(SHOWN.0).map(usize::to_string).collect();
        let what = if steps.len() == 1 { "step" } else { "steps" };
        format!("{what} {}{}", shown.join(", "), if steps.len() > SHOWN.0 { " and others" } else { "" })
    };
    let mut said = Vec::new();
    if !changed.recalculated.is_empty() {
        let one = |c: &Recalculated| format!("{} with {} {} instead of {}", which(&c.steps), c.algorithm, c.now, c.was);
        let all: Vec<String> = changed.recalculated.iter().take(SHOWN.1).map(one).collect();
        let more = changed.recalculated.len().saturating_sub(SHOWN.1);
        let more = if more > 0 { format!("; {more} more calculations have changed") } else { String::new() };
        said.push(format!("This version of fid calculates otherwise than the last run: {}{more}.", all.join("; ")));
    }
    if !changed.unjudged.is_empty() {
        let steps: Vec<usize> = changed.unjudged.iter().copied().collect();
        said.push(format!(
            "The last run was made with another version of fid, and nobody can tell whether {} still calculate{} as then.",
            which(&steps),
            if steps.len() == 1 { "s" } else { "" }
        ));
    }
    (!said.is_empty()).then(|| {
        said.push("Values can differ, so compare one part again.".to_owned());
        said.join(" ")
    })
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

    fn with(fid: u8, algorithms: &[(&str, &[usize])], unnamed: &[usize]) -> Calculated {
        Calculated {
            fid: (fid > 0).then(|| Digest::from_bytes([fid; 32])),
            algorithms: algorithms.iter().map(|(id, s)| ((*id).to_owned(), s.iter().copied().collect())).collect(),
            unnamed: unnamed.iter().copied().collect(),
        }
    }

    /// The versions decide where they are known, and the program itself where they are not.
    #[test]
    fn what_changed_and_what_nobody_can_tell() {
        let last = with(1, &[("fit.a.b@1.0.0", &[1]), ("geo.c.d@1.0.0", &[2])], &[3]);
        let steps = |now: &Calculated| {
            let c = compare(&last, now);
            let anew: Vec<_> = c.recalculated.iter().map(|r| format!("{} {} {}", r.algorithm, r.was, r.now)).collect();
            (anew.join(","), c.unjudged.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(steps(&last), (String::new(), vec![]));
        let named = [("fit.a.b@1.0.0", &[1][..]), ("geo.c.d@1.1.0", &[2])];
        assert_eq!(steps(&with(1, &named, &[3])), ("geo.c.d 1.0.0 1.1.0".into(), vec![]));
        assert_eq!(steps(&with(2, &named, &[3])), ("geo.c.d 1.0.0 1.1.0".into(), vec![3]));
        // Another method of the same program was asked for by a value; of another program nobody can tell.
        let other = [("fit.a.robust@1.0.0", &[1][..]), ("geo.c.d@1.0.0", &[2])];
        assert_eq!(steps(&with(1, &other, &[3])), (String::new(), vec![]));
        assert_eq!(steps(&with(2, &other, &[3])), (String::new(), vec![1, 3]));
        // That a step changed is enough to know.
        assert_eq!(steps(&with(2, &named, &[2, 3])), ("geo.c.d 1.0.0 1.1.0".into(), vec![3]));
        // A run that does not know its program is not taken for one of the same.
        let unknown = with(0, &[], &[1]);
        assert_eq!(compare(&unknown, &unknown).unjudged.len(), 1);
    }

    /// A list in the registry says what a command has, and its result what it used.
    #[test]
    fn a_step_calculated_with_what_its_result_names() {
        let def = |id: &str, algorithms: &str| {
            let text = crate::inputs::DEF.replace("{ROWS}", crate::inputs::ROWS).replace("{CALCULATED}", SCHEMA);
            let text = text.replace(r#""algorithms":[]"#, &format!(r#""algorithms":[{algorithms}]"#));
            let mut def = CommandDef::from_value(fid_canon::parse(text.as_bytes()).unwrap()).unwrap();
            id.clone_into(&mut def.id);
            def
        };
        let (one, two) = (r#""fit.a.b@1.0.0""#, r#""fit.a.b@1.0.0","fit.a.c@1.1.0""#);
        let named = fid_canon::parse(br#"{"by":"fit.a.c@1.1.0"}"#).unwrap();
        for (id, list, result, algorithms, unnamed) in [
            ("fit.x", one, &CValue::Null, "fit.a.b@1.0.0", false),
            ("fit.x", two, &CValue::Null, "", true),
            ("fit.x", two, &named, "fit.a.c@1.1.0", false),
            // Nobody knows whether that is all.
            ("compare.x", "", &named, "fit.a.c@1.1.0", true),
            ("compare.x", "", &CValue::Null, "", true),
            ("import.results_csv", "", &CValue::Null, "", false),
        ] {
            for in_event in [false, true] {
                let mut c = Calculated::default();
                let (result, events) = if in_event { (&CValue::Null, vec![result.clone()]) } else { (result, vec![]) };
                c.step(4, &def(id, list), result, &events);
                let got: Vec<_> = c.algorithms.into_keys().collect();
                assert_eq!((got.join(" ").as_str(), c.unnamed.contains(&4)), (algorithms, unnamed), "{id} {list}");
            }
        }
    }

    #[test]
    fn it_reads_back() {
        for one in [with(0, &[], &[]), with(7, &[("a.b.c@1.2.0", &[7, 9])], &[1, 2])] {
            assert_eq!(Calculated::read(&one.to_value()), Some(one));
        }
        for bad in
            [r#"{"algorithms":{}}"#, r#"{"algorithms":{"x":[1]},"unnamed":[]}"#, r#"{"algorithms":{},"unnamed":[0]}"#]
        {
            assert_eq!(Calculated::read(&fid_canon::parse(bad.as_bytes()).unwrap()), None, "{bad}");
        }
    }

    #[test]
    fn the_sentence_names_steps_and_versions() {
        let one = |algorithm: &str, steps: &[usize]| Recalculated {
            algorithm: algorithm.to_owned(),
            now: "1.2.0".to_owned(),
            was: "1.1.0".to_owned(),
            steps: steps.to_vec(),
        };
        let all = |recalculated: &[Recalculated], unjudged: &[usize]| {
            told(&Changed { recalculated: recalculated.to_vec(), unjudged: unjudged.iter().copied().collect() })
        };
        assert_eq!(all(&[], &[]), None);
        let said = all(&[one("align.rps.classic", &[3]), one("fit.a.b", &[1, 2, 4, 5])], &[]).unwrap();
        let steps = "step 3 with align.rps.classic 1.2.0 instead of 1.1.0; steps 1, 2, 4 and others";
        assert!(said.contains(steps) && !said.contains("nobody"), "{said}");
        let said = all(&[], &[2]).unwrap();
        assert!(said.contains("whether step 2 still calculates as then") && !said.contains("otherwise"), "{said}");
        // It fits into a note with long names too.
        let long = one(&format!("fit.{}.b", "a".repeat(30)), &[10_001, 10_002, 10_003, 10_004]);
        let said = all(&vec![long; 5], &[10_001, 10_002, 10_003, 10_004]).unwrap();
        assert!(said.contains("whether steps 10001, 10002, 10003 and others still calculate as then"), "{said}");
        assert!(said.len() <= crate::record::MAX_NOTE, "{}", said.len());
    }
}
