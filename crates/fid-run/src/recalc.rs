//! Whether a program calculates otherwise than in its last runs (decision D-125, 13).
//!
//! A new version of `fid` can bring a new version of a calculation. The next part of a recorded program would then
//! get, for example, another origin than the parts before it, and nothing would say so. So a run notes what each of
//! its steps calculated with ([`Calculated`]), and the next run compares. What differs is told.
//!
//! **Each step is compared with the last run that carried it out.** The last run may have gone another way, past a
//! step of a branch that it did not take. So the record of a run takes over what is known of every step from the last
//! run ([`Calculated::after`]), and that run had it from the one before.
//!
//! **What a step calculated with** is what its result names, `<module>.<feature>.<method>@<version>`. The registry
//! lists for a command every calculation that it has, of which one call may use one; that list counts only if it has
//! a single entry.
//!
//! **What cannot be judged is told too.** Many commands have no calculation in the registry. Their results name none,
//! or perhaps not all. Whether such a step gives other values now, nobody can tell; that the program is another one is
//! seen by the digest of its sources. So the first run of the step with another `fid` says it. An import and an export
//! are of that kind: they read and write numbers and turn units into others. [`NO_CALCULATION`] has the commands that
//! hand on what they got. A command that nobody has thought of counts as one that calculates.

use fid_canon::CValue;
use fid_program::Uuid7;
use fid_registry::CommandDef;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The code of the note.
pub const ALGORITHM_CHANGED: &str = "algorithm_changed";

/// The commands of programs whose registry row lists no calculation because they have none: they name, order, choose
/// or show things. What they hand on has the values that it had. A report shows values of the project, which stay
/// what they are.
pub const NO_CALCULATION: &[&str] = &[
    "align.create_group",
    "align.delete_alignment",
    "align.edit_group",
    "align.get_alignment",
    "align.get_diagnostics",
    "align.get_residuals",
    "align.set_active",
    "cloud.group_clouds",
    "decide.list_rule",
    "geo.assign_group",
    "geo.assign_layer",
    "geo.create_group",
    "geo.create_layer",
    "geo.delete_group",
    "geo.delete_layer",
    "geo.hide_layer",
    "geo.rename_group",
    "geo.rename_layer",
    "geo.show_layer",
    "geo.verify_chunks",
    "migrate.adopt_form_map",
    "migrate.check_form_map",
    "migrate.check_source",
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

/// What one step calculated with when it was last carried out.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Way {
    /// The digest of the sources of the `fid` that did it last; `None` if that is not known.
    pub fid: Option<Digest>,
    /// The version of each calculation, by its name without the version.
    pub algorithms: BTreeMap<String, String>,
    /// It calculated and did not say with what, or perhaps not all.
    pub unnamed: bool,
}

/// What the steps of a program calculated with. A step that is not here has not calculated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Calculated {
    pub steps: BTreeMap<Uuid7, Way>,
    /// The calculations that a run of an older build names, with their versions. It does not say of which steps, so
    /// this holds for every step that is not in `steps`.
    pub older: Option<BTreeSet<String>>,
}

/// A calculation that has another version than when its steps were last carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalculated {
    /// Without its version.
    pub algorithm: String,
    pub now: String,
    pub was: String,
    /// From 1, in the order of the program.
    pub steps: BTreeSet<usize>,
}

/// What of a run is not as in the runs before it, or may not be. Steps count from 1, in the order of the program.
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

/// The JSON Schema of [`Calculated`].
pub(crate) const SCHEMA: &str = r#"{"type":"object","additionalProperties":false,"required":["steps"],"description":"What the steps calculated with, for the next run of the program to compare. Each row has the steps that calculated alike: with these calculations and versions, by the fid with this digest of its sources; unnamed if they do not say all of it. older has the calculations of a run by a build that did not note them step by step.","properties":{"older":{"type":"array","maxItems":100000,"items":{"type":"string"}},"steps":{"type":"array","maxItems":100000,"items":{"type":"object","additionalProperties":false,"required":["algorithms","steps","unnamed"],"properties":{"algorithms":{"type":"array","maxItems":1000,"items":{"type":"string"}},"fid":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$"},"steps":{"type":"array","minItems":1,"maxItems":100000,"items":{"type":"string"}},"unnamed":{"type":"boolean"}}}}}}"#;

fn strings<'a>(all: impl Iterator<Item = &'a String>) -> CValue {
    CValue::Arr(all.cloned().map(CValue::Str).collect())
}

fn read_strings(v: &CValue) -> Option<Vec<&str>> {
    let CValue::Arr(all) = v else { return None };
    all.iter().map(|v| if let CValue::Str(s) = v { Some(s.as_str()) } else { None }).collect()
}

impl Calculated {
    /// Notes that the program with the sources `fid` carried out the step `id`, whose command `def` gave `result`
    /// and `events`.
    pub(crate) fn step(
        &mut self,
        id: Uuid7,
        fid: Option<Digest>,
        def: &CommandDef,
        result: &CValue,
        events: &[CValue],
    ) {
        let mut named = BTreeSet::new();
        events.iter().chain([result]).for_each(|v| named_in(v, &mut named));
        if let ([one], true) = (def.algorithms.as_slice(), named.is_empty()) {
            named.insert(one.to_string());
        }
        // A command without a list can name one of its calculations and pass over the others.
        let unnamed =
            if def.algorithms.is_empty() { !NO_CALCULATION.contains(&def.id.as_str()) } else { named.is_empty() };
        if !unnamed && named.is_empty() {
            return;
        }
        // In a loop a step comes more than once.
        let way = self.steps.entry(id).or_default();
        way.fid = fid;
        way.unnamed |= unnamed;
        way.algorithms.extend(named.iter().filter_map(|a| parts(a)).map(|(n, v)| (n.to_owned(), v.to_owned())));
    }

    /// What is known of the steps once `run` has followed on `self`: of a step that it carried out what it did, and
    /// of every other step what was known before. A calculation that the step did not use this time stays too: it can
    /// come again with the next values.
    pub(crate) fn after(mut self, run: &Calculated) -> Calculated {
        for (id, now) in &run.steps {
            let way = self.steps.entry(*id).or_default();
            way.fid = now.fid;
            way.unnamed = now.unnamed;
            way.algorithms.extend(now.algorithms.iter().map(|(n, v)| (n.clone(), v.clone())));
        }
        if run.older.is_some() {
            self.older.clone_from(&run.older);
        }
        self
    }

    /// What a run of an older build calculated with, by the `events` of its branch.
    pub(crate) fn of_older_build<'a>(events: impl Iterator<Item = &'a CValue>) -> Calculated {
        let mut named = BTreeSet::new();
        events.for_each(|e| named_in(e, &mut named));
        Calculated { steps: BTreeMap::new(), older: Some(named) }
    }

    pub(crate) fn to_value(&self) -> CValue {
        // Most steps of a program are alike, so each row holds many.
        let mut rows: BTreeMap<&Way, Vec<&Uuid7>> = BTreeMap::new();
        for (id, way) in &self.steps {
            rows.entry(way).or_default().push(id);
        }
        let row = |(way, ids): (&Way, Vec<&Uuid7>)| {
            let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
            let algorithms: Vec<String> = way.algorithms.iter().map(|(n, v)| format!("{n}@{v}")).collect();
            let fid = way.fid.map(|d| ("fid", CValue::Str(d.as_str().to_owned())));
            let members = [
                ("algorithms", strings(algorithms.iter())),
                ("steps", strings(ids.iter())),
                ("unnamed", CValue::Bool(way.unnamed)),
            ];
            CValue::Obj(members.into_iter().chain(fid).map(|(k, v)| (k.to_owned(), v)).collect())
        };
        let steps = ("steps".to_owned(), CValue::Arr(rows.into_iter().map(row).collect()));
        let older = self.older.as_ref().map(|all| ("older".to_owned(), strings(all.iter())));
        CValue::Obj([steps].into_iter().chain(older).collect())
    }

    pub(crate) fn read(v: &CValue) -> Option<Calculated> {
        let CValue::Obj(o) = v else { return None };
        let CValue::Arr(rows) = o.get("steps")? else { return None };
        let mut steps = BTreeMap::new();
        for row in rows {
            let CValue::Obj(row) = row else { return None };
            let fid = match row.get("fid") {
                None => None,
                Some(CValue::Str(d)) => Some(Digest::parse(d).ok()?),
                Some(_) => return None,
            };
            let named = read_strings(row.get("algorithms")?)?;
            let algorithms: Option<_> =
                named.into_iter().map(|a| parts(a).map(|(n, v)| (n.to_owned(), v.to_owned()))).collect();
            let CValue::Bool(unnamed) = row.get("unnamed")? else { return None };
            let way = Way { fid, algorithms: algorithms?, unnamed: *unnamed };
            for id in read_strings(row.get("steps")?)? {
                // A step in two rows would have calculated in two ways.
                if steps.insert(Uuid7::parse(id)?, way.clone()).is_some() {
                    return None;
                }
            }
        }
        let named = |v: &CValue| read_strings(v).map(|all| all.into_iter().map(str::to_owned).collect());
        let older = match o.get("older") {
            None => None,
            Some(v) => Some(named(v)?),
        };
        (o.len() == 1 + usize::from(older.is_some())).then_some(Calculated { steps, older })
    }
}

/// What a step that no run has carried out yet is compared with: all others. A new version of the program can have the
/// same step under a new ID, and then a change of `fid` would go by in silence. So it counts as made by another `fid`
/// if one of the others was, and has a calculation in the version of the others, in that of `now` if one has it.
fn of_other_steps(last: &Calculated, now: &Way) -> Way {
    let mut out = Way { fid: now.fid, ..Way::default() };
    if last.steps.values().any(|way| way.fid.is_none() || way.fid != now.fid) {
        out.fid = None;
    }
    for (name, version) in last.steps.values().flat_map(|way| &way.algorithms) {
        let known = out.algorithms.entry(name.clone()).or_insert_with(|| version.clone());
        if now.algorithms.get(name) == Some(version) {
            known.clone_from(version);
        }
    }
    out
}

/// What of `now` is not as when its steps were last carried out, of which `last` is known. `place` gives the number of
/// a step.
pub(crate) fn compare(last: &Calculated, now: &Calculated, place: &BTreeMap<Uuid7, usize>) -> Changed {
    let mut anew: BTreeMap<(&str, &str, String), BTreeSet<usize>> = BTreeMap::new();
    let mut unjudged = BTreeSet::new();
    let older: Option<Way> = last.older.as_ref().map(|all| Way {
        algorithms: all.iter().filter_map(|a| parts(a)).map(|(n, v)| (n.to_owned(), v.to_owned())).collect(),
        ..Way::default()
    });
    for (id, way) in &now.steps {
        let Some(index) = place.get(id) else { continue };
        let was = match last.steps.get(id).or(older.as_ref()) {
            Some(was) => was,
            None => &of_other_steps(last, way),
        };
        let same_program = was.fid.is_some() && was.fid == way.fid;
        let mut told = false;
        let mut open = way.unnamed && !same_program;
        for (name, version) in &way.algorithms {
            match was.algorithms.get(name) {
                Some(before) if before != version => {
                    anew.entry((name, version, before.clone())).or_default().insert(*index);
                    told = true;
                }
                Some(_) => {}
                // The step may have calculated in another way before.
                None => open |= !same_program,
            }
        }
        if open && !told {
            unjudged.insert(*index);
        }
    }
    let one = |((name, now, was), steps): ((&str, &str, String), BTreeSet<usize>)| Recalculated {
        algorithm: name.to_owned(),
        now: now.to_owned(),
        was,
        steps,
    };
    Changed { recalculated: anew.into_iter().map(one).collect(), unjudged }
}

/// The sentences for a person.
pub fn told(changed: &Changed) -> Option<String> {
    /// Of steps and of calculations, so that the whole fits into a note.
    const SHOWN: (usize, usize) = (3, 2);
    let which = |steps: &BTreeSet<usize>| {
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
        said.push(format!("This version of fid calculates otherwise than the runs before: {}{more}.", all.join("; ")));
    }
    if !changed.unjudged.is_empty() {
        said.push(format!(
            "Earlier runs were made with another version of fid, and nobody can tell whether {} still calculate{} as then.",
            which(&changed.unjudged),
            if changed.unjudged.len() == 1 { "s" } else { "" }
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

    fn id(n: usize) -> Uuid7 {
        Uuid7::from_parts(1, [u8::try_from(n).unwrap(); 10])
    }

    /// Steps by number, each with its calculations; one that ends with `?` does not say all.
    fn with(fid: u8, steps: &[(usize, &str)]) -> Calculated {
        let way = |text: &str| Way {
            fid: (fid > 0).then(|| Digest::from_bytes([fid; 32])),
            algorithms: text
                .trim_end_matches('?')
                .split_whitespace()
                .map(|a| parts(a).unwrap())
                .map(|(n, v)| (n.to_owned(), v.to_owned()))
                .collect(),
            unnamed: text.ends_with('?'),
        };
        Calculated { steps: steps.iter().map(|(n, text)| (id(*n), way(text))).collect(), older: None }
    }

    /// `name was now steps; ..` and the steps of which nobody can tell.
    fn seen(last: &Calculated, now: &Calculated) -> (String, Vec<usize>) {
        let place = (1..100).map(|n| (id(n), n)).collect();
        let c = compare(last, now, &place);
        let one = |r: &Recalculated| format!("{} {} {} {:?}", r.algorithm, r.was, r.now, r.steps);
        (c.recalculated.iter().map(one).collect::<Vec<_>>().join("; "), c.unjudged.into_iter().collect())
    }

    /// The versions decide where they are known, and the program itself where they are not.
    #[test]
    fn what_changed_and_what_nobody_can_tell() {
        let last = with(1, &[(1, "fit.a.b@1.0.0"), (2, "geo.c.d@1.0.0"), (3, "?")]);
        let none = || (String::new(), vec![]);
        assert_eq!(seen(&last, &last), none());
        let anew = [(1, "fit.a.b@1.0.0"), (2, "geo.c.d@1.1.0"), (3, "?")];
        let told = || "geo.c.d 1.0.0 1.1.0 {2}".to_owned();
        assert_eq!(seen(&last, &with(1, &anew)), (told(), vec![]));
        assert_eq!(seen(&last, &with(2, &anew)), (told(), vec![3]));
        // Another method of the same program was asked for by a value; of another program nobody can tell.
        let other = [(1, "fit.a.robust@1.0.0"), (2, "geo.c.d@1.0.0"), (3, "?")];
        assert_eq!(seen(&last, &with(1, &other)), none());
        assert_eq!(seen(&last, &with(2, &other)), (String::new(), vec![1, 3]));
        // That a step changed is enough to know.
        assert_eq!(seen(&last, &with(2, &[(2, "geo.c.d@1.1.0?"), (3, "?")])), (told(), vec![3]));
        // The first run at all has nothing to be compared with.
        assert_eq!(seen(&with(1, &[]), &with(2, &[(4, "?")])), none());
        // A run that does not know its program is not taken for one of the same.
        assert_eq!(seen(&with(0, &[(1, "?")]), &with(0, &[(1, "?")])).1, [1]);
    }

    /// A new version of the program can have its steps under new IDs. They are compared with all that is known.
    #[test]
    fn a_step_with_a_new_id_hides_no_change() {
        let last = with(1, &[(1, "?"), (2, "fit.a.b@1.0.0"), (3, "fit.a.b@1.0.0")]);
        let anew = with(2, &[(11, "?"), (12, "fit.a.b@1.1.0"), (13, "fit.a.b@1.1.0?")]);
        assert_eq!(seen(&last, &anew), ("fit.a.b 1.0.0 1.1.0 {12, 13}".into(), vec![11]));
        // With the same program nothing is said, and later nothing again.
        assert_eq!(seen(&last, &with(1, &[(11, "?"), (12, "fit.a.b@1.0.0")])), (String::new(), vec![]));
        let known = last.after(&anew);
        assert_eq!(seen(&known, &anew), (String::new(), vec![]));
        // One that comes later still says it once, though the runs before had the new program already.
        assert_eq!(seen(&known, &with(2, &[(14, "?"), (15, "fit.a.b@1.1.0")])), (String::new(), vec![14]));
    }

    /// A run that goes past a step says nothing of it, so the step is compared with the run that carried it out.
    #[test]
    fn a_run_that_goes_past_a_step_hides_no_change() {
        let first = with(1, &[(1, "?"), (2, "?"), (3, "fit.a.b@1.0.0"), (4, "fit.a.b@1.0.0")]);
        // The new program took another way: past 2 and 3, and with another method in 4.
        let past = with(2, &[(1, "?"), (4, "fit.a.robust@1.0.0")]);
        assert_eq!(seen(&first, &past), (String::new(), vec![1, 4]));
        let known = first.after(&past);
        let whole = with(2, &[(1, "?"), (2, "?"), (3, "fit.a.b@1.1.0"), (4, "fit.a.b@1.1.0")]);
        assert_eq!(seen(&known, &whole), ("fit.a.b 1.0.0 1.1.0 {3, 4}".into(), vec![2]));
        let known = known.after(&whole);
        assert_eq!(seen(&known, &whole), (String::new(), vec![]));
        assert_eq!(seen(&known, &past), (String::new(), vec![]));
    }

    /// A run of an older build names calculations and not the steps.
    #[test]
    fn a_run_of_an_older_build_is_compared_by_name() {
        let events = [fid_canon::parse(br#"{"body":{"by":"fit.a.b@1.0.0"}}"#).unwrap()];
        let older = Calculated::of_older_build(events.iter());
        let now = with(2, &[(1, "fit.a.b@1.1.0"), (2, "?"), (3, "geo.c.d@1.0.0")]);
        let told = ("fit.a.b 1.0.0 1.1.0 {1}".to_owned(), vec![2, 3]);
        assert_eq!(seen(&older, &now), told);
        // It holds for the steps that no newer run has carried out.
        let known = Calculated::default().after(&older).after(&with(2, &[(2, "?")]));
        assert_eq!(seen(&known, &now), (told.0, vec![3]));
        assert_eq!(Calculated::read(&known.to_value()), Some(known));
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
            // An import reads numbers and turns units into others.
            ("import.results_csv", "", &CValue::Null, "", true),
            ("project.create_group", "", &CValue::Null, "", false),
        ] {
            for in_event in [false, true] {
                let mut c = Calculated::default();
                let fid = Some(Digest::from_bytes([1; 32]));
                let (result, events) = if in_event { (&CValue::Null, vec![result.clone()]) } else { (result, vec![]) };
                c.step(self::id(4), fid, &def(id, list), result, &events);
                let way = c.steps.remove(&self::id(4));
                assert_eq!(way.is_none(), algorithms.is_empty() && !unnamed, "{id} {list}");
                let way = way.unwrap_or_default();
                let got: Vec<_> = way.algorithms.iter().map(|(n, v)| format!("{n}@{v}")).collect();
                assert_eq!((got.join(" ").as_str(), way.unnamed), (algorithms, unnamed), "{id} {list}");
            }
        }
    }

    #[test]
    fn it_reads_back() {
        for one in [with(0, &[]), with(7, &[(1, "a.b.c@1.2.0 a.b.d@1.0.0?"), (2, "?"), (3, "?")])] {
            assert_eq!(Calculated::read(&one.to_value()), Some(one));
        }
        let row =
            |algorithm: &str| format!(r#"{{"algorithms":["{algorithm}"],"steps":["{}"],"unnamed":false}}"#, id(1));
        let good = row("a.b.c@1.0.0");
        for (rows, reads) in [(good.clone(), true), (format!("{good},{good}"), false), (row("x"), false)] {
            let text = format!(r#"{{"steps":[{rows}]}}"#);
            assert_eq!(Calculated::read(&fid_canon::parse(text.as_bytes()).unwrap()).is_some(), reads, "{text}");
        }
    }

    #[test]
    fn the_sentence_names_steps_and_versions() {
        let one = |algorithm: &str, steps: &[usize]| Recalculated {
            algorithm: algorithm.to_owned(),
            now: "1.2.0".to_owned(),
            was: "1.1.0".to_owned(),
            steps: steps.iter().copied().collect(),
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
