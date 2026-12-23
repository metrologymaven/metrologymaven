//! Registry definition of `report.propose_balloons@1`.

use super::model::{Origin, Remark, MAX_OCR_CANDIDATES, MAX_PROPOSALS};
use super::zone::MAX_COLUMNS;
use crate::balloon::auto_parse::{Confidence, Form, Modifier, NoteTag, Other, Reason, Toleranced, Unit, UnitSource};
use crate::balloon::register::defs::{def_of_class, id, num, object, pattern, point, strs, text, Spec};
use crate::doc::model::obj;
use crate::doc::text::MAX_TEXT_BYTES;
use fid_canon::CValue;
use fid_gdt::chars::model::{CharacteristicInput, Defs, Family, QifKind, Wire};
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-12-14";
const INTEGER: &str = "^(0|-?[1-9][0-9]{0,18})$";
const NATURAL: &str = "^(0|[1-9][0-9]{0,18})$";
const DECIMAL: &str = r"^[+-]?[0-9]+(\.[0-9]+)?$";

fn words(values: &[&str], description: &str) -> CValue {
    obj([("type", text("string")), ("enum", strs(values)), ("description", text(description))])
}

fn or_null(schema: CValue) -> CValue {
    obj([("anyOf", CValue::Arr(vec![schema, obj([("type", text("null"))])]))])
}

fn array(items: CValue, description: &str) -> CValue {
    obj([("type", text("array")), ("items", items), ("description", text(description))])
}

fn rect(description: &str) -> CValue {
    let side = || pattern(INTEGER, "In 0.01 mm from the top left corner of the sheet.");
    let mut v =
        object(&["x0", "x1", "y0", "y1"], obj([("x0", side()), ("x1", side()), ("y0", side()), ("y1", side())]));
    if let CValue::Obj(m) = &mut v {
        m.insert("description".to_string(), text(description));
    }
    v
}

fn untrusted() -> CValue {
    let value = obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))]);
    object(&["text", "untrusted"], obj([("text", value), ("untrusted", obj([("const", CValue::Bool(true))]))]))
}

/// The wire names of all values of an enum.
macro_rules! all {
    ($t:ty) => {
        <$t>::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>()
    };
}

fn requirement() -> CValue {
    let decimal = |d: &str| or_null(pattern(DECIMAL, d));
    let modifiers = || array(words(&all!(Modifier), "A modifier."), "In the order of the frame.");
    let label = pattern("^[A-Z]{1,2}(-[A-Z]{1,2})*$", "One datum, or several as one.");
    let datum = object(&["label", "modifiers"], obj([("label", label), ("modifiers", modifiers())]));
    let geometric = QifKind::ALL.iter().filter(|k| k.family() == Family::Geometric).map(|k| k.as_str());
    let dimension = object(
        &["chamfer_angle", "fit", "form", "lower", "nominal", "toleranced", "upper"],
        obj([
            ("chamfer_angle", decimal("In degrees.")),
            ("fit", or_null(pattern("^[A-Za-z]{1,2}[0-9]{1,2}(/[A-Za-z]{1,2}[0-9]{1,2})?$", "For example H7."))),
            ("form", words(&all!(Form), "What the dimension measures.")),
            ("lower", decimal("The lower deviation or limit.")),
            ("nominal", decimal("The nominal.")),
            ("toleranced", words(&all!(Toleranced), "How the limits are stated.")),
            ("upper", decimal("The upper deviation or limit.")),
        ]),
    );
    let frame = object(
        &["datums", "modifiers", "symbol", "tolerance", "zone"],
        obj([
            ("datums", array(datum, "The datum boxes, in order.")),
            ("modifiers", modifiers()),
            ("symbol", words(&geometric.collect::<Vec<_>>(), "The tolerance.")),
            ("tolerance", decimal("The tolerance value.")),
            ("zone", or_null(words(&all!(Form), "The sign before the tolerance value."))),
        ]),
    );
    let other = object(&["recognised"], obj([("recognised", words(&all!(Other), "What it is."))]));
    let one = |name: &'static str, schema: CValue| object(&[name], obj([(name, schema)]));
    obj([("oneOf", CValue::Arr(vec![one("dimension", dimension), one("frame", frame), one("other", other)]))])
}

fn callout() -> CValue {
    let members = obj([
        ("bbox", rect("The area of the text.")),
        ("confidence", words(&all!(Confidence), "How completely the text was read.")),
        ("count", pattern(NATURAL, "Number of features: 4 for 4X.")),
        ("raw_text", untrusted()),
        ("reasons", array(words(&all!(Reason), "A reason."), "Why the confidence is not high, or how it was read.")),
        ("requirement", requirement()),
        ("run_ids", array(pattern(NATURAL, "A text run; those of OCR candidates follow."), "The texts.")),
        ("unit", or_null(words(&all!(Unit), "The unit of the numbers."))),
        ("unit_source", or_null(words(&all!(UnitSource), "Where the unit comes from."))),
    ]);
    let names = ["bbox", "confidence", "count", "raw_text", "reasons", "requirement", "run_ids", "unit", "unit_source"];
    object(&names, members)
}

fn summary() -> CValue {
    let n = |d: &str| pattern(NATURAL, d);
    let note = object(
        &["bbox", "raw_text", "run_ids", "tag"],
        obj([
            ("bbox", rect("The area of the note.")),
            ("raw_text", untrusted()),
            ("run_ids", array(pattern(NATURAL, "A text run."), "The texts.")),
            ("tag", words(&all!(NoteTag), "What the note is about.")),
        ]),
    );
    let size = object(&["height", "width"], obj([("height", n("In 0.01 mm.")), ("width", n("In 0.01 mm."))]));
    let members = obj([
        ("already_ballooned", n("Callouts that have their balloons already.")),
        ("diagnostics", array(words(&[super::RASTER_NEEDS_OCR], "A code."), "What is missing on this sheet.")),
        ("notes", array(note, "Every line that is not a callout. A person has to read those on units and tolerances.")),
        ("off_sheet", n("Texts outside the sheet; they have no effect.")),
        ("page_kind", words(&["vector", "mixed", "raster_only"], "What the sheet consists of.")),
        ("repeated_candidates", n("OCR candidates that lie on a text of the PDF or repeat another one.")),
        ("sheet", id("Sheet ID (UUIDv7).")),
        ("size", or_null(size)),
        ("stated_unit", or_null(words(&all!(Unit), "The unit that a note on the sheet states."))),
        ("warnings", array(pattern("^[a-z_]{1,64}$", "A code."), "What the file has that was not read.")),
    ]);
    let names = [
        "already_ballooned",
        "diagnostics",
        "notes",
        "off_sheet",
        "page_kind",
        "repeated_candidates",
        "sheet",
        "size",
        "stated_unit",
        "warnings",
    ];
    object(&names, members)
}

fn params() -> CValue {
    let grid = object(
        &["columns", "letters_from", "numbers_from", "rows"],
        obj([
            ("area", or_null(rect("The divided area; the whole sheet if left out."))),
            ("columns", pattern("^[1-9][0-9]?$", &format!("Number of columns, at most {MAX_COLUMNS}."))),
            ("letters_from", words(&["bottom", "top"], "The edge with row A.")),
            ("numbers_from", words(&["left", "right"], "The edge with column 1.")),
            ("rows", pattern("^([1-9]|1[0-9]|2[0-4])$", "Number of rows; the letters leave out I and O.")),
        ]),
    );
    let words_of_image = obj([
        ("type", text("string")),
        ("maxLength", num(MAX_TEXT_BYTES)),
        ("x-untrusted", CValue::Bool(true)),
        ("description", text("The text as read.")),
    ]);
    let candidate = object(
        &["bbox", "font_h_cmm", "sheet", "text"],
        obj([
            ("angle_mdeg", pattern(NATURAL, "Counter-clockwise angle in 0.001 degrees, below 360000; 0 if left out.")),
            ("bbox", rect("The area of the text, inside the sheet.")),
            ("font_h_cmm", pattern(NATURAL, "Height of the letters in 0.01 mm, 1 to 100000.")),
            ("sheet", id("Sheet ID (UUIDv7).")),
            ("text", words_of_image),
        ]),
    );
    let mut candidates = array(candidate, "Texts that an OCR or vision program read from a sheet.");
    if let CValue::Obj(m) = &mut candidates {
        m.insert("maxItems".to_string(), num(MAX_OCR_CANDIDATES));
    }
    let unit = words(&["mm", "in"], "The unit of numbers that have none, from the drawing's title block.");
    let dialect = words(&["ASME", "ISO"], "The dialect the drawing is written in. Adoption needs it.");
    object(
        &["drawing_rev"],
        obj([
            ("default_unit", or_null(unit)),
            ("dialect", or_null(dialect)),
            ("drawing_rev", id("The ID of the drawing revision, as `fid report list-drawing-balloon` shows it.")),
            ("ocr_candidates", candidates),
            ("sheets", or_null(array(id("Sheet ID (UUIDv7)."), "Only these sheets; all if left out."))),
            ("zone_grid", or_null(grid)),
        ]),
    )
}

/// `report.propose_balloons@1` (`W1`).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut defs = Defs::new();
    let zone = or_null(pattern("^[A-HJ-NP-Z][1-9][0-9]?$", "The drawing zone of the callout."));
    let proposal = obj([
        ("anchor", point("Where the leader line ends, on the callout.")),
        (
            "balloons",
            array(
                id("The ID of the balloon, as `fid report list-balloon` shows it."),
                "The balloons that were on the callout already.",
            ),
        ),
        ("callout", callout()),
        ("characteristic", or_null(CharacteristicInput::schema(&mut defs))),
        ("label", point("The middle of the balloon.")),
        ("number", pattern("^[1-9][0-9]{0,9}$", "Balloon number.")),
        ("origin", words(&all!(Origin), "Where the text comes from.")),
        ("remarks", array(words(&all!(Remark), "A remark."), "What a person should know.")),
        ("sheet", id("Sheet ID (UUIDv7).")),
        ("zone", zone),
    ]);
    let names =
        ["anchor", "balloons", "callout", "characteristic", "label", "number", "origin", "remarks", "sheet", "zone"];
    let mut proposals = array(object(&names, proposal), "Ascending by number.");
    if let CValue::Obj(m) = &mut proposals {
        m.insert("maxItems".to_string(), num(MAX_PROPOSALS));
    }
    let mut result = object(
        &["dialect", "drawing_rev", "proposals", "sheets"],
        obj([
            ("dialect", or_null(words(&["ASME", "ISO"], "The dialect as given."))),
            ("drawing_rev", id("The ID of the drawing revision, as `fid report list-drawing-balloon` shows it.")),
            ("proposals", proposals),
            ("sheets", array(summary(), "What else is on the sheets, in their order.")),
        ]),
    );
    if let CValue::Obj(m) = &mut result {
        m.insert("$defs".to_string(), CValue::Obj(defs));
    }
    let spec = Spec {
        name: "report.propose_balloons",
        title: "Propose balloons for a drawing",
        description: "Finds the dimensions and tolerance frames in the text of a drawing revision and gives each a \
                      number, a free place for its balloon and, if it is clear, a ready characteristic. It changes \
                      no balloon: report.add_char_balloon places the ones that are wanted.",
        params: params(),
        result,
        write: true,
    };
    fid_registry::explain(vec![def_of_class(spec, "W1", LIFECYCLE_SINCE)?], include_bytes!("help.json"))
}
