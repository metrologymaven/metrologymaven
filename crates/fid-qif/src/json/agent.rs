//! Never interpret derived fields. Import removes them before validation.
use super::*;
pub fn agent_view(model: &Model) -> Result<CValue> {
    let mut value = proj::to_json(model)?;
    let Obj(o) = &mut value else { return Err(invalid("")) };
    o.insert("$form".into(), s(AGENT));
    let mut stack = vec![(&mut value, String::new(), 0)];
    while let Some((item, path, depth)) = stack.pop() {
        if depth > 96 {
            return Err(invalid(&path));
        }
        match item {
            Arr(items) => {
                for (i, v) in items.iter_mut().enumerate() {
                    stack.push((v, format!("{path}/{i}"), depth + 1))
                }
            }
            Obj(items) => {
                let (parent, name) = path.rsplit_once('/').unwrap_or(("", "QIFDocument"));
                let mut info = BTreeMap::from([
                    (
                        "display_name".into(),
                        items.get("Name").filter(|v| matches!(v, Str(_))).cloned().unwrap_or_else(|| s(name)),
                    ),
                    ("parent_path".into(), s(parent)),
                ]);
                for (key, target) in [("@id", "entity_id"), ("@unit", "unit_symbol"), ("UnitName", "unit_symbol")] {
                    if let Some(v @ (Str(_) | Num(_))) = items.get(key) {
                        info.insert(target.into(), v.clone());
                    }
                }
                items.insert("$derived".into(), Obj(info));
                for (key, v) in items.iter_mut() {
                    if key != "$derived" {
                        stack.push((v, pointer(&path, key), depth + 1))
                    }
                }
            }
            _ => {}
        }
    }
    Ok(value)
}
pub fn prepare_import(mut value: CValue) -> Result<(CValue, usize)> {
    let Obj(o) = &mut value else { return Err(invalid("")) };
    match o.get("$form") {
        Some(Str(f)) if f == "summary@1" => return Err("qif_json_lossy_form".into()),
        Some(Str(f)) if f == LOSSLESS => return Ok((value, 0)),
        Some(Str(f)) if f == AGENT => {
            o.insert("$form".into(), s(LOSSLESS));
        }
        _ => return Err(invalid("/$form")),
    }
    let mut n = 0;
    let mut pending = vec![(&mut value, 0)];
    while let Some((v, d)) = pending.pop() {
        if d > 96 {
            return Err(invalid(""));
        }
        match v {
            Obj(o) => {
                n += usize::from(o.remove("$derived").is_some());
                pending.extend(o.values_mut().map(|v| (v, d + 1)))
            }
            Arr(a) => pending.extend(a.iter_mut().map(|v| (v, d + 1))),
            _ => {}
        }
    }
    Ok((value, n))
}
