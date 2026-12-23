//! What the command palette puts first and what it leaves out (REQ-VIZ.SHELL.PALETTE.SEARCH-007): of
//! some hundred commands a person who opens it wants the next step of an inspection. And what a form
//! offers for a parameter that takes an element (REQ-VIZ.SHELL.PALETTE.FORMS-007).
use fid_canon::CValue;
use fid_shell::{DisplayUnitPrefs, FormChoice, FormFieldSpec, FormHelp, PaletteGuide};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};

/// Whole areas for whoever develops or operates the program.
const AREAS: &[&str] =
    &["accept", "agent", "correlate", "expr", "migrate", "program", "rdl", "registry", "script", "validate"];
/// Commands that ask what the window shows anyway, or that take numbers from another program.
const NAMES: &[&str] = &[
    "geo.build_index",
    "geo.build_lod",
    "geo.convert_chunks",
    "geo.convert_units",
    "geo.evaluate_curve",
    "geo.evaluate_surface",
    "geo.invert_point",
    "geo.project_points",
    "geo.query_box",
    "geo.query_knn",
    "geo.query_radius",
    "geo.resolve_selection",
    "geo.resolve_transform",
    "geo.verify_chunks",
    "import.score_fidelity",
    "project.describe_element",
    "project.show_value",
    "view.highlight",
    "view.list_proposals",
    "view.get_readout",
    "view.pick_point",
    "view.reject_proposal",
    "view.resolve_lasso",
    "view.show_proposal",
];

/// Commands that the window does not offer at all, also not by their name, because their results are known to be
/// wrong: the alignment on three planes puts the zero in another place. They go from here with the correction.
pub(crate) const WITHHELD: &[&str] = &["align.run_321", "align.run_321_iterative"];

const IMPORT: &[&str] = &["import.mesh_3mf", "import.mesh_stl", "import.cad_step", "import.results_csv"];
const ALIGN: &[&str] = &["align.run_bestfit", "align.run_prealign", "align.run_pick_pairs"];
const COMPARE: &[&str] = &["compare.surface_cad", "compare.surface_actual"];
const COLOURS: &[&str] = &["view.set_colormap", "view.save_view"];
const REPORT: &[&str] = &["report.create_report", "report.export_pdf", "report.export_csv"];

/// The steps that fit what the project holds, the next one first, by the types of its elements.
fn steps(kinds: &[&str]) -> &'static [&'static [&'static str]] {
    let has = |kind: &str| kinds.contains(&kind);
    let shape = |k: &&&str| matches!(**k, "scan.mesh" | "geo.mesh" | "scan.cloud" | "element.point_set" | "scan.cad");
    let surfaces = kinds.iter().filter(shape).count();
    if has("scan.field") {
        &[REPORT, COLOURS, COMPARE, ALIGN, IMPORT]
    } else if surfaces < 2 {
        &[IMPORT]
    } else if has("scan.alignment") {
        &[COMPARE, ALIGN, IMPORT]
    } else {
        &[ALIGN, COMPARE, IMPORT]
    }
}

pub(crate) fn guide<'a>(known: impl Iterator<Item = &'a CommandId> + Clone, kinds: &[&str]) -> PaletteGuide {
    let first = steps(kinds).iter().flat_map(|step| step.iter());
    let first = first.filter_map(|name| known.clone().find(|c| c.name() == *name).cloned()).collect();
    let area = |c: &CommandId| c.name().split('.').next().is_some_and(|area| AREAS.contains(&area));
    let by_name = known.filter(|c| area(c) || NAMES.contains(&c.name())).cloned().collect();
    PaletteGuide { first, by_name }
}

/// An element that a form can offer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Offered {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub selected: bool,
    /// How far across it is in metres, where the view has it. Turning it hardly changes that.
    pub across_m: Option<f64>,
    /// How many triangles or points it has.
    pub samples: Option<usize>,
}

/// An alignment that a comparison can use: what was moved, and onto what.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fitted {
    pub id: String,
    pub measured: Option<String>,
    pub reference: Option<String>,
    /// What was moved, and all that was made from the same scan.
    pub kin: BTreeSet<String>,
    /// Those of them that the picture has where this alignment puts them.
    pub shows: BTreeSet<String>,
    /// It was made only to begin from.
    pub coarse: bool,
    /// The usual distance in metres that it left, where the two do not lie well on each other by it.
    pub poor: Option<f64>,
}

/// Whether a parameter of a command takes an element of this type. The registry has no type for it.
fn takes(command: &str, parameter: &str, kind: &str) -> bool {
    let area = command.split('.').next().unwrap_or_default();
    let surface = matches!(kind, "scan.mesh" | "geo.mesh");
    let points = matches!(kind, "scan.cloud" | "element.point_set");
    let cad = kind == "scan.cad";
    match (area, parameter) {
        ("mesh", "mesh") => surface,
        ("mesh" | "cloud", "cloud") => points,
        ("align", "measured") | ("compare", "actual") => surface || points,
        ("align", "reference") => surface || (cad && command == "align.run_bestfit"),
        // A scan is compared with another scan here, and with a nominal shape in the other two.
        ("compare", "reference") => surface || points,
        ("compare", "nominal") => surface || cad,
        ("compare" | "view", "field") => kind == "scan.field",
        ("align", "parent" | "alignment") | ("compare", "alignment") => kind == "scan.alignment",
        _ => false,
    }
}

/// A length in metres as text in a unit of the form.
pub(crate) fn length(m: f64, unit: Option<&str>) -> Option<String> {
    let factor = match unit {
        Some("mm") => 1000.,
        Some("in") => 1. / 0.0254,
        Some("um" | "µm") => 1e6,
        Some("m") | None => 1.,
        Some(_) => return None,
    };
    let text = format!("{:.9}", m * factor);
    Some(text.trim_end_matches('0').trim_end_matches('.').to_string())
}

/// The numbers that a comparison begins with, in the units of the form. They are seen and can be changed.
pub(crate) fn entries(command: &CommandId, units: &DisplayUnitPrefs) -> Vec<(&'static str, &'static str)> {
    if !matches!(command.name(), "compare.surface_cad" | "compare.surface_actual") {
        return Vec::new();
    }
    let distance = match units.get("length") {
        Some("mm") => Some("2"),
        Some("in") => Some("0.08"),
        Some("m") | None => Some("0.002"),
        Some(_) => None,
    };
    let angle = match units.get("angle") {
        Some("deg") => Some("45"),
        Some("rad") | None => Some("0.785"),
        Some(_) => None,
    };
    [("max_distance", distance), ("max_angle", angle)].into_iter().filter_map(|(n, v)| Some((n, v?))).collect()
}

/// What the form says below the choice of a fit.
pub(crate) const FIT_HINT: &str = "Where the scan is put before the distances are taken";
/// The same for the place that a fit begins from.
pub(crate) const START_HINT: &str = "The fit begins where the scan is shown now";
pub(crate) const START_IN_FILE: &str =
    "The fit begins where the file has the scan. Move it roughly first if that is far off";
pub(crate) const START_ELSEWHERE: &str =
    "The fit begins where this alignment puts the scan. The picture shows it somewhere else now";
pub(crate) const START_OTHER: &str = "This alignment was made for another scan, so the fit cannot begin there";
pub(crate) const START_NAMELESS: &str = "This alignment does not name its parts. Check that it was made for this scan";

/// What the form asks where nothing says which part is the scan.
pub(crate) const WHICH_SCAN: &str = "Which of these is the scan?";
pub(crate) const WHICH_OF_TWO: &str = "Which of these is the scan? The other one is its target";
pub(crate) const WHICH_TARGET: &str = "Which of these is its target: the shape that it should have?";

/// Why a scan and a target of these sizes in metres may not belong together: a scan with a little of what stood
/// round it is somewhat larger than its part, and one of a detail is smaller.
pub(crate) fn sizes_differ(scan: f64, target: f64, unit: Option<&str>) -> Option<String> {
    let (scan_is, target_is) = (length_said(scan, unit)?, length_said(target, unit)?);
    let share = scan / target;
    if (0.05..=1.25).contains(&share) {
        return None;
    }
    Some(format!(
        "But the scan is {scan_is} across and its target {target_is}. Check that they are the same part, and the unit \
         of their files"
    ))
}
/// What to look at when the scan is much coarser than its target. A target from CAD mostly has few triangles and a scan
/// many; the other way round can be right, so it is a question.
pub(crate) fn seems_exchanged(scan: usize, target: usize) -> Option<String> {
    (scan > 0 && scan.saturating_mul(10) <= target).then(|| {
        format!("But the scan is much coarser than its target ({scan} against {target} parts). Are the two the right way round?")
    })
}
/// A length in three digits with its unit.
pub(crate) fn length_said(m: f64, unit: Option<&str>) -> Option<String> {
    let unit = unit.unwrap_or("m");
    let value: f64 = length(m, Some(unit))?.parse().ok().filter(|v: &f64| *v > 0.)?;
    let digits = (2 - value.log10().floor() as i32).clamp(0, 6) as usize;
    Some(format!("{value:.digits$} {unit}"))
}

/// The alignment that a form uses for a scan and its target: the newest one of the two.
pub(crate) fn fit_of<'a>(fits: &'a [Fitted], scan: &str, target: &str) -> Option<&'a Fitted> {
    fits.iter().rev().find(|f| f.kin.contains(scan) && f.reference.as_deref() == Some(target))
}

/// The one part that others were fitted to and that was never fitted itself.
fn only_target(fits: &[Fitted]) -> Option<&str> {
    let once = |of: fn(&Fitted) -> &Option<String>| -> BTreeSet<&str> {
        fits.iter().filter_map(|f| of(f).as_deref()).collect()
    };
    let (targets, scans) = (once(|f| &f.reference), once(|f| &f.measured));
    let mut known = targets.difference(&scans);
    known.next().filter(|_| known.next().is_none()).copied()
}

/// Parameters that name one of the elements.
const ELEMENTS: &[&str] =
    &["mesh", "cloud", "field", "measured", "actual", "reference", "nominal", "alignment", "parent"];

/// What the export of a report offers: the reports of the project, the newest last, and the folders that were
/// approved for writing.
#[derive(Debug, Clone, Default)]
pub(crate) struct Output {
    pub reports: Vec<(String, String)>,
    pub folders: Vec<String>,
    /// The names of the files that were written since the window was opened.
    pub written: BTreeSet<String>,
}

/// A name for a file with this title: letters, digits, `_`, `-` and dots.
fn file_name(title: &str, ending: &str) -> String {
    let mut out = String::new();
    for c in title.chars().take(80) {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') { c } else { '-' };
        // It begins with no dot, and has no row of dashes.
        if !(c == '-' && (out.is_empty() || out.ends_with('-')) || c == '.' && out.is_empty()) {
            out.push(c);
        }
    }
    let kept = out.trim_end_matches(['-', '.']);
    format!("{}.{ending}", if kept.is_empty() { "report" } else { kept })
}

/// The choices for the export of a report, whose parameters are an ID, the handle of a folder and a file name.
pub(crate) fn output(
    command: &CommandId,
    fields: &[FormFieldSpec],
    out: &Output,
    args: &BTreeMap<String, CValue>,
    (help, filled): (&mut FormHelp, &mut BTreeMap<String, String>),
) {
    let has = |name: &str| fields.iter().any(|f| f.name == name);
    let is_report = command.name().starts_with("report.") && has("resolved");
    if !has("root") || !(is_report || command.name().starts_with("export.")) {
        return;
    }
    let folders = out.folders.iter().map(|name| (format!("root:{name}"), name.clone()));
    let choice = |(value, label): (String, String)| FormChoice { value, label };
    if let Some(first) = out.folders.first() {
        help.choices.insert("root".into(), folders.map(choice).collect());
        filled.insert("root".into(), format!("root:{first}"));
        help.hints.insert("root".into(), "The approved folder that the file is written to".into());
    } else {
        help.hints.insert("root".into(), "No folder is approved for writing files yet".into());
    }
    let Some(last) = out.reports.last().filter(|_| is_report) else { return };
    let chosen = match args.get("resolved") {
        Some(CValue::Str(id)) => out.reports.iter().find(|(of, _)| of == id).unwrap_or(last),
        _ => last,
    };
    help.choices.insert("resolved".into(), out.reports.iter().rev().cloned().map(choice).collect());
    help.hints.insert("resolved".into(), "It lists every comparison with its fit and its numbers".into());
    filled.insert("resolved".into(), chosen.0.clone());
    let ending = match command.name() {
        "report.export_pdf" => Some("pdf"),
        "report.export_html" => Some("html"),
        _ => None,
    };
    if let Some(ending) = ending.filter(|_| has("name")) {
        let first = file_name(&chosen.1, ending);
        let stem = first.strip_suffix(&format!(".{ending}")).unwrap_or(&first);
        let next = (2..1000).map(|n| format!("{stem}-{n}.{ending}"));
        let free = std::iter::once(first.clone()).chain(next).find(|name| !out.written.contains(name));
        filled.insert("name".into(), free.unwrap_or(first));
        help.hints.insert("name".into(), "Letters, digits, dots, - and _".into());
        help.order = ["resolved", "root", "name"].map(String::from).into();
    }
}

/// What the form of a command offers, and the entries that are filled in beside those of `args`: the
/// selected element where it fits one place only, and what is the only one that fits. Which of two
/// surfaces is the scan and which its nominal shape is never guessed.
pub(crate) fn help(
    command: &CommandId,
    fields: &[FormFieldSpec],
    elements: &[Offered],
    fits_made: &[Fitted],
    args: &BTreeMap<String, CValue>,
) -> (FormHelp, BTreeMap<String, String>) {
    let (mut help, mut filled) = (FormHelp::default(), BTreeMap::new());
    help.given.insert("viewport".into());
    if command.name() == "report.create_report" {
        // It is always the open one.
        help.given.insert("project".into());
    }
    for field in fields {
        if let Some(value) = fid_compose::default_number(command.name(), &field.name) {
            help.defaults.insert(field.name.clone(), value.to_string());
        }
    }
    // Who has fitted a scan to its target has said which of the two is which.
    let (target, compares) = match command.name() {
        "compare.surface_cad" => ("nominal", true),
        "compare.surface_actual" => ("reference", true),
        _ => ("", false),
    };
    let given_as = |name: &str| match args.get(name) {
        Some(CValue::Str(id)) => Some(id.as_str()),
        _ => None,
    };
    let only_selected = || {
        let mut chosen = elements
            .iter()
            .filter(|e| e.selected && ["actual", "measured"].iter().any(|n| takes(command.name(), n, &e.kind)));
        chosen.next().filter(|_| chosen.next().is_none()).map(|e| e.id.as_str())
    };
    if compares && !args.contains_key("alignment") {
        let fits = || fits_made.iter().rev().filter(|f| f.measured.is_some() && f.reference.is_some());
        let agrees = |f: &&Fitted| {
            given_as("actual").is_none_or(|id| f.kin.contains(id))
                && given_as(target).is_none_or(|id| f.reference.as_deref() == Some(id))
        };
        // The selected part is the scan that is meant, or its target; another scan is never put in its place.
        let selected = only_selected();
        let of_selected = |id: &str| {
            let moved = fits().filter(agrees).find(|f| f.kin.contains(id));
            moved.or_else(|| fits().filter(agrees).find(|f| f.reference.as_deref() == Some(id)))
        };
        let fit = match selected {
            Some(id) => of_selected(id),
            None => fits().find(agrees),
        };
        // A fit from points names no parts. As the last one made it is meant, and the form asks for the parts.
        let nameless = fits_made.last().filter(|f| f.measured.is_none() || f.reference.is_none());
        let nameless = nameless.filter(|_| given_as("actual").is_none() && given_as(target).is_none());
        if let Some(f) = nameless {
            filled.insert("alignment".into(), f.id.clone());
        } else if let Some(f) = fit {
            let scan = given_as("actual").or(selected).filter(|id| f.kin.contains(*id)).map(str::to_string);
            filled.extend(
                [
                    ("actual".to_string(), scan.or_else(|| f.measured.clone())),
                    (target.to_string(), f.reference.clone()),
                ]
                .into_iter()
                .filter_map(|(name, id)| Some((name, id?))),
            );
            filled.insert("alignment".into(), f.id.clone());
        } else {
            filled.insert("alignment".into(), "none".into());
        }
    }
    let mut open: Vec<(&str, Vec<&Offered>)> = Vec::new();
    for name in ELEMENTS {
        let known = |kind: &str| takes(command.name(), name, kind);
        let any = ["scan.mesh", "scan.cloud", "scan.field", "scan.alignment"].into_iter().any(known);
        let Some(field) = fields.iter().find(|f| f.name == *name && any) else { continue };
        let fits: Vec<&Offered> = elements.iter().filter(|e| known(&e.kind)).collect();
        let mut choices: Vec<FormChoice> =
            fits.iter().map(|e| FormChoice { value: e.id.clone(), label: e.label.clone() }).collect();
        if *name == "alignment" && compares {
            choices.insert(0, FormChoice { value: "none".into(), label: "None: the parts stay where they are".into() });
        }
        help.choices.insert(field.name.clone(), choices);
        if field.required && !args.contains_key(*name) && !filled.contains_key(*name) {
            open.push((name, fits));
        }
    }
    // What stands somewhere already is not offered a second place.
    let given = |id: &str| args.values().any(|v| matches!(v, CValue::Str(s) if s == id));
    open.iter_mut().for_each(|(_, fits)| fits.retain(|e| !given(&e.id)));
    let mut selected = elements.iter().filter(|e| e.selected && !given(&e.id));
    let selected = selected.next().filter(|_| selected.next().is_none());
    let mut places = open.iter().filter(|(_, fits)| selected.is_some_and(|s| fits.iter().any(|e| e.id == s.id)));
    if let (Some(e), Some((name, _)), None) = (selected, places.next(), places.next()) {
        filled.insert(name.to_string(), e.id.clone());
    }
    loop {
        let left = |fits: &[&Offered]| -> Vec<String> {
            fits.iter().filter(|e| !filled.values().any(|v| *v == e.id)).map(|e| e.id.clone()).collect()
        };
        let mut places = open.iter().filter(|(name, _)| !filled.contains_key(*name));
        // Where it would leave nothing for another place, it may belong there.
        let others = places.clone();
        let only = places.find_map(|(name, fits)| Some((*name, <[String; 1]>::try_from(left(fits)).ok()?)));
        let only = only.filter(|(name, [id])| {
            others.clone().filter(|(other, _)| other != name).all(|(_, fits)| left(fits).iter().any(|e| e != id))
        });
        let Some((name, [id])) = only else { break };
        filled.insert(name.to_string(), id);
    }
    if compares {
        // In the order of the command, whose choice is a place in this list.
        let ways = [("normal", "Straight out from the surface"), ("shortest", "To the nearest place of the target")];
        let ways = ways.map(|(value, label)| FormChoice { value: value.into(), label: label.into() });
        help.choices.insert("method".into(), ways.into());
        filled.insert("method".into(), "shortest".into());
        help.given.extend(["method".to_string(), "max_angle".to_string()]);
        help.order = ["actual", target, "alignment", "max_distance"].map(String::from).into();
        help.hints.insert("alignment".into(), FIT_HINT.into());
        help.hints.insert("max_distance".into(), "A point that is further away from its target is not judged".into());
    }
    if command.name() == "align.run_prealign" && !args.contains_key("measured") && !args.contains_key("reference") {
        // The selected scan, where the project has one target only.
        if let Some((scan, target)) =
            only_selected().zip(only_target(fits_made)).filter(|(scan, target)| scan != target)
        {
            filled.insert("measured".into(), scan.to_string());
            filled.insert("reference".into(), target.to_string());
        }
    }
    if command.name() == "align.run_bestfit" {
        let ways = [("point_to_plane", "Distance to the surface"), ("point_to_point", "Distance to the nearest point")];
        let ways = ways.map(|(value, label)| FormChoice { value: value.into(), label: label.into() });
        help.choices.insert("metric".into(), ways.into());
        filled.insert("metric".into(), "point_to_plane".into());
        help.given.insert("metric".into());
        help.order = ["measured", "reference", "parent"].map(String::from).into();
        // A part that others were fitted to is the target, and a selected one that never was is the scan.
        // Who has just moved a scan roughly goes on with that one.
        let begun = fits_made.last().filter(|f| f.coarse && only_selected().is_none_or(|id| f.kin.contains(id)));
        let is_free = !args.contains_key("measured") && !args.contains_key("reference");
        if let Some((scan, target)) =
            begun.filter(|_| is_free).and_then(|f| f.measured.clone().zip(f.reference.clone()))
        {
            filled.insert("measured".into(), scan);
            filled.insert("reference".into(), target);
        } else if let (Some(target), false) = (only_target(fits_made), args.contains_key("reference")) {
            let selected = only_selected().filter(|id| *id != target);
            if let Some(scan) = selected.filter(|_| !args.contains_key("measured")) {
                filled.insert("measured".into(), scan.to_string());
                filled.insert("reference".into(), target.to_string());
            }
        }
        let entry = |name: &str| given_as(name).map(str::to_string).or_else(|| filled.get(name).cloned());
        let start = entry("measured").zip(entry("reference")).and_then(|(s, t)| fit_of(fits_made, &s, &t).cloned());
        if let Some(start) = start.filter(|_| !args.contains_key("parent")) {
            filled.insert("parent".into(), start.id);
        }
    }
    (help, filled)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_next_step_comes_first() {
        let known: Vec<CommandId> = [IMPORT, ALIGN, COMPARE, COLOURS, REPORT, &["registry.list_commands"]]
            .concat()
            .iter()
            .filter_map(|name| CommandId::parse(&format!("{name}@1")).ok())
            .collect();
        let next = |kinds: &[&str]| guide(known.iter(), kinds).first.first().map(|c| c.name().to_string());
        for (kinds, name) in [
            (&[][..], "import.mesh_3mf"),
            (&["scan.mesh"], "import.mesh_3mf"),
            (&["scan.mesh", "group"], "import.mesh_3mf"),
            (&["scan.mesh", "scan.mesh"], "align.run_bestfit"),
            (&["scan.mesh", "scan.mesh", "scan.alignment"], "compare.surface_cad"),
            (&["scan.mesh", "scan.mesh", "scan.alignment", "scan.field"], "report.create_report"),
        ] {
            assert_eq!(next(kinds).as_deref(), Some(name), "{kinds:?}");
        }
        assert_eq!(guide(known.iter(), &[]).by_name.len(), 1);
    }

    /// What is filled in is certain, and what is offered can run.
    #[test]
    fn nothing_is_guessed_that_may_be_the_wrong_way_round() {
        let element = |id: &str, kind: &str, selected| Offered {
            id: id.into(),
            label: id.to_uppercase(),
            kind: kind.into(),
            selected,
            across_m: None,
            samples: None,
        };
        let (scan, part) = (element("s", "geo.mesh", false), element("n", "geo.mesh", true));
        let (cloud, cad) = (element("c", "scan.cloud", false), element("b", "scan.cad", false));
        type Entries<'a> = &'a [(&'a str, &'a str)];
        let cases: [(&str, &[&Offered], Entries, Entries); 9] = [
            // Of two surfaces nobody knows which is the nominal one, the selected neither.
            ("compare.surface_cad", &[&scan, &part], &[], &[]),
            ("compare.surface_cad", &[&cloud, &part], &[], &[("actual", "c"), ("nominal", "n")]),
            ("compare.surface_cad", &[&cloud, &cad], &[], &[("actual", "c"), ("nominal", "b")]),
            // With one named, the other is known; with one element, nothing.
            ("compare.surface_cad", &[&scan, &part], &[("nominal", "n")], &[("actual", "s")]),
            ("compare.surface_cad", &[&part], &[], &[]),
            // This one refuses a CAD part.
            ("align.run_prealign", &[&cloud, &cad], &[], &[]),
            ("align.run_bestfit", &[&cloud, &cad], &[], &[("measured", "c"), ("reference", "b")]),
            ("mesh.smooth", &[&scan, &part], &[], &[("mesh", "n")]),
            ("mesh.smooth", &[&scan], &[], &[("mesh", "s")]),
        ];
        for (name, elements, args, expected) in cases {
            let command = CommandId::parse(&format!("{name}@1")).unwrap();
            let names: &[&str] = match name {
                "mesh.smooth" => &["mesh"],
                "compare.surface_cad" => &["actual", "nominal"],
                _ => &["measured", "reference"],
            };
            let member =
                |n: &&str| (n.to_string(), CValue::Obj([("type".to_string(), CValue::Str("string".into()))].into()));
            let required = names.iter().map(|n| CValue::Str(n.to_string())).collect();
            let schema = CValue::Obj(BTreeMap::from([
                ("type".to_string(), CValue::Str("object".into())),
                ("properties".to_string(), CValue::Obj(names.iter().map(member).collect())),
                ("required".to_string(), CValue::Arr(required)),
            ]));
            let units = fid_shell::QuantityCatalog::geo_frame();
            let spec = fid_shell::FormSpec::from_schema(command.clone(), &schema, &units).unwrap();
            let elements: Vec<Offered> = elements.iter().map(|e| (*e).clone()).collect();
            let args = args.iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
            let (help, mut filled) = help(&command, spec.top_level_fields(), &elements, &[], &args);
            for how in ["metric", "method", "alignment"] {
                filled.remove(how);
            }
            let expected: BTreeMap<_, _> = expected.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            assert_eq!(filled, expected, "{name} {elements:?}");
            assert_eq!(help.choices.contains_key("metric"), name == "align.run_bestfit");
        }
    }
}
