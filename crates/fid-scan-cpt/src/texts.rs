//! What the four commands and their parameters mean, for the help of the program and for agents.
use super::*;

/// The help of each command.
const HELP: &[(&str, &str)] = &[
    (
        "compare.point_create",
        "Makes a comparison point: a place on the nominal, given with --position and --direction or with --face \
         and --uv of a CAD body, and the limits --lower and --upper of the deviation there. For example \
         --search-radius 1mm --lower -0.1mm --upper 0.1mm. The ID under outputs is the point; compare \
         point-evaluate reads it on a scan.",
    ),
    (
        "compare.point_evaluate",
        "Reads comparison points on a scan (--actual) and compares each value with its limits. statement says how \
         many points of the face were measured around the place, how many of them are outside the limits, what \
         nobody can attribute. It says nothing about what lies between the points. \
         speaks_against lists why not to rely \
         on a value. None of this decides whether the part conforms. Without --alignment the active alignment is \
         used. Points on a thickness or an edge take no --actual.",
    ),
    (
        "compare.edge_create_points",
        "Makes comparison points at --stations of a result of compare edge-trim (--edge-comparison): trim is where \
         the edge ends, normal how far it is above or below the face.",
    ),
    (
        "compare.thickness_create_points",
        "Makes comparison points on a result of compare thickness-wall or thickness-material (--field), at \
         places --at or at the numbers --indices of its points.",
    ),
];

/// One call of each command that shows how its values are written.
const EXAMPLES: &[(&str, &str)] = &[
    (
        "compare.point_create",
        r#"{"direction":[0,0,1],"lower":{"unit":"mm","value":"-0.1"},"nominal":"CAD_ID","position":[{"unit":"mm","value":"15"},{"unit":"mm","value":"15"},{"unit":"mm","value":"20"}],"search_radius":{"unit":"mm","value":"1"},"upper":{"unit":"mm","value":"0.1"}}"#,
    ),
    ("compare.point_evaluate", r#"{"actual":"SCAN_ID","points":["POINT_ID"]}"#),
    (
        "compare.edge_create_points",
        r#"{"component":"trim","edge_comparison":"EDGE_COMPARISON_ID","lower":{"unit":"mm","value":"-0.5"},"stations":[0,5],"upper":{"unit":"mm","value":"0.5"}}"#,
    ),
    (
        "compare.thickness_create_points",
        r#"{"field":"THICKNESS_ID","indices":[0,25],"lower":{"unit":"mm","value":"2.9"},"upper":{"unit":"mm","value":"3.1"}}"#,
    ),
];

/// Every parameter, or `command parameter` where one command needs its own text.
const PARAMS: &[(&str, &str)] = &[
    ("actual", "The scan to read, a cloud or a mesh; needed for points on a nominal."),
    ("at", "Places x, y, z on the scan, one after the other."),
    ("component", "What is compared: trim, where the edge ends, or normal, how far it is off the face."),
    ("direction", "The direction x, y, z out of the material at the place, of length 1."),
    ("edge_comparison", "The result of compare edge-trim."),
    ("excluded", "Measured points to leave out, as element:first-last, separated by commas."),
    ("exclusion_reason", "Why these points are left out; the result keeps it."),
    ("face", "The CAD face that the place is on, by its ID, instead of a position."),
    ("field", "The result of compare thickness-wall or compare thickness-material."),
    ("frame", "An alignment whose axes are used instead of those of the nominal."),
    ("indices", "The points of the field, by their numbers, counted from 0."),
    ("lower", "The smallest value that is allowed."),
    (
        "max_angle",
        "The largest angle between the directions of the nominal and the scan, up to 60 degrees. Default: 45.",
    ),
    ("max_offset", "How far the given position may be off the nominal. Default: 0.1 mm."),
    ("name", "A name for the point."),
    ("nominal", "The nominal that the place is on, a CAD body or a mesh."),
    ("plan", "The inspection plan that the point belongs to. Default: inspection."),
    ("points", "The comparison points, by their IDs."),
    ("position", "The place x, y, z in the frame of the nominal."),
    ("run", "A name for this evaluation. Default: one made from the data."),
    ("search_radius", "How far around the place the scan is looked at."),
    ("snap", "How far from the given place the measured point may be. Default: 1 mm."),
    ("stations", "The stations of the edge, by their numbers, counted from 0."),
    ("type", "The direction of the value: normal to the nominal, or along one axis. Default: normal."),
    ("upper", "The largest value that is allowed."),
    ("uv", "The two parameters of the place on the CAD face."),
];

fn of(list: &'static [(&str, &str)], key: &str) -> Option<&'static str> {
    list.iter().find(|(k, _)| *k == key).map(|(_, t)| *t)
}

/// Gives the definition of a command its texts.
pub(crate) fn describe(def: &mut CommandDef) {
    if let Some(help) = of(HELP, def.id.as_str()) {
        def.description = help.to_owned();
    }
    let example = of(EXAMPLES, def.id.as_str()).and_then(|e| fid_canon::parse(e.as_bytes()).ok());
    let CValue::Obj(schema) = &mut def.params_schema else { return };
    schema.extend(example.map(|e| ("examples".to_owned(), CValue::Arr(vec![e]))));
    let Some(CValue::Obj(properties)) = schema.get_mut("properties") else { return };
    for (name, property) in properties {
        // The common text of an alignment says what holds without one.
        if let (CValue::Obj(p), Some(t)) = (property, of(PARAMS, name)) {
            p.insert("description".into(), text(t));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    #[test]
    fn every_command_and_parameter_has_a_text_and_every_text_its_use() {
        let mut names = std::collections::BTreeSet::new();
        for def in command_defs().unwrap() {
            assert_eq!(def.description, of(HELP, def.id.as_str()).unwrap());
            let CValue::Obj(schema) = &def.params_schema else { panic!() };
            assert!(schema.contains_key("examples"), "{}", def.id);
            let Some(CValue::Obj(properties)) = schema.get("properties") else { panic!() };
            for (name, p) in properties {
                let CValue::Obj(p) = p else { panic!() };
                assert!(matches!(p.get("description"), Some(CValue::Str(t)) if t.ends_with('.')), "{name}");
                names.insert(name.clone());
            }
        }
        assert_eq!(HELP.len(), SPECS.len());
        assert!(PARAMS.iter().all(|(k, _)| names.contains(*k)));
        // Every flag that a help names is one of these commands'.
        for (id, help) in HELP {
            for flag in help.split_whitespace().filter_map(|w| w.trim_start_matches('(').strip_prefix("--")) {
                let flag = flag.trim_end_matches([',', '.', ';', ':', ')']).replace('-', "_");
                assert!(names.contains(&flag), "{id}: {flag}");
            }
        }
    }
}
