//! What a number without a unit was taken for (`AUTO.CLI.ARGS` REQ-015, `I18N.UNITS.INPUT` REQ-005).
//!
//! Somebody who types a command gives every length, area and angle its unit. In a document, which is a file for
//! `--params`, a program or the arguments of an assistant, a plain number is in the units of the schema: metres,
//! square metres and radians. That stays so, but not without a word: [`plain_numbers`] finds such numbers, and
//! [`Plain::note`] says what they were read as.

use std::collections::BTreeMap;

use fid_canon::{CValue, MAX_DEPTH};

/// Command, parameter and kind. The kind of `value` is that of the relation in `variant`.
pub const WRITTEN: [(&str, &str, &str); 35] = [
    ("align.set_matrix@1", "matrix", "length"),
    ("align.set_matrix@1", "translation", "length"),
    ("compare.section_create@1", "definition", "planes"),
    ("compare.section_slice_cloud@1", "definition", "planes"),
    ("construct.relate_elements@1", "lower_deviation", "value"),
    ("construct.relate_elements@1", "nominal", "value"),
    ("construct.relate_elements@1", "upper_deviation", "value"),
    ("geo.create_frame@1", "translation", "length"),
    ("geo.extract_nominal@1", "merge_angle", "angle"),
    ("geo.extract_nominal@1", "merge_tolerance", "length"),
    ("geo.extract_nominal@1", "tolerance", "length"),
    ("geo.grow_selection@1", "radius", "length"),
    ("geo.project_points@1", "max_distance", "length"),
    ("geo.query_radius@1", "radius", "length"),
    ("geo.set_transform@1", "translation", "length"),
    ("geo.validate_body@1", "tolerance", "length"),
    ("mesh.check_defects@1", "degenerate_area", "area"),
    ("mesh.remove_noise@1", "min_area", "area"),
    ("mesh.repair@1", "degenerate_area", "area"),
    ("report.move_block_layout@1", "dh", "length"),
    ("report.move_block_layout@1", "dw", "length"),
    ("report.move_block_layout@1", "dx", "length"),
    ("report.move_block_layout@1", "dy", "length"),
    ("report.move_block_layout@1", "h", "length"),
    ("report.move_block_layout@1", "w", "length"),
    ("report.move_block_layout@1", "x", "length"),
    ("report.move_block_layout@1", "y", "length"),
    ("report.set_page_layout@1", "footer", "length"),
    ("report.set_page_layout@1", "header", "length"),
    ("report.set_page_layout@1", "height", "length"),
    ("report.set_page_layout@1", "margins", "length"),
    ("report.set_page_layout@1", "width", "length"),
    ("view.set_clip@1", "centre", "metres"),
    ("view.set_clip@1", "half", "metres"),
    ("view.set_clip@1", "point", "metres"),
];

/// Definitions with lengths and angles inside, in SI, that have no place for a unit.
pub const DEFINED: [(&str, &str); 4] = [
    ("geo.evaluate_curve@1", "def"),
    ("geo.evaluate_surface@1", "def"),
    ("geo.invert_point@1", "def"),
    ("geo.resolve_selection@1", "camera"),
];
/// Gives a quantity in SI, by its kind, as its digits and its unit in the units of a reader.
pub type Shown<'a> = dyn Fn(&str, f64) -> Option<(String, String)> + 'a;

/// How the unit of such a number is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// In the text itself.
    Text,
    /// `{"value", "unit"}` in place of the number.
    Pair,
    /// `length_unit` beside the numbers.
    Beside,
    /// Not at all: the parameter is in metres.
    Metres,
}

/// The numbers without a unit of one kind in one parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Plain {
    pub param: String,
    /// `length`, `area` or `angle`; none for a definition that can have several of these.
    pub kind: Option<&'static str>,
    /// The first of them, in SI, as it was written.
    pub first: f64,
    pub written: String,
    pub count: usize,
    pub form: Form,
}

/// What the values of `key` are in the planes of a section, `<kind>:<key>=<value>,...`; none for a count, a
/// direction, a name.
pub fn plane_key(kind: &str, key: &str) -> Option<&'static str> {
    match key.trim().to_ascii_lowercase().as_str() {
        "sweep" => Some("angle"),
        "step" if kind.trim().eq_ignore_ascii_case("radial") => Some("angle"),
        "extent" | "point" | "step" | "x" | "x0" | "y" | "y0" | "z" | "z0" => Some("length"),
        _ => None,
    }
}

/// A quantity in the units of the shop floor: millimetres, square millimetres or degrees.
pub fn on_the_shop_floor(kind: &str, x: f64) -> Option<(String, String)> {
    let (factor, unit) = match kind {
        "length" => (1e3, "mm"),
        "area" => (1e6, "mm2"),
        "angle" => (180.0 / std::f64::consts::PI, "deg"),
        _ => return None,
    };
    // Twelve digits: a conversion leaves noise in the last ones.
    let rounded: f64 = format!("{:.11e}", x * factor).parse().ok()?;
    Some((fid_canon::format_number(rounded).ok()?, unit.to_string()))
}

impl Plain {
    /// What the numbers were read as. `shown` gives a quantity in SI as its digits and its unit, for the reader.
    pub fn note(&self, shown: &Shown<'_>) -> String {
        let name: String = self.param.chars().take(60).flat_map(char::escape_debug).collect();
        let Some(kind) = self.kind else {
            return format!("the lengths in `{name}` were read as metres and the angles as radians");
        };
        // The unit of the schema and one of the shop floor.
        let (si, small) = match kind {
            "area" => ("m2", "mm2"),
            "angle" => ("rad", "deg"),
            _ => ("m", "mm"),
        };
        let x = &self.written;
        let same = shown(kind, self.first).filter(|(_, unit)| unit != si);
        let is = same.as_ref().map(|(digits, unit)| format!(", which is {digits} {unit}")).unwrap_or_default();
        let unit = same.map_or_else(|| small.to_string(), |(_, unit)| unit);
        let (what, it) = match self.count {
            1 => (format!("`{name}`: {x} was read as {x} {si}{is}"), "it"),
            count => (
                format!(
                    "{count} numbers without a unit in `{name}` were read as {si}; the first, {x}, is {x} {si}{is}"
                ),
                "a number",
            ),
        };
        let pair = |unit: &str| format!("{{\"value\":\"{x}\",\"unit\":\"{unit}\"}}");
        let advice = match self.form {
            Form::Text => format!("With its unit, \"{x}{si}\" or \"{x}{unit}\", {it} cannot be mistaken"),
            // The bus knows an area in no other unit.
            Form::Pair if kind == "area" => format!("With its unit, {}, {it} cannot be mistaken", pair(si)),
            Form::Pair => format!("With its unit, {} or {}, {it} cannot be mistaken", pair(si), pair(&unit)),
            Form::Beside => format!(
                "With the unit beside them, \"length_unit\":\"{si}\" or \"length_unit\":\"{unit}\", {it} cannot be \
                 mistaken"
            ),
            Form::Metres => "This parameter takes metres only".to_string(),
        };
        format!("{what}. {advice}")
    }
}

fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

fn text(v: Option<&CValue>) -> Option<&str> {
    if let Some(CValue::Str(s)) = v {
        Some(s)
    } else {
        None
    }
}

/// A number that is a text and nothing else.
fn alone(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x != 0.0)
}

/// The plain schemas behind `open`: references followed, and every branch of a choice.
fn expand<'s>(root: &'s CValue, mut open: Vec<&'s CValue>) -> Vec<&'s CValue> {
    let mut out: Vec<&'s CValue> = Vec::new();
    while let Some(schema) = open.pop() {
        if out.len() >= MAX_DEPTH || out.iter().any(|s| std::ptr::eq(*s, schema)) {
            continue;
        }
        out.push(schema);
        if let Some(target) = text(member(schema, "$ref")).and_then(|r| r.strip_prefix("#/")) {
            open.extend(target.split('/').try_fold(root, |at, key| member(at, key)));
        }
        for key in ["anyOf", "oneOf", "allOf"] {
            if let Some(CValue::Arr(all)) = member(schema, key) {
                open.extend(all);
            }
        }
    }
    out
}

/// What a plain number under these schemas is; `named`: the call names the unit of its plain numbers itself.
fn kind_of(schemas: &[&CValue], named: bool) -> Option<&'static str> {
    schemas.iter().find_map(|s| {
        let kind = ["length", "area", "angle"].into_iter().find(|k| text(member(s, "x-quantity")) == Some(k))?;
        (member(s, "x-unit").is_some() || !named).then_some(kind)
    })
}

/// Counts the plain numbers in `v` and keeps the first, for every kind.
struct Search<'s> {
    root: &'s CValue,
    named: bool,
    found: BTreeMap<&'static str, (f64, String, usize)>,
}

impl<'s> Search<'s> {
    fn take(&mut self, kind: &'static str, x: f64, written: String) {
        let found = self.found.entry(kind).or_insert((x, written, 0));
        found.2 = found.2.saturating_add(1);
    }

    fn walk(&mut self, v: &CValue, schemas: &[&'s CValue], depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match v {
            CValue::Num(x) if *x != 0.0 => {
                if let Some(kind) = kind_of(schemas, self.named) {
                    self.take(kind, *x, fid_canon::format_number(*x).unwrap_or_default());
                }
            }
            CValue::Arr(all) => {
                let of = |s: &&'s CValue| member(s, "items");
                let next = expand(self.root, schemas.iter().filter_map(of).collect());
                all.iter().for_each(|x| self.walk(x, &next, depth + 1));
            }
            CValue::Obj(o) => {
                for (key, x) in o {
                    // `{"mm": 0.05}`: the key says the unit (I18N.UNITS.INPUT).
                    let says = ["mm", "deg"].contains(&key.as_str());
                    if says && schemas.iter().any(|s| member(s, "properties").is_some_and(|p| member(p, key).is_some()))
                    {
                        continue;
                    }
                    let of = |s: &&'s CValue| {
                        let own = member(s, "properties").and_then(|p| member(p, key));
                        own.or_else(|| member(s, "additionalProperties"))
                    };
                    let next = expand(self.root, schemas.iter().filter_map(of).collect());
                    self.walk(x, &next, depth + 1);
                }
            }
            _ => {}
        }
    }

    /// A text that [`WRITTEN`] has.
    fn written(&mut self, v: &CValue, kind: &str) {
        let of = if kind == "area" { "area" } else { "length" };
        match v {
            CValue::Num(x) if *x != 0.0 => self.take(of, *x, fid_canon::format_number(*x).unwrap_or_default()),
            CValue::Str(s) if kind == "planes" => {
                let (plane, keys) = s.split_once(':').unwrap_or(("", s));
                for (key, value) in keys.split(',').filter_map(|item| item.split_once('=')) {
                    let Some(of) = plane_key(plane, key) else { continue };
                    value.split('/').for_each(|part| self.part(of, part));
                }
            }
            CValue::Str(s) => s.split(',').for_each(|part| self.part(of, part)),
            _ => {}
        }
    }

    fn part(&mut self, kind: &'static str, part: &str) {
        if let Some(x) = alone(part) {
            self.take(kind, x, part.trim().to_string());
        }
    }
}

/// Whether the command takes such a text without a unit. The others refuse it, so it was not read as anything.
fn takes_plain(command: &str) -> bool {
    ["align.", "compare.", "mesh.", "view."].iter().any(|domain| command.starts_with(domain))
}

/// The places of the translation in the 16 entries of a matrix by rows, and by columns.
const BY_ROWS: [usize; 3] = [3, 7, 11];
const BY_COLUMNS: [usize; 3] = [12, 13, 14];

/// The parameters of `params` with numbers that have no unit and mean a length, an area or an angle; `among` says
/// which parameters to look at.
pub fn plain_numbers(
    command: &str,
    schema: &CValue,
    params: &BTreeMap<String, CValue>,
    among: &dyn Fn(&str) -> bool,
) -> Vec<Plain> {
    let given = |name: &str| params.get(name).is_some_and(|v| *v != CValue::Null);
    let named = given("unit");
    let mut out = Vec::new();
    for (name, value) in params.iter().filter(|(name, _)| among(name)) {
        let mut search = Search { root: schema, named, found: BTreeMap::new() };
        if DEFINED.contains(&(command, name)) {
            if !matches!(value, CValue::Null) {
                let (written, first) = (String::new(), 0.0);
                out.push(Plain { param: name.clone(), kind: None, first, written, count: 1, form: Form::Metres });
            }
            continue;
        }
        let list = WRITTEN.iter().find(|(c, n, _)| *c == command && n == name);
        let form = match (list, value) {
            (Some(_), CValue::Arr(all)) if command.starts_with("align.set_matrix@") => {
                let places = match text(params.get("order")) {
                    _ if name != "matrix" => [0, 1, 2],
                    Some("column_major") => BY_COLUMNS,
                    _ => BY_ROWS,
                };
                for v in places.iter().filter(|_| !given("length_unit")).filter_map(|i| all.get(*i)) {
                    search.written(v, "length");
                }
                Form::Beside
            }
            (Some((_, _, kind)), CValue::Num(_) | CValue::Str(_)) => {
                if takes_plain(command) {
                    search.written(value, kind);
                }
                if *kind == "metres" {
                    Form::Metres
                } else {
                    Form::Text
                }
            }
            _ => {
                let own = member(schema, "properties").and_then(|p| member(p, name));
                search.walk(value, &expand(schema, own.into_iter().collect()), 0);
                Form::Pair
            }
        };
        for (kind, (first, written, count)) in search.found {
            out.push(Plain { param: name.clone(), kind: Some(kind), first, written, count, form });
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn json(s: &str) -> CValue {
        fid_canon::parse(s.as_bytes()).unwrap()
    }

    fn notes(command: &str, schema: &str, params: &str) -> Vec<String> {
        let CValue::Obj(params) = json(params) else { panic!() };
        let all = plain_numbers(command, &json(schema), &params, &|_| true);
        all.iter().map(|p| p.note(&on_the_shop_floor)).collect()
    }

    #[test]
    fn a_plain_number_is_said_with_what_it_is() {
        let area = r#"{"properties":{"min_area":{"type":"string"}}}"#;
        assert_eq!(
            notes("mesh.remove_noise@1", area, r#"{"min_area":"2"}"#),
            ["`min_area`: 2 was read as 2 m2, which is 2000000 mm2. With its unit, \"2m2\" or \"2mm2\", it cannot be mistaken"]
        );
        for right in ["\"2mm2\"", "\"0\"", "null"] {
            assert!(notes("mesh.remove_noise@1", area, &format!(r#"{{"min_area":{right}}}"#)).is_empty(), "{right}");
        }
        let point = r##"{"$defs":{"l":{"type":"number","x-quantity":"length","x-unit":"m"}},"properties":{
            "points":{"items":{"items":{"$ref":"#/$defs/l"}}},"k":{"type":"integer"},
            "tilt":{"anyOf":[{"type":"null"},{"type":"number","x-quantity":"angle","x-unit":"rad"}]}}}"##;
        let all = notes("x.y@1", point, r#"{"k":3,"points":[[0,0.1,0],[0,0,0.2]],"tilt":1.5707963267948966}"#);
        assert!(all[0].starts_with(
            "2 numbers without a unit in `points` were read as m; the first, 0.1, is 0.1 m, which is 100 mm"
        ));
        assert!(all[1].contains("which is 90 deg"), "{all:?}");
        assert_eq!(all.len(), 2);
        let own = r#"{"points":[[0,{"unit":"mm","value":"5"},0]]}"#;
        assert!(notes("x.y@1", point, own).is_empty());
    }

    #[test]
    fn a_unit_beside_them_and_the_texts_count() {
        let frame = r#"{"properties":{"translate":{"items":{"type":"number","x-quantity":"length"}},"unit":{}}}"#;
        assert!(notes("align.create_frame@1", frame, r#"{"translate":[5,0,0],"unit":"mm"}"#).is_empty());
        assert_eq!(notes("align.create_frame@1", frame, r#"{"translate":[5,0,0]}"#).len(), 1);
        let texts = r#"{"properties":{}}"#;
        for (command, params, count) in [
            ("compare.section_create@1", r#"{"definition":"single:z=5"}"#, 1),
            ("compare.section_create@1", r#"{"definition":"single:z=5mm"}"#, 0),
            ("align.set_matrix@1", r#"{"translation":["5","0","0"]}"#, 1),
            ("align.set_matrix@1", r#"{"length_unit":"mm","translation":["5","0","0"]}"#, 0),
            (
                "align.set_matrix@1",
                r#"{"matrix":["1","0","0","0","0","1","0","0","0","0","1","0","0","0","0","1"]}"#,
                0,
            ),
            ("view.set_clip@1", r#"{"point":"0,0,5"}"#, 1),
            ("geo.evaluate_curve@1", r#"{"def":{"type":"line"}}"#, 1),
        ] {
            assert_eq!(notes(command, texts, params).len(), count, "{command} {params}");
        }
        // These refuse a number without a unit, so it was not read as anything.
        for (command, params) in [
            ("construct.relate_elements@1", r#"{"nominal":"1","variant":"plane_plane_angle"}"#),
            ("geo.query_radius@1", r#"{"radius":"5"}"#),
            ("report.set_page_layout@1", r#"{"footer":"5"}"#),
        ] {
            assert!(notes(command, texts, params).is_empty(), "{command}");
        }
    }

    /// Only what is a length or an angle in the planes of a section, and each as what it is.
    #[test]
    fn a_count_and_a_direction_are_no_lengths() {
        let of = |definition: &str| {
            notes("compare.section_create@1", r#"{"properties":{}}"#, &format!(r#"{{"definition":"{definition}"}}"#))
        };
        for right in [
            "parallel:x0=0.1mm,step=0.1mm,count=3",
            "single:normal=0/0/1,point=0mm/0mm/0.5mm",
            "radial:point=0/0/0,axis=0/0/1,ref=1/0/0,step=30deg,count=10",
        ] {
            assert!(of(right).is_empty(), "{right}: {:?}", of(right));
        }
        let all = of("radial:point=0/0/5,axis=0/0/1,ref=1/0/0,step=0.5,sweep=1");
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].starts_with("2 numbers without a unit in `definition` were read as rad; the first, 0.5,"));
        assert!(all[1].starts_with("`definition`: 5 was read as 5 m, which is 5000 mm."), "{all:?}");
    }

    /// `{"mm": 0.05}` says its unit with its key, alone and as a list, and a number beside it still does not.
    #[test]
    fn a_key_that_is_the_unit_leaves_nothing_to_say() {
        let of = |kind: &str| format!(r#"{{"type":"number","x-quantity":"{kind}"}}"#);
        let (length, angle) = (of("length"), of("angle"));
        let schema = format!(
            r#"{{"properties":{{"u":{{"properties":{{"mm":{length},"deg":{angle}}}}},
            "at":{{"properties":{{"mm":{{"items":{length}}}}}}},"gap":{{"properties":{{"wide":{length}}}}}}}}}"#
        );
        for said in [r#"{"u":{"mm":0.05}}"#, r#"{"u":{"deg":1.5}}"#, r#"{"at":{"mm":[10,-10,0]}}"#] {
            assert!(notes("x.y@1", &schema, said).is_empty(), "{said}");
        }
        assert_eq!(notes("x.y@1", &schema, r#"{"gap":{"wide":0.05}}"#).len(), 1);
    }

    /// The form that is advised is the one that the parameter takes, in a unit of the right kind for every reader.
    #[test]
    fn the_advice_can_be_followed() {
        let number = r#"{"properties":{"x":{"type":"number","x-quantity":"length","x-unit":"m"},
            "a":{"type":"number","x-quantity":"angle","x-unit":"rad"},
            "s":{"type":"number","x-quantity":"area","x-unit":"m2"}}}"#;
        let texts = r#"{"properties":{}}"#;
        let shown = |kind: &str, x: f64| on_the_shop_floor(kind, x);
        let si = |kind: &str, x: f64| {
            let unit = [("area", "m2"), ("angle", "rad"), ("length", "m")].into_iter().find(|(k, _)| *k == kind)?.1;
            Some((x.to_string(), unit.to_string()))
        };
        let none = |_: &str, _: f64| None;
        let by_columns = r#"{"order":"column_major","matrix":[1,0,0,3,0,1,0,0,0,0,1,0,5,0,0,1]}"#;
        for (command, schema, params, says) in [
            ("x.y@1", number, r#"{"x":5}"#, r#"{"value":"5","unit":"m"} or {"value":"5","unit":"mm"}, it"#),
            ("x.y@1", number, r#"{"a":0.01}"#, r#"{"value":"0.01","unit":"rad"} or {"value":"0.01","unit":"deg"}, it"#),
            ("x.y@1", number, r#"{"s":1}"#, r#"With its unit, {"value":"1","unit":"m2"}, it"#),
            ("mesh.repair@1", texts, r#"{"degenerate_area":"1e-7"}"#, r#""1e-7m2" or "1e-7mm2", it"#),
            ("align.set_matrix@1", texts, by_columns, r#"`matrix`: 5 was read as 5 m"#),
            ("align.set_matrix@1", texts, by_columns, r#"them, "length_unit":"m" or "length_unit":"mm", it"#),
            ("view.set_clip@1", texts, r#"{"point":"0,0,5"}"#, "This parameter takes metres only"),
        ] {
            let CValue::Obj(params) = json(params) else { panic!() };
            let all = plain_numbers(command, &json(schema), &params, &|_| true);
            assert_eq!(all.len(), 1, "{all:?}");
            for reader in [&shown as &Shown<'_>, &si, &none] {
                assert!(all[0].note(reader).contains(says), "{}", all[0].note(reader));
            }
        }
    }
}
