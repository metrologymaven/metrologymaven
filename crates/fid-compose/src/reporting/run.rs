//! A report that a step of a program run writes (decision D-121): it shows the part of the run and
//! nothing of the recorded part.

use super::bad;
use super::scans::{length, Facts};
use crate::run_stage::OwnRun;
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_fit::contract::FittedFeature;
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_project::{Tree, Uuid};
use fid_run::play::results::{Made, Origin};
use std::collections::BTreeSet;

/// Most features that a report lists; it says how many there are.
pub(super) const MAX_FEATURES: usize = 500;

/// The run of a report, with what the program made in it so far.
pub(super) struct RunPart {
    pub run: OwnRun,
    /// The features and the elements without a value, in the order in which a person counts.
    pub features: Vec<Made>,
}

impl RunPart {
    pub(super) fn read(run: OwnRun, tree: &Tree, view: &dyn StateView) -> Result<RunPart, BusError> {
        let mut features = crate::run_results::elements(tree, view, &run.stage, &run.record)?;
        // A set of points has no numbers to show, but one that failed is missing in what follows from it.
        features.retain(|e| e.kind.starts_with("feature.") || !e.current);
        let shared = |e: &Made| matches!(e.origin, Origin::Program);
        features.sort_by_cached_key(|e| (shared(e), super::data::natural(&e.name), e.element.clone()));
        Ok(RunPart { run, features })
    }

    /// The scan results that steps of the run made, by the outputs that their events name.
    pub(super) fn compared(&self, view: &dyn StateView) -> BTreeSet<Uuid> {
        let own = view.project_events().get(self.run.before..).unwrap_or_default();
        own.iter().flat_map(|(_, event)| crate::scan::outputs(event.body())).collect()
    }

    /// What a person should know first of the run, before any number.
    pub(super) fn first(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.run.record.trial() {
            lines.push(
                "This is a trial: the program of the run was not released, so nobody answers for its steps.".to_owned(),
            );
        }
        let missing = self.features.iter().filter(|e| !e.current).count();
        if missing > 0 {
            let what = if missing == 1 { "element has" } else { "elements have" };
            lines.push(format!("{missing} {what} no valid value: see \"Features\"."));
        }
        lines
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
        .map(|(what, is)| (what.to_owned(), is))
        .into()
    }
}

/// The columns of the features.
pub(super) const HEADER: [&str; 5] = ["Name", "Feature", "Size", "Position", "Remark"];

/// One feature in the words of [`HEADER`].
pub(super) fn row(e: &Made) -> Result<[String; 5], BusError> {
    let what = e.kind.trim_start_matches("feature.").trim_start_matches("element.").replace('_', " ");
    let mut remarks = Vec::new();
    match e.origin {
        Origin::Program => remarks.push("Part of the program, such as a nominal. Not measured on this part."),
        Origin::Caller => remarks.push("Named for this run."),
        Origin::Run if e.same_outside => {
            remarks.push("Follows from values written into the program. Not measured on this part.");
        }
        Origin::Run => {}
    }
    let shown = e.value.as_ref().filter(|_| e.current);
    if shown.is_none() {
        remarks.insert(0, "No valid value: a step failed, or something it depends on changed.");
    }
    let (size, position) = shown.map(numbers).transpose()?.unwrap_or_default();
    Ok([e.name.clone(), what, size, position, remarks.join(" ")])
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

/// The sizes of a feature and where it is. A direction is no size: it is in the project.
fn numbers(value: &CValue) -> Result<(String, String), BusError> {
    use FittedFeature::{
        Circle2, Circle3, Cone, Cylinder, Ellipse, Line2, Line3, Plane, Point, Rectangle, Slot, Sphere,
    };
    let CValue::Obj(o) = value else { return Err(bad("the value of a feature")) };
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
