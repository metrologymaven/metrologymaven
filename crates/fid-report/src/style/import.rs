//! Build-time projection of UX.REPORT.STYLE onto the existing report and journal fields.
use crate::schema::{centipoints, OUTCOMES, ROLES};
use fid_canon::CValue;
use fid_design_pkg::{tokens::parse_alias, Package};
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, error::Error};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn token(pkg: &Package, reference: &str, types: &[&str]) -> Result<CValue> {
    let name = parse_alias(reference).ok_or("expected a design token reference")?;
    let resolved = pkg.resolve(name)?;
    if !resolved.ty.as_deref().is_some_and(|ty| types.contains(&ty)) {
        return Err(format!("unexpected token type for {reference}").into());
    }
    Ok(resolved.value)
}

fn string(pkg: &Package, field: &Value, ty: &str) -> Result<String> {
    let reference = field.as_str().ok_or("missing report style field")?;
    match token(pkg, reference, &[ty])? {
        CValue::Str(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(format!("expected string value for {reference}").into()),
    }
}

// Keep semantic colours as references for the renderer, after checking they resolve.
fn colour(pkg: &Package, field: &Value) -> Result<Value> {
    string(pkg, field, "color")?;
    Ok(field.clone())
}

fn face(pkg: &Package, field: &Value) -> Result<(String, String)> {
    let reference = field.as_str().ok_or("missing role font")?;
    let CValue::Obj(font) = token(pkg, reference, &["typography"])? else {
        return Err("invalid typography token".into());
    };
    let component = |key: &str, ty: &str| -> Result<CValue> {
        match font.get(key).ok_or("missing typography component")? {
            CValue::Str(s) if parse_alias(s).is_some() => token(pkg, s, &[key, ty]),
            value => Ok(value.clone()),
        }
    };
    let CValue::Str(family) = component("fontFamily", "string")? else {
        return Err("invalid font family".into());
    };
    let CValue::Num(weight) = component("fontWeight", "number")? else {
        return Err("invalid font weight".into());
    };
    if weight.fract() != 0.0 || !(100.0..=900.0).contains(&weight) {
        return Err("invalid font weight".into());
    }
    // The screen families are not PDF assets. Select the nearest of the two
    // bundled weights and record the real PDF family for digest lookup.
    let family = match family.as_str() {
        "IBM Plex Mono" => "Maven Report Mono",
        "IBM Plex Sans" | "Inter" => "Maven Report Sans",
        other => other,
    };
    Ok((family.into(), if weight >= 550.0 { "Bold" } else { "Regular" }.into()))
}

pub(crate) fn resolve(style: &mut Value, pkg: &Package, fonts: &BTreeSet<(String, String)>) -> Result<()> {
    let mut roles = Map::new();
    for id in ROLES {
        let role = &style["roles"][id.replace('_', ".")];
        let size = centipoints(&string(pkg, &role["size"], "dimension")?).ok_or("invalid print size")?;
        let face = face(pkg, &role["font"])?;
        if !fonts.contains(&face) {
            return Err(format!("missing bundled font for {id}").into());
        }
        roles.insert(
            id.into(),
            json!({
                "size": size, "font": face.0, "style": face.1, "colour": colour(pkg, &role["colour"])?,
            }),
        );
    }
    let table = &style["table"];
    // TableStyle stores the rule colour and whether a stripe fill is defined.
    // Widths, the stripe colour itself and additional outcome cues are UX-only.
    string(pkg, &table["rule"], "dimension")?;
    string(pkg, &table["header_rule"], "dimension")?;
    colour(pkg, &table["zebra"])?;
    let table = json!({
        "rule": colour(pkg, &table["rule_colour"])?,
        "header_fill": colour(pkg, &table["header_fill"])?,
        "zebra": true,
    });
    let mut outcomes = Map::new();
    for id in OUTCOMES {
        let outcome = &style["outcomes"][id];
        colour(pkg, &outcome["ink"])?;
        string(pkg, &outcome["text"], "string")?;
        string(pkg, &outcome["pattern"], "string")?;
        outcomes.insert(
            id.into(),
            json!({
                "colour": colour(pkg, &outcome["fill"])?,
                "symbol": string(pkg, &outcome["glyph"], "string")?,
            }),
        );
    }
    style["roles"] = Value::Object(roles);
    style["table"] = table;
    style["outcomes"] = Value::Object(outcomes);
    Ok(())
}
