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
    let dialect = |description: &str| {
        obj([("type", text("string")), ("enum", strs(&["ASME", "ISO"])), ("description", text(description))])
    };
    let plan = || obj([("type", text("string")), ("pattern", text(PLAN_PATTERN)), ("description", text("The plan."))]);

    let mut defs = Defs::new();
    let mut params = vec![
        ("characteristic", CharacteristicInput::schema(&mut defs)),
        ("dialect", dialect("The dialect the drawing is written in. There is no default.")),
        ("plan", plan()),
    ];
    params.extend(placement_schema());
    let params = CValue::Obj(params.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let required = ["anchor", "characteristic", "dialect", "drawing_rev", "label", "plan", "sheet"];
    let params = with_defs(object(&required, params), defs);

    let mut defs = Defs::new();
    let governing_spec = obj([
        ("type", strs(&["object", "null"])),
        ("description", text("The governing spec handed down by the plan or the tenant; null if neither has one.")),
    ]);
    let result = obj([
        ("balloon", balloon_schema()),
        ("branch", obj([("type", text("string")), ("enum", strs(&["agent", "working"]))])),
        ("characteristic", Characteristic::schema(&mut defs)),
        ("dialect", dialect("The dialect as given.")),
        ("dry_run", obj([("type", text("boolean"))])),
        ("governing_spec", governing_spec),
        ("plan", plan()),
    ]);
    let required = ["balloon", "branch", "characteristic", "dialect", "dry_run", "governing_spec", "plan"];
    let result = with_defs(object(&required, result), defs);

    Ok(vec![def_since(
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
    )?])
}
