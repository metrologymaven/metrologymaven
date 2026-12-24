//! AUTO.MCP.PROJ REQ-008 over every tool: a client that passes a plain number is told what it counts in. Without
//! that, an agent that thinks in millimetres stores a part a thousand times too large.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use std::collections::BTreeSet;

/// Lengths, angles or directions that still come without a word on what they count. The list only gets shorter:
/// the registry has to say it.
const SILENT: [&str; 2] = ["geo_resolve_selection.lasso", "geo_resolve_selection.pick"];

/// Objects whose members the registry leaves open, because another schema checks them. Whoever finds a length in
/// one moves it to [`SILENT`].
const OPEN: [&str; 30] = [
    "check_eval_distance.elements",
    "check_eval_distance.measurand",
    "doctor_show_report.report",
    "export_cloud_e57.options",
    "export_mesh_3mf.options",
    "export_qif_json.options",
    "gdt_edit_characteristic.set",
    "geo_query_selection.query",
    "import_cad_step.options",
    "import_cloud_ascii.options",
    "import_cloud_e57.options",
    "import_cloud_ptx.options",
    "import_file.options",
    "import_mesh_3mf.options",
    "import_mesh_obj.options",
    "import_mesh_ply.options",
    "import_mesh_stl.options",
    "import_qif_json.options",
    "import_score_fidelity.limits",
    "program_edit_insert_steps.steps",
    "program_edit_update_step.patch",
    "program_edit_wrap_steps.wrapper",
    "report_add_block.payload",
    "report_add_char_balloon.characteristic",
    "report_apply_style.style",
    "report_set_header_ppap.header",
    "report_set_style.font",
    "request_file_request.params",
    "settings_set_value.value",
    "view_set_viewports.layout",
];

const WORDS: [&str; 9] =
    ["metre", "radian", "degree", " mm", "unit", "number of", "how many", "fraction", "between 0 and 1"];

fn has(o: &CValue, key: &str) -> bool {
    matches!(o, CValue::Obj(o) if o.contains_key(key))
}

fn is(o: &CValue, ty: &str) -> bool {
    let CValue::Obj(o) = o else { return false };
    match o.get("type") {
        Some(CValue::Str(t)) => t == ty,
        Some(CValue::Arr(all)) => all.contains(&CValue::Str(ty.to_string())),
        _ => false,
    }
}

/// Collects the places where a number may be passed and nothing says what it counts, and those where anything may.
fn silent(schema: &CValue, at: &str, said: bool, out: &mut BTreeSet<String>) {
    let CValue::Obj(o) = schema else { return };
    let told = |t: &str| WORDS.iter().any(|w| t.to_lowercase().contains(w));
    let said = said || matches!(o.get("description"), Some(CValue::Str(t)) if told(t));
    let choice = ["anyOf", "oneOf", "allOf"].iter().any(|k| o.contains_key(*k));
    let anything = !choice && !["type", "enum", "const"].iter().any(|k| o.contains_key(*k))
        || is(schema, "array") && !has(schema, "items") && !has(schema, "prefixItems") && !choice
        || is(schema, "object") && !has(schema, "properties") && !has(schema, "additionalProperties") && !choice;
    if (is(schema, "number") || anything) && !said {
        out.insert(at.to_string());
    }
    if let Some(CValue::Obj(members)) = o.get("properties") {
        members.values().for_each(|m| silent(m, at, said, out));
    }
    for key in ["items", "additionalProperties"] {
        o.get(key).into_iter().for_each(|m| silent(m, at, said, out));
    }
    for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
        if let Some(CValue::Arr(all)) = o.get(key) {
            all.iter().for_each(|m| silent(m, at, said, out));
        }
    }
}

#[test]
fn every_number_that_a_tool_takes_says_what_it_counts() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let export = fid_registry_build::build_workspace(&catalogue).unwrap();
    let mut found = BTreeSet::new();
    let mut tools = 0;
    for command in &fid_surface::project(&export.bytes).unwrap().commands {
        let Some(tool) = fid_mcp::tools::tool_for(command).unwrap() else { continue };
        tools += 1;
        let CValue::Obj(input) = &tool.input_schema else { panic!("{}", tool.name) };
        let Some(CValue::Obj(params)) = input.get("properties") else { continue };
        for (name, schema) in params {
            silent(schema, &format!("{}.{name}", tool.name), false, &mut found);
        }
    }
    assert!(tools > 200, "{tools}");
    let known: BTreeSet<String> = SILENT.iter().chain(&OPEN).map(|s| s.to_string()).collect();
    assert_eq!(found, known, "a parameter lost its unit, or has one now and leaves the list");
}
