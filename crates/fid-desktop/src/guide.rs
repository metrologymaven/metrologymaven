//! What the command palette puts first and what it leaves out (REQ-VIZ.SHELL.PALETTE.SEARCH-007): of
//! some hundred commands a person who opens it wants the next step of an inspection. And what a form
//! offers for a parameter that takes an element (REQ-VIZ.SHELL.PALETTE.FORMS-007).
use fid_canon::CValue;
use fid_shell::{FormChoice, FormFieldSpec, FormHelp, PaletteGuide};
use fid_types::CommandId;
use std::collections::BTreeMap;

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
    "view.pick_point",
    "view.reject_proposal",
    "view.resolve_lasso",
    "view.show_proposal",
];

const IMPORT: &[&str] = &["import.mesh_3mf", "import.mesh_stl", "import.cad_step", "import.results_csv"];
const ALIGN: &[&str] = &["align.run_prealign", "align.run_bestfit", "align.run_pick_pairs"];
const COMPARE: &[&str] = &["compare.surface_actual", "compare.surface_cad"];
const COLOURS: &[&str] = &["view.set_colormap", "view.save_view"];
const REPORT: &[&str] = &["report.create_report", "report.export_pdf", "report.export_csv"];

/// The steps that fit what the project holds, the next one first, by the types of its elements.
fn steps(kinds: &[&str]) -> &'static [&'static [&'static str]] {
    let has = |kind: &str| kinds.contains(&kind);
    let shape = |k: &&&str| matches!(**k, "scan.mesh" | "geo.mesh" | "scan.cloud" | "element.point_set" | "scan.cad");
    let surfaces = kinds.iter().filter(shape).count();
    if has("scan.field") {
        &[COLOURS, REPORT, COMPARE, ALIGN, IMPORT]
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Offered {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub selected: bool,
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
        ("align", "parent") | ("compare", "alignment") => kind == "scan.alignment",
        _ => false,
    }
}

/// Parameters that name one of the elements.
const ELEMENTS: &[&str] =
    &["mesh", "cloud", "field", "measured", "actual", "reference", "nominal", "alignment", "parent"];

/// What the form of a command offers, and the entries that are filled in beside those of `args`: the
/// selected element where it fits one place only, and what is the only one that fits. Which of two
/// surfaces is the scan and which its nominal shape is never guessed.
pub(crate) fn help(
    command: &CommandId,
    fields: &[FormFieldSpec],
    elements: &[Offered],
    args: &BTreeMap<String, CValue>,
) -> (FormHelp, BTreeMap<String, String>) {
    let (mut help, mut filled) = (FormHelp::default(), BTreeMap::new());
    help.given.insert("viewport".into());
    for field in fields {
        if let Some(value) = fid_compose::default_number(command.name(), &field.name) {
            help.defaults.insert(field.name.clone(), value.to_string());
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
        if *name == "alignment" {
            choices.insert(0, FormChoice { value: "none".into(), label: "None: as it was measured".into() });
        }
        help.choices.insert(field.name.clone(), choices);
        if field.required && !args.contains_key(*name) {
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
    if command.name() == "align.run_bestfit" {
        let ways = [("point_to_plane", "Distance to the surface"), ("point_to_point", "Distance to the nearest point")];
        let ways = ways.map(|(value, label)| FormChoice { value: value.into(), label: label.into() });
        help.choices.insert("metric".into(), ways.into());
        filled.insert("metric".into(), "point_to_plane".into());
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
            (&["scan.mesh", "scan.mesh"], "align.run_prealign"),
            (&["scan.mesh", "scan.mesh", "scan.alignment"], "compare.surface_actual"),
            (&["scan.mesh", "scan.mesh", "scan.alignment", "scan.field"], "view.set_colormap"),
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
            let (help, mut filled) = help(&command, spec.top_level_fields(), &elements, &args);
            filled.remove("metric");
            let expected: BTreeMap<_, _> = expected.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            assert_eq!(filled, expected, "{name} {elements:?}");
            assert_eq!(help.choices.contains_key("metric"), name == "align.run_bestfit");
        }
    }
}
