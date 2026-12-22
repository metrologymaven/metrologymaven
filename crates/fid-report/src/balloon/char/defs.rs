//! Registry definition of `report.add_char_balloon@1`. The schema of the characteristic comes from
//! the GDT model itself.

use crate::balloon::register::defs::{balloon_schema, def_since, object, placement_schema, strs, text, Spec};
use crate::doc::model::obj;
use fid_canon::CValue;
use fid_gdt::chars::model::{Characteristic, CharacteristicInput, Defs, Wire};
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-12-13";
const PLAN_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

fn with_defs(schema: CValue, defs: Defs) -> CValue {
    match schema {
        CValue::Obj(mut m) => {
            m.insert("$defs".to_string(), CValue::Obj(defs));
            CValue::Obj(m)
        }
        other => other,
    }
}

/// `report.add_char_balloon@1` (`W2`).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let plan = || obj([("type", text("string")), ("pattern", text(PLAN_PATTERN)), ("description", text("The plan."))]);

    // The schema lets a call without a dialect through, so that the command can say what is wrong.
    let asked = obj([
        ("enum", CValue::Arr(vec![text("ASME"), text("ISO"), CValue::Null])),
        (
            "description",
            text(
                "The dialect the drawing is written in. It must be stated and has no default: without one the \
                 command answers report.dialect_missing.",
            ),
        ),
    ]);
    let mut defs = Defs::new();
    let mut params =
        vec![("characteristic", CharacteristicInput::schema(&mut defs)), ("dialect", asked), ("plan", plan())];
    params.extend(placement_schema());
    let params = CValue::Obj(params.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let required = ["anchor", "characteristic", "drawing_rev", "label", "plan", "sheet"];
    let params = super::command::as_printed(with_defs(object(&required, params), defs));

    let mut defs = Defs::new();
    let governing_spec = obj([
        ("type", strs(&["object", "null"])),
        ("description", text("The governing spec handed down by the plan or the tenant; null if neither has one.")),
    ]);
    let result = obj([
        ("balloon", balloon_schema()),
        ("branch", obj([("type", text("string")), ("enum", strs(&["agent", "working"]))])),
        ("characteristic", Characteristic::schema(&mut defs)),
        (
            "dialect",
            obj([
                ("type", text("string")),
                ("enum", strs(&["ASME", "ISO"])),
                ("description", text("The dialect as given.")),
            ]),
        ),
        ("dry_run", obj([("type", text("boolean"))])),
        ("governing_spec", governing_spec),
        ("plan", plan()),
    ]);
    let required = ["balloon", "branch", "characteristic", "dialect", "dry_run", "governing_spec", "plan"];
    let result = with_defs(object(&required, result), defs);

    let def = def_since(
        Spec {
            name: "report.add_char_balloon",
            title: "Create a characteristic with its balloon",
            description: "Creates a characteristic from a callout on a drawing and places its numbered balloon, \
                          both or neither.",
            params,
            result,
            write: true,
        },
        LIFECYCLE_SINCE,
    )?;
    fid_registry::explain(vec![def], include_bytes!("help.json"))
}
