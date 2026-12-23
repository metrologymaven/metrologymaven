//! A report that a step of a program run writes (decision D-125): it shows the part of the run and
//! nothing of the recorded part.

use super::bad;
use super::data::was_outside;
use super::omit::{Omissions, Shown};
use super::scans::{length, Facts};
use crate::run_stage::OwnRun;
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_fit::contract::FittedFeature;
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_program::interp::links::is_identity;
use fid_program::{Binding, BoundValue};
use fid_project::{Tree, Uuid};
use fid_run::play::answer::OPERATOR_ANSWERED;
use fid_run::play::results::{Made, Origin};
use fid_types::PrincipalKind;
use std::collections::{BTreeMap, BTreeSet};

/// Most features that a report lists; it says how many there are.
pub(super) const MAX_FEATURES: usize = 500;

/// What the report of a run takes from the elements of the project besides its features.
pub(super) struct OfRun {
    pub stage: Uuid,
    /// The distances and angles that were measured on this part: they are among the values, compared with their limits.
    pub relations: BTreeSet<Uuid>,
    /// Sets of points and whatever else the report has no place for.
    pub others: BTreeSet<Uuid>,
}

/// The run of a report, with what the program made in it so far.
pub(super) struct RunPart {
    pub run: OwnRun,
    /// The features, what was measured between them, and the elements without a value: those first, then in the
    /// order in which a person counts.
    pub features: Vec<Made>,
    /// What a comparison with one of these elements has to say of it.
    remarks: BTreeMap<Uuid, String>,
    /// What of the elements belongs to the run and is not among `features`.
    pub of_run: OfRun,
    /// The characteristics that another part has a value of and the run has none, if it has any.
    missing: Vec<String>,
    /// Whether the run was given values, such as coordinates, and not only elements that it names.
    given: bool,
    /// The distances and angles of `features` that have a value and are not among the values of the report, since it is
    /// not known that they were measured on this part. Each with a note if it is outside its limits, those first.
    not_values: Vec<(String, Option<String>)>,
    /// Those distances and angles, and the ones that somebody left out.
    pub results: [Vec<Shown>; 2],
    /// What the file says against the serial of the run.
    other_part: Option<String>,
    /// What steps of the run asked: the name of the field, and what was entered by whom.
    answers: Vec<(String, String)>,
}

impl RunPart {
    pub(super) fn read(
        run: OwnRun,
        tree: &Tree,
        view: &dyn StateView,
        omitted: &Omissions,
    ) -> Result<RunPart, BusError> {
        let features = crate::run_results::elements(tree, view, &run)?;
        // Clouds are in no stage: what a scan command made before the run is another part's or shared.
        let earlier = view.project_events().get(..run.before).unwrap_or_default();
        let earlier = earlier.iter().flat_map(|(_, event)| crate::scan::outputs(event.body()));
        let mut remarks: BTreeMap<Uuid, String> = earlier.map(|id| (id, BEFORE.to_owned())).collect();
        let given = given_values(run.record.binding());
        let said = features.iter().map(|e| (Uuid::parse(&e.element), origin(e, given)));
        remarks.extend(said.filter_map(|(id, remark)| Some((id.ok()?, remark?.to_owned()))));
        // What a step of the run calculated from such a scan is no more of this part than the scan.
        for (_, event) in view.project_events().get(run.before..).unwrap_or_default() {
            let of: Vec<Option<String>> =
                crate::scan::worked_on(event.body()).iter().map(|scan| remarks.get(scan).cloned()).collect();
            let made = crate::scan::outputs(event.body());
            // A place of the program that the run has read on its own scan has a value of this part now.
            made.iter().for_each(|id| drop(remarks.remove(id)));
            remarks.extend(handed_on(&of, &made));
        }
        let missing = missing(tree, view, &run.stage)?;
        let other_part = crate::part_names::other_part(tree, view, &run.stage, &run.record)?;
        let answers = answers(&run, view);
        let (of_run, features) = shared_out(run.stage, features);
        let mut features = listed(features);
        let mut results = [vec![], vec![]];
        for e in features.iter().filter(|e| e.kind.starts_with("relation.")) {
            let Ok(id) = Uuid::parse(&e.element) else { continue };
            let slot = tree.element(&id).and_then(|element| element.slots().get(&run.stage));
            let bad = was_outside(view, slot.and_then(|slot| slot.digest))?;
            results[usize::from(omitted.has(&id))].push(Shown { id, name: e.name.clone(), also: None, bad });
        }
        features.retain(|e| !Uuid::parse(&e.element).is_ok_and(|id| omitted.has(&id)));
        let mut not_values = Vec::new();
        for e in features.iter().filter(|e| e.kind.starts_with("relation.") && e.current && e.value.is_some()) {
            let element = Uuid::parse(&e.element).ok().and_then(|id| tree.element(&id));
            let slot = element.and_then(|element| element.slots().get(&run.stage));
            let outside = was_outside(view, slot.and_then(|slot| slot.digest))?;
            // What the program has written into it is the same in every run. Only a bad one is worth a line in each.
            if outside.is_none() && origin(e, given).is_some_and(|remark| remark.ends_with(NOT_MEASURED)) {
                continue;
            }
            not_values.push((e.name.clone(), outside));
        }
        not_values.sort_by_key(|(_, outside)| outside.is_none());
        Ok(RunPart { run, features, remarks, of_run, missing, given, not_values, results, other_part, answers })
    }

    /// One feature in the words of [`HEADER`].
    pub(super) fn row(&self, e: &Made) -> Result<[String; 5], BusError> {
        let mut row = row(e, self.given)?;
        // The first page says it of the same value.
        let [shown, _] = &self.results;
        let outside = |one: &&Shown| one.id.to_string() == e.element && one.bad.is_some();
        if shown.iter().any(|one| outside(&one)) {
            row = row.map(|text| match text.strip_suffix(NOT_COMPARED) {
                Some(asked) => format!("{asked}Outside its limits."),
                None => text,
            });
        }
        Ok(row)
    }

    /// Why the points of `scan` were perhaps not measured on this part.
    pub(super) fn remark(&self, scan: &Uuid) -> Option<&str> {
        self.remarks.get(scan).map(String::as_str)
    }

    /// The scan results that steps of the run made, by the outputs that their events name.
    pub(super) fn compared(&self, view: &dyn StateView) -> BTreeSet<Uuid> {
        let own = view.project_events().get(self.run.before..).unwrap_or_default();
        own.iter().flat_map(|(_, event)| crate::scan::outputs(event.body())).collect()
    }

    /// What a person should know first of the run, before any number.
    pub(super) fn first(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.other_part.iter().cloned().collect();
        lines.extend(fid_run::play::state::twice(self.run.record.same_files()));
        lines.extend(self.run.record.changed().map(str::to_owned));
        if self.run.record.trial() {
            lines.push(
                "This is a trial: the program of the run was not released, so nobody answers for its steps.".to_owned(),
            );
        }
        if self.run.record.use_recorded_inputs() {
            lines.push(
                "The run was allowed to read the files of the recorded part. Its results may be of that part."
                    .to_owned(),
            );
        }
        if !self.missing.is_empty() {
            /// They are named nowhere else in the report.
            const NAMES: usize = 100;
            let rows = self.missing.iter().map(|name| (Some(name.as_str()), None));
            let names = super::about::listed(rows, self.missing.len(), "of this name", NAMES);
            let (n, have) = match self.missing.len() {
                1 => ("1 characteristic".to_owned(), "has"),
                n => (format!("{n} characteristics"), "have"),
            };
            lines.push(format!("{n} {have} a value for another part in this project, but none in this run: {names}."));
        }
        if !self.not_values.is_empty() {
            // Every one that is outside its limits is named.
            let names = self.not_values.iter().map(|(name, outside)| (Some(name.as_str()), outside.clone()));
            let outside = self.not_values.iter().filter(|(_, outside)| outside.is_some()).count();
            let most = outside.max(super::about::MAX_NAMES);
            let names = super::about::listed(names, self.not_values.len(), "of this name", most);
            let (what, its) = match self.not_values.len() {
                1 => ("1 distance or angle is".to_owned(), "it was"),
                n => (format!("{n} distances or angles are"), "they were"),
            };
            lines.push(format!(
                "{what} not among the values, because this report cannot say that {its} measured on this part: \
                 {names}. See the remarks in \"Features, distances and angles\"."
            ));
        }
        let missing = self.features.iter().filter(|e| !e.current).count();
        if missing > 0 {
            let what = if missing == 1 { "element has" } else { "elements have" };
            lines.push(format!("{missing} {what} no valid value: see \"Features, distances and angles\"."));
        }
        lines
    }

    /// The remark on what a scan was compared with. Nobody can tell the nominal of a program from the scan of a
    /// part that somebody shared in its place.
    pub(super) fn of_reference(&self, reference: &Uuid) -> Option<&str> {
        let remark = self.remark(reference)?;
        if remark.contains(BEFORE) || remark.starts_with(FROM) {
            return Some(remark);
        }
        (remark == OF_PROGRAM).then_some(SAME_FOR_ALL)
    }

    /// What the part was called when the run started.
    pub(super) fn subject(&self) -> String {
        let serial = self.run.record.serial().unwrap_or("none was given for the run");
        format!("Serial: {serial}")
    }

    pub(super) fn facts(&self) -> Facts {
        let record = &self.run.record;
        let version = record.program_version().map_or_else(|| "a draft".to_owned(), |v| format!("version {v}"));
        [
            ("Program run", record.run_id().to_string()),
            ("Program", format!("{}, {version}", record.program_id())),
            ("Digest of the program", record.program_digest().as_str().to_owned()),
            (
                "Written",
                "By a step of the run, before the run ended. The state of the run is in the project: \
                 fid program get-run-state."
                    .to_owned(),
            ),
        ]
        .map(|(what, is)| (what.to_owned(), is.into()))
        .into_iter()
        .chain(self.answers.iter().map(|(what, is)| (what.clone(), is.clone().into())))
        .collect()
    }
}

/// Most answers that a report lists; the project holds them all.
const MAX_ANSWERS: usize = 100;

/// What the steps of the run asked and what was answered. No program measured that, so each says who entered it:
/// everything on the branch of a run is of the one who started it.
fn answers(run: &OwnRun, view: &dyn StateView) -> Vec<(String, String)> {
    let by = run.record.principal();
    let who = match by.kind {
        PrincipalKind::Agent => "the assistant ",
        PrincipalKind::Script => "a script of ",
        _ => "",
    };
    let who = format!("{who}{}", super::about::claim(by.id.as_str()));
    let own = view.project_events().get(run.before..).unwrap_or_default();
    let given = own.iter().filter(|(_, e)| e.type_id().as_str() == OPERATOR_ANSWERED).filter_map(|(_, e)| {
        let CValue::Obj(body) = e.body() else { return None };
        let Some(CValue::Obj(answer)) = body.get("answer") else { return None };
        Some(answer.iter().map(|(field, v)| (super::about::claim(field), entered(v))).collect::<Vec<_>>())
    });
    let mut all: Vec<_> = given.flatten().collect();
    let more = all.len().saturating_sub(MAX_ANSWERS);
    all.truncate(MAX_ANSWERS);
    let mut lines: Vec<_> = all
        .into_iter()
        .map(|(field, v)| (format!("Entered: {field}"), format!("{v}. Entered by {who}, not measured by the program.")))
        .collect();
    if more > 0 {
        lines.push(("Entered".to_owned(), format!("{more} more values, which the project holds.")));
    }
    lines
}

/// An answer as it was given: a number is the text that was entered.
fn entered(v: &CValue) -> String {
    match v {
        CValue::Str(s) => super::about::claim(s),
        CValue::Bool(b) => (if *b { "yes" } else { "no" }).to_owned(),
        CValue::Obj(o) => match (o.get("value"), o.get("unit")) {
            (Some(CValue::Str(value)), Some(CValue::Str(unit))) => super::about::claim(&format!("{value} {unit}")),
            _ => "an answer that a report cannot show".to_owned(),
        },
        _ => "an answer that a report cannot show".to_owned(),
    }
}

/// The characteristics with a value in another stage and none in `stage`, in the order in which a person
/// counts. A run without any imported value measures something else, so nothing is missing in it.
fn missing(tree: &Tree, view: &dyn StateView, stage: &Uuid) -> Result<Vec<String>, BusError> {
    let names = |stage: &Uuid| -> Result<BTreeSet<String>, BusError> {
        let rows = crate::interop::records::measured(tree, view, stage)?;
        Ok(rows.into_iter().map(|row| row.characteristic).collect())
    };
    let own = names(stage)?;
    let mut all = BTreeSet::new();
    for other in tree.live_stages().iter().filter(|other| *other != stage && !own.is_empty()) {
        all.extend(names(other)?);
    }
    let mut missing: Vec<String> = all.difference(&own).cloned().collect();
    missing.sort_by_cached_key(|name| super::data::natural(name));
    Ok(missing)
}

/// Takes out of `all` what the report shows elsewhere or not at all.
fn shared_out(stage: Uuid, all: Vec<Made>) -> (OfRun, Vec<Made>) {
    let mut of_run = OfRun { stage, relations: BTreeSet::new(), others: BTreeSet::new() };
    let mut features = Vec::new();
    for e in all {
        let relation = e.kind.starts_with("relation.");
        let Ok(id) = Uuid::parse(&e.element) else {
            features.push(e);
            continue;
        };
        if relation && e.current && e.value.is_some() && origin(&e, false).is_none() {
            of_run.relations.insert(id);
            continue;
        }
        if !relation && !e.kind.starts_with("feature.") && e.current && !matches!(e.origin, Origin::Program) {
            of_run.others.insert(id);
        }
        features.push(e);
    }
    (of_run, features)
}

/// The elements that a report lists, in its order.
fn listed(mut all: Vec<Made>) -> Vec<Made> {
    // A set of points has no numbers to show, but one that failed is missing in what follows from it.
    all.retain(|e| ["feature.", "relation."].iter().any(|kind| e.kind.starts_with(kind)) || !e.current);
    let shared = |e: &Made| matches!(e.origin, Origin::Program);
    all.sort_by_cached_key(|e| (e.current, shared(e), super::data::natural(&e.name), e.element.clone()));
    all
}

/// How the remark ends of what is certainly not of this part.
const NOT_MEASURED: &str = "Not measured on this part.";
/// Of an element with just the value of something outside the run, where the run was given values too. They can be those
/// of this part: then nothing here tells whether the element was measured on it.
const OUTSIDE_TOO: &str =
    "Follows from values that are also outside this run: written into the program, or given to the run as an input.";
/// How the remark on what was calculated from a scan begins.
const FROM: &str = "Calculated from a scan of which this holds: ";
/// Of what every run shares.
const OF_PROGRAM: &str = "Part of the program, such as a nominal. Not measured on this part.";
/// Of a reference that every run shares.
const SAME_FOR_ALL: &str =
    "The same for every run of the program. If it is a scan and no nominal, the deviations are those from its part.";
/// Of what the caller chose.
const NAMED: &str = "Named for this run.";
/// Of a scan that is older than the run.
const BEFORE: &str = "In the project before the run. It is of this part only if somebody named it for the run.";

/// The remarks of what a step `made` from the scans with the remarks `of`. A step that makes one scan of each
/// gives them in the order of its scans; else the one that says most against it holds for all.
fn handed_on(of: &[Option<String>], made: &[Uuid]) -> Vec<(Uuid, String)> {
    let worst = of.iter().flatten().max_by_key(|remark| {
        if remark.contains(NOT_MEASURED) || remark.contains(OUTSIDE_TOO) {
            3
        } else if remark.contains(BEFORE) {
            2
        } else {
            u8::from(!remark.contains(NAMED))
        }
    });
    let each = of.len() == made.len();
    let one = |(i, id): (usize, &Uuid)| {
        let remark = if each { of.get(i)?.as_ref() } else { worst };
        Some((*id, calculated(remark?)))
    };
    made.iter().enumerate().filter_map(one).collect()
}

/// The remark of what was calculated from a scan with this one.
fn calculated(remark: &str) -> String {
    if remark.starts_with(FROM) {
        remark.to_owned()
    } else {
        format!("{FROM}{remark}")
    }
}

/// Whether a program was given a value or a file with some: more than the ID of an element.
fn given_values(binding: &Binding) -> bool {
    binding.values().any(|value| !matches!(value, BoundValue::Text(id) if is_identity(id)))
}

/// What the reader has to know of where an element comes from. `given` says whether the run was given values.
fn origin(e: &Made, given: bool) -> Option<&'static str> {
    match e.origin {
        Origin::Program => Some(OF_PROGRAM),
        Origin::Caller => Some(NAMED),
        Origin::Run if e.same_outside && given => Some(OUTSIDE_TOO),
        Origin::Run if e.same_outside => {
            Some("Follows from values written into the program. Not measured on this part.")
        }
        Origin::Run if e.number_given => {
            Some("From values of the program and a number that a step was given. No point of this part is in it.")
        }
        Origin::Run => None,
    }
}

/// The columns of the features.
pub(super) const HEADER: [&str; 5] = ["Name", "Feature", "Size", "Position", "Remark"];

fn row(e: &Made, given: bool) -> Result<[String; 5], BusError> {
    let what = match e.kind.as_str() {
        "relation.length" => "distance".to_owned(),
        kind => kind.split_once('.').map_or(kind, |(_, what)| what).replace('_', " "),
    };
    let mut remarks: Vec<String> = origin(e, given).map(str::to_owned).into_iter().collect();
    let shown = e.value.as_ref().filter(|_| e.current);
    if shown.is_none() {
        remarks.insert(0, "No valid value: a step failed, or something it depends on changed.".to_owned());
    }
    // What project.show_value says of the value, such as that an older version did not look for other cylinders.
    let said = shown.map(|v| fid_construct_cmd::shape::remarks(&e.kind, v)).unwrap_or_default();
    remarks.extend(said.iter().map(|s| sentence(s)));
    let (size, position) = shown.map(numbers).transpose()?.unwrap_or_default();
    Ok([e.name.clone(), what, size, position, remarks.join(" ")])
}

fn sentence(s: &str) -> String {
    let mut all = s.chars();
    let first = all.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", all.as_str())
}

fn degrees(radians: f64) -> Result<String, BusError> {
    let spec = FormatSpec {
        formatter: FormatterId::ANGLE_V1,
        unit: Unit::Deg,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let shown = format(radians, &spec).map_err(|_| bad("an angle cannot be shown"))?;
    Ok(format!("{} deg", shown.value))
}

/// The end of [`asked`].
const NOT_COMPARED: &str = "Not compared.";

/// What a step asked for of a distance or an angle, in the words of the step.
fn asked(target: Option<&CValue>) -> String {
    let Some(CValue::Obj(target)) = target else { return String::new() };
    let one = |key: &str, what: &str| match target.get(key) {
        Some(CValue::Str(s)) => Some(format!("{what} {s}")),
        _ => None,
    };
    let given = [one("nominal", "nominal"), one("lower_deviation", "from"), one("upper_deviation", "to")];
    format!("Asked for: {}. {NOT_COMPARED}", given.into_iter().flatten().collect::<Vec<_>>().join(", "))
}

/// The sizes of a feature and where it is. A direction is no size: it is in the project.
fn numbers(value: &CValue) -> Result<(String, String), BusError> {
    use FittedFeature::{
        Circle2, Circle3, Cone, Cylinder, Ellipse, Line2, Line3, Plane, Point, Rectangle, Slot, Sphere,
    };
    let CValue::Obj(o) = value else { return Err(bad("the value of a feature")) };
    match (o.get("length"), o.get("angle")) {
        (Some(CValue::Num(distance)), _) => return Ok((length(*distance)?, asked(o.get("target")))),
        (_, Some(CValue::Num(angle))) => return Ok((degrees(*angle)?, asked(o.get("target")))),
        _ => {}
    }
    let feature = fid_fit_cmd::shape::feature_of(o.get("feature")).map_err(|e| bad(e.to_string()))?;
    let diameter = |r: &f64| Ok::<_, BusError>(format!("Diameter {}", length(2.0 * r)?));
    let sides = |l: &f64, w: &f64| Ok::<_, BusError>(format!("Length {}, width {}", length(*l)?, length(*w)?));
    let at = |of: &str, p: &[f64]| {
        let shown = p.iter().copied().map(length).collect::<Result<Vec<_>, _>>()?;
        Ok::<_, BusError>(format!("{of} {}", shown.join(", ")))
    };
    Ok(match &feature {
        Point { c } => (String::new(), at("At", c)?),
        Line2 { p, .. } => (String::new(), at("Through, in its plane,", p)?),
        Line3 { p, .. } | Plane { p, .. } => (String::new(), at("Through", p)?),
        Circle2 { c, r } => (diameter(r)?, at("Centre, in its plane,", c)?),
        Circle3 { c, r, .. } | Sphere { c, r } => (diameter(r)?, at("Centre", c)?),
        Ellipse { c, a, b, .. } => (format!("Axes {} and {}", length(2.0 * a)?, length(2.0 * b)?), at("Centre", c)?),
        Cylinder { p, r, .. } => (diameter(r)?, at("Axis through", p)?),
        Cone { apex, half_angle, .. } => (format!("Opening angle {}", degrees(2.0 * half_angle)?), at("Apex", apex)?),
        Slot { c, length, width, .. } | Rectangle { c, length, width, .. } => (sides(length, width)?, at("Centre", c)?),
        _ => return Err(bad("a feature of a kind that a report does not know")),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Several scans that are placed together keep each its own remark; what is made of all of them has the one
    /// that says most.
    #[test]
    fn a_remark_goes_to_what_was_made_from_its_scan() {
        let [a, b] = [1, 2].map(Uuid::from_u128);
        let shared = format!("Part of the program. {NOT_MEASURED}");
        let from = |remark: &str| calculated(remark);
        let own = [None, Some(BEFORE.to_owned())];
        assert_eq!(handed_on(&own, &[a, b]), [(b, from(BEFORE))]);
        let both = [Some(NAMED.to_owned()), Some(shared.clone())];
        assert_eq!(handed_on(&both, &[a, b]), [(a, from(NAMED)), (b, from(&shared))]);
        assert_eq!(handed_on(&both, &[a]), [(a, from(&shared))]);
        assert_eq!(handed_on(&own, &[a]), [(a, from(BEFORE))]);
        assert!(handed_on(&[None, None], &[a]).is_empty() && handed_on(&[], &[a]).is_empty());
    }

    /// Coordinates that a run was given are perhaps in the project already, for example if the recorded part is
    /// measured again. Then nobody can say that they are not of this part.
    #[test]
    fn a_value_that_the_run_was_given_is_not_called_one_of_the_program() {
        let id = "0190d000-0000-7000-8000-000000000001";
        let with = |values: &[BoundValue]| {
            given_values(&values.iter().enumerate().map(|(n, v)| (format!("p{n}"), v.clone())).collect())
        };
        let [element, points] = [id, "0 0 20.012; 1 1 20.012"].map(|s| BoundValue::Text(s.to_owned()));
        assert!(!with(&[]) && !with(std::slice::from_ref(&element)));
        assert!(with(&[element, points]) && with(&[BoundValue::Number(20.0)]));
        let made = |same_outside, origin| Made {
            element: id.to_owned(),
            name: "Top".to_owned(),
            kind: "feature.plane".to_owned(),
            origin,
            same_outside,
            number_given: false,
            current: true,
            value: None,
        };
        let same = made(true, Origin::Run);
        assert!(origin(&same, false).unwrap().ends_with(NOT_MEASURED));
        assert_eq!(origin(&same, true), Some(OUTSIDE_TOO));
        assert!(!OUTSIDE_TOO.contains(NOT_MEASURED));
        for given in [false, true] {
            assert_eq!(origin(&made(false, Origin::Run), given), None);
            assert!(origin(&made(true, Origin::Program), given).unwrap().ends_with(NOT_MEASURED));
        }
        // What was calculated from such a scan says so rather than that another one was named.
        let both = [Some(NAMED.to_owned()), Some(OUTSIDE_TOO.to_owned())];
        let made = Uuid::from_u128(1);
        assert_eq!(handed_on(&both, &[made]), [(made, calculated(OUTSIDE_TOO))]);
    }

    /// The remark says what an older version did not look at, and nothing of a value of this one.
    #[test]
    fn a_value_in_doubt_says_so_in_its_remark() {
        let made = |rules: &str| {
            Made {
            element: "0190d000-0000-7000-8000-000000000001".to_owned(),
            name: "Bore".to_owned(),
            kind: "feature.cylinder".to_owned(),
            origin: Origin::Run,
            same_outside: false,
            number_given: false,
            current: true,
            value: Some(
                fid_canon::parse(
                    format!(
                        r#"{{"algorithm":"fit.cylinder.ls@1.0.0","feature":{{"d":[0,0,1],"kind":"cylinder","p":[0,0,0],"r":0.00866}},"params":{{"constraints":{{}}}},"stats":{{"max":0,"min":0,"n":8}}{rules}}}"#
                    )
                    .as_bytes(),
                )
                .unwrap(),
            ),
        }
        };
        let [.., old] = row(&made(""), false).unwrap();
        assert!(old.starts_with("Made with an older method, not checked: ") && old.ends_with("is known."), "{old}");
        assert_eq!(row(&made(r#","rules":{"version":2}"#), false).unwrap()[4], "");
    }

    /// An element without a valid value comes before all others, has no number, not even an old one, and the
    /// first lines count it. No command of this version leaves one, so no run can show it.
    #[test]
    fn a_failed_element_comes_first_and_has_no_number() {
        let id = "0190d000-0000-7000-8000-000000000001";
        let digest = format!("sha256:{}", "a".repeat(64));
        let record = format!(
            r#"{{"binding":{{}},"branch":"run/{id}","inputs":{{}},"lifecycle_state":"released","outcome":"pending","override_deprecated":false,"principal":{{"id":"p","kind":"script"}},"program_digest":"{digest}","program_id":"{id}","program_version":1,"run_id":"{id}","trial":false,"variant":null}}"#
        );
        let sphere = fid_canon::parse(br#"{"feature":{"c":[0,0,0],"kind":"sphere","r":0.005}}"#).unwrap();
        let made = |name: &str, kind: &str, current: bool| Made {
            element: name.to_owned(),
            name: name.to_owned(),
            kind: kind.to_owned(),
            origin: Origin::Run,
            same_outside: false,
            number_given: false,
            current,
            value: Some(sphere.clone()),
        };
        let all = vec![
            made("a", "feature.sphere", true),
            made("points", "element.point_set", true),
            made("z", "feature.sphere", false),
            made("lost points", "element.point_set", false),
        ];
        let record = fid_run::RunRecord::from_value(&fid_canon::parse(record.as_bytes()).unwrap()).unwrap();
        let run = OwnRun { stage: Uuid::from_u128(1), record, before: 0 };
        let part = RunPart {
            run,
            features: listed(all),
            remarks: BTreeMap::new(),
            of_run: shared_out(Uuid::from_u128(1), vec![]).0,
            missing: vec![],
            given: false,
            not_values: vec![],
            results: Default::default(),
            other_part: None,
            answers: vec![],
        };
        let rows: Vec<_> = part.features.iter().map(|e| part.row(e).unwrap()).collect();
        let lost = "No valid value: a step failed, or something it depends on changed.";
        assert_eq!(rows[0], ["lost points", "point set", "", "", lost]);
        assert_eq!(rows[1], ["z", "sphere", "", "", lost]);
        assert_eq!((rows[2][0].as_str(), rows[2][2].as_str(), rows[2][4].as_str()), ("a", "Diameter 10.0000 mm", ""));
        assert_eq!(rows.len(), 3);
        assert_eq!(part.first(), ["2 elements have no valid value: see \"Features, distances and angles\"."]);
    }
}
