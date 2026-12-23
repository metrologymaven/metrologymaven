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

/// The numbers without a unit in one parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Plain {
    pub param: String,
    /// `length`, `area` or `angle`; none for a definition that can have several of these.
    pub kind: Option<&'static str>,
    /// The first of them, in SI, as it was written.
    pub first: f64,
    pub written: String,
    pub count: usize,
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
        let si = match kind {
            "area" => "m2",
            "angle" => "rad",
            _ => "m",
        };
        let x = &self.written;
        let same = shown(kind, self.first).filter(|(_, unit)| unit != si);
        let is = same.as_ref().map(|(digits, unit)| format!(", which is {digits} {unit}")).unwrap_or_default();
        let unit = same.map_or_else(|| "mm".to_string(), |(_, unit)| unit);
        if self.count > 1 {
            let count = self.count;
            return format!(
                "{count} numbers without a unit in `{name}` were read as {si}; the first, {x}, is {x} {si}{is}. With \
                 its unit, as in \"{x}{unit}\", a number cannot be mistaken"
            );
        }
        format!(
            "`{name}`: {x} was read as {x} {si}{is}. With its unit, \"{x}{si}\" or \"{x}{unit}\", it cannot be mistaken"
        )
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

/// Counts the plain numbers in `v` and keeps the first.
struct Search<'s> {
    root: &'s CValue,
    named: bool,
    found: Option<(&'static str, f64, String)>,
    count: usize,
}

impl<'s> Search<'s> {
    fn take(&mut self, kind: &'static str, x: f64, written: String) {
        self.count = self.count.saturating_add(1);
        self.found.get_or_insert((kind, x, written));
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
    fn written(&mut self, v: &CValue, kind: &str, angle: bool) {
        let kind = match kind {
            "area" => "area",
            "angle" => "angle",
            "value" if angle => "angle",
            _ => "length",
        };
        match v {
            CValue::Num(x) if *x != 0.0 => self.take(kind, *x, fid_canon::format_number(*x).unwrap_or_default()),
            CValue::Str(s) => {
                // Alone, in a list with commas, or behind the `=` of a definition.
                for part in s.split([',', '/']) {
                    let part = part.rsplit(['=', ':']).next().unwrap_or(part);
                    if let Some(x) = alone(part) {
                        self.take(kind, x, part.trim().to_string());
                    }
                }
            }
            _ => {}
        }
    }
}

/// The places of the translation in the 16 entries of a matrix by rows.
const TRANSLATION: [usize; 3] = [3, 7, 11];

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
    let angle = text(params.get("variant")).is_some_and(|v| v.contains("angle"));
    let mut out = Vec::new();
    for (name, value) in params.iter().filter(|(name, _)| among(name)) {
        let mut search = Search { root: schema, named, found: None, count: 0 };
        if DEFINED.contains(&(command, name)) {
            if !matches!(value, CValue::Null) {
                let (written, first) = (String::new(), 0.0);
                out.push(Plain { param: name.clone(), kind: None, first, written, count: 1 });
            }
            continue;
        }
        let list = WRITTEN.iter().find(|(c, n, _)| *c == command && n == name);
        match (list, value) {
            (Some(_), CValue::Arr(all)) if command.starts_with("align.set_matrix@") => {
                let places: &[usize] = if name == "matrix" { &TRANSLATION } else { &[0, 1, 2] };
                for v in places.iter().filter(|_| !given("length_unit")).filter_map(|i| all.get(*i)) {
                    search.written(v, "length", false);
                }
            }
            (Some((_, _, kind)), CValue::Num(_) | CValue::Str(_)) => search.written(value, kind, angle),
            _ => {
                let own = member(schema, "properties").and_then(|p| member(p, name));
                search.walk(value, &expand(schema, own.into_iter().collect()), 0);
            }
        }
        if let Some((kind, first, written)) = search.found {
            out.push(Plain { param: name.clone(), kind: Some(kind), first, written, count: search.count });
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
        let angle = r#"{"nominal":"1","variant":"plane_plane_angle"}"#;
        assert!(notes("construct.relate_elements@1", texts, angle)[0].contains("rad"));
    }
}
